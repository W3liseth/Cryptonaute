//! Routage par application : des « sorties » (proxys locaux, chacun lié à une
//! interface réseau : un tunnel ou une interface physique) par lesquelles passent
//! les applications lancées par Cryptonaute et les navigateurs équipés de
//! l'extension. Aucun privilège n'est nécessaire : tout tourne dans l'application.
//!
//! Une sortie dont l'interface est indisponible refuse les connexions (le trafic
//! ne part jamais par une autre interface).

pub mod dns;
pub mod extension;
pub mod icon;
pub mod launch;
pub mod net;
pub mod proxy;
pub mod running;

use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use cryptonaute_common::ipc::ServiceStatus;
use serde::{Deserialize, Serialize};

use crate::backend::TunnelEntry;
use net::Device;
use proxy::{Binding, Gate};

/// Premier port proposé pour une sortie (les suivants l'incrémentent).
pub const FIRST_PORT: u16 = 41080;
const MAX_EXIT_NAME_LEN: usize = 64;

/// Interface à laquelle une sortie lie ses connexions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "name", rename_all = "camelCase")]
pub enum Target {
    /// Tunnel Cryptonaute (il doit être connecté).
    Tunnel(String),
    /// Interface réseau du système (Ethernet, Wi-Fi…).
    Interface(String),
}

impl Target {
    /// Nom du tunnel ou de l'interface : c'est aussi le nom de la sortie.
    pub fn name(&self) -> &str {
        match self {
            Target::Tunnel(n) | Target::Interface(n) => n,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Target::Tunnel(_) => "Tunnel",
            Target::Interface(_) => "Interface",
        }
    }

    pub fn label(&self) -> String {
        match self {
            Target::Tunnel(t) => format!("Tunnel « {t} »"),
            Target::Interface(i) => format!("Interface « {i} »"),
        }
    }
}

/// Sortie réseau : un proxy local sur `127.0.0.1:port`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exit {
    /// Nom du tunnel ou de l'interface (suffixé s'il est déjà pris).
    pub name: String,
    pub target: Target,
    pub port: u16,
    /// Port choisi par l'utilisateur ; sinon Cryptonaute en choisit un libre, et
    /// en change si un autre programme le prend.
    #[serde(default)]
    pub manual_port: bool,
}

/// Application lancée par Cryptonaute à travers une sortie.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppRule {
    pub name: String,
    /// Exécutable (ou paquet `.app` sous macOS).
    pub program: String,
    /// Arguments, séparés par des espaces (guillemets acceptés).
    pub args: String,
    /// Nom de la sortie.
    pub exit: String,
    /// Ajoute `--proxy-server` (navigateurs Chromium, applications Electron).
    pub proxy_flag: bool,
}

/// Sorties et applications de l'utilisateur.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoutingConfig {
    pub exits: Vec<Exit>,
    pub apps: Vec<AppRule>,
}

pub fn validate_exit_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("le nom de la sortie est requis".into());
    }
    if name.chars().count() > MAX_EXIT_NAME_LEN {
        return Err(format!("{MAX_EXIT_NAME_LEN} caractères au plus"));
    }
    if name.chars().any(char::is_control) {
        return Err("caractère non autorisé".into());
    }
    Ok(())
}

pub fn validate_port(port: &str) -> Result<u16, String> {
    match port.trim().parse::<u16>() {
        Ok(p) if p >= 1024 => Ok(p),
        _ => Err("port entre 1024 et 65535".into()),
    }
}

impl RoutingConfig {
    pub fn exit(&self, name: &str) -> Option<&Exit> {
        self.exits.iter().find(|e| e.name == name)
    }

    /// Premier port à partir de [`FIRST_PORT`] qu'aucune sortie n'utilise et
    /// qu'aucun autre programme n'occupe sur `127.0.0.1`.
    pub fn free_port(&self) -> u16 {
        let available = |p: u16| std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, p)).is_ok();
        (FIRST_PORT..u16::MAX)
            .find(|p| !self.exits.iter().any(|e| e.port == *p) && available(*p))
            .unwrap_or(FIRST_PORT)
    }

    /// Nom d'une sortie vers `target` : celui du tunnel ou de l'interface, suffixé
    /// s'il est déjà pris par une autre sortie que `previous`.
    pub fn exit_name_for(&self, target: &Target, previous: Option<&str>) -> String {
        let taken = |n: &str| self.exits.iter().any(|e| Some(e.name.as_str()) != previous && e.name.eq_ignore_ascii_case(n));
        let base = target.name();
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or_default()
    }

    /// Vérifie un nom et un port pour la sortie `previous` (ou une nouvelle).
    pub fn check_exit(&self, name: &str, port: u16, previous: Option<&str>) -> Result<(), String> {
        validate_exit_name(name)?;
        let others = || self.exits.iter().filter(|e| Some(e.name.as_str()) != previous);
        if others().any(|e| e.name.eq_ignore_ascii_case(name.trim())) {
            return Err("une sortie porte déjà ce nom".into());
        }
        if let Some(e) = others().find(|e| e.port == port) {
            return Err(format!("le port {port} est déjà utilisé par « {} »", e.name));
        }
        Ok(())
    }

    /// Renomme une sortie (et la suit dans les applications).
    pub fn rename_exit(&mut self, old: &str, new: &str) {
        for e in self.exits.iter_mut().filter(|e| e.name == old) {
            e.name = new.to_string();
        }
        for a in self.apps.iter_mut().filter(|a| a.exit == old) {
            a.exit = new.to_string();
        }
    }

    /// Supprime une sortie et ses applications.
    pub fn remove_exit(&mut self, name: &str) {
        self.exits.retain(|e| e.name != name);
        self.apps.retain(|a| a.exit != name);
    }

    /// Un tunnel renommé reste la cible de ses sorties, qui prennent son nouveau
    /// nom. Vrai si quelque chose a changé.
    pub fn rename_tunnel(&mut self, old: &str, new: &str) -> bool {
        let old_target = Target::Tunnel(old.to_string());
        let names: Vec<String> = self.exits.iter().filter(|e| e.target == old_target).map(|e| e.name.clone()).collect();
        for name in &names {
            let target = Target::Tunnel(new.to_string());
            let new_name = self.exit_name_for(&target, Some(name));
            self.rename_exit(name, &new_name);
            if let Some(e) = self.exits.iter_mut().find(|e| e.name == new_name) {
                e.target = target;
            }
        }
        !names.is_empty()
    }
}

/// Interface système et DNS à utiliser pour `target`, d'après l'état du service.
pub fn plan(target: &Target, status: Option<&ServiceStatus>, tunnels: &[TunnelEntry]) -> Result<(String, Vec<IpAddr>), String> {
    match target {
        Target::Interface(name) => Ok((name.clone(), Vec::new())),
        Target::Tunnel(name) => {
            let entry = tunnels.iter().find(|t| &t.name == name).ok_or_else(|| format!("le tunnel « {name} » n’existe plus"))?;
            let status = status.ok_or("service Cryptonaute injoignable")?;
            let active = status.tunnel(name).ok_or_else(|| format!("le tunnel « {name} » n’est pas connecté"))?;
            let device = active
                .device
                .clone()
                .ok_or("le service installé est trop ancien pour le routage par application : mettez Cryptonaute à jour")?;
            let dns = entry
                .summary
                .as_ref()
                .map(|s| s.dns.iter().filter_map(|d| d.parse().ok()).collect())
                .unwrap_or_default();
            Ok((device, dns))
        }
    }
}

/// État d'une sortie, pour l'interface.
#[derive(Clone, Debug, Default)]
pub struct ExitState {
    /// Interface utilisée, ou raison de l'indisponibilité.
    pub ready: Option<Result<String, String>>,
    pub listen_error: Option<String>,
    pub active: usize,
    pub rx: u64,
    pub tx: u64,
    pub last_failure: Option<String>,
}

/// Proxys des sorties de l'utilisateur.
pub struct Router {
    gates: Vec<(Exit, Arc<Gate>)>,
    /// Mode démo : rien n'écoute, les interfaces sont simulées.
    demo: bool,
}

impl Router {
    pub fn new(demo: bool) -> Self {
        Router { gates: Vec::new(), demo }
    }

    /// Démarre les sorties nouvelles ou modifiées, arrête les sorties supprimées.
    pub fn sync(&mut self, cfg: &RoutingConfig) {
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.gates)
            .into_iter()
            .partition(|(e, _)| cfg.exits.iter().any(|x| x.port == e.port));
        for (_, gate) in gone {
            gate.stop();
        }
        self.gates = cfg
            .exits
            .iter()
            .map(|exit| match kept.iter().find(|(e, _)| e.port == exit.port) {
                // Même port : la sortie continue d'écouter (renommage, autre cible).
                Some((_, gate)) => {
                    gate.set_name(&exit.name);
                    (exit.clone(), Arc::clone(gate))
                }
                None => {
                    let gate = Gate::new(&exit.name, exit.port);
                    if !self.demo {
                        gate.start();
                    }
                    (exit.clone(), gate)
                }
            })
            .collect();
    }

    /// Recalcule l'interface de chaque sortie (appelé à chaque sondage du service).
    pub fn update(&self, status: Option<&ServiceStatus>, tunnels: &[TunnelEntry]) {
        let mut directory = Vec::new();
        for (exit, gate) in &self.gates {
            let binding = plan(&exit.target, status, tunnels).and_then(|(device, dns)| {
                let device = if self.demo { Device::demo(&device) } else { Device::find(&device)? };
                Ok(Binding { device, dns })
            });
            directory.push(serde_json::json!({
                "nom": exit.name,
                "port": exit.port,
                "cible": exit.target.label(),
                "prete": binding.is_ok() && gate.listen_error().is_none(),
                "etat": match (&binding, gate.listen_error()) {
                    (_, Some(e)) => e,
                    (Ok(b), None) => format!("par « {} »", b.device.name),
                    (Err(e), None) => e.clone(),
                },
            }));
            gate.set_binding(binding);
        }
        proxy::set_directory(serde_json::json!({ "application": "Cryptonaute", "sorties": directory }).to_string());
    }

    pub fn state(&self, name: &str) -> ExitState {
        let Some((_, gate)) = self.gates.iter().find(|(e, _)| e.name == name) else {
            return ExitState::default();
        };
        ExitState {
            ready: Some(gate.binding().map(|b| b.device.name)),
            listen_error: gate.listen_error(),
            active: gate.active.load(Ordering::Relaxed),
            rx: gate.rx.load(Ordering::Relaxed),
            tx: gate.tx.load(Ordering::Relaxed),
            last_failure: gate.last_failure.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    /// Simule du trafic (mode démo).
    pub fn demo_traffic(&self) {
        for (i, (_, gate)) in self.gates.iter().enumerate() {
            if gate.binding().is_ok() {
                gate.rx.fetch_add(180_000 + 90_000 * i as u64, Ordering::Relaxed);
                gate.tx.fetch_add(24_000, Ordering::Relaxed);
                gate.active.store(7 + 5 * i, Ordering::Relaxed);
            }
        }
    }
}

impl Drop for Router {
    fn drop(&mut self) {
        for (_, gate) in &self.gates {
            gate.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use cryptonaute_common::ipc::TunnelStatus;

    use super::*;

    fn entry(name: &str, dns: &[&str]) -> TunnelEntry {
        let mut summary = cryptonaute_common::config::WgConfig::parse(
            "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.2.0.2/32\n\
             [Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nEndpoint = 198.51.100.1:51820\nAllowedIPs = 0.0.0.0/0\n",
        )
        .unwrap()
        .summary();
        summary.dns = dns.iter().map(|d| d.to_string()).collect();
        TunnelEntry { name: name.into(), summary: Some(summary), error: None, interface: None, apps_only: true }
    }

    fn active(name: &str, device: Option<&str>) -> TunnelStatus {
        TunnelStatus {
            name: name.into(),
            full_tunnel: false,
            connected_since: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            last_handshake: None,
            endpoint: None,
            interface: None,
            apps_only: true,
            device: device.map(str::to_string),
        }
    }

    #[test]
    fn tunnel_targets_need_an_active_tunnel() {
        let tunnels = [entry("usa", &["10.2.0.1", "vpn.lan"])];
        let target = Target::Tunnel("usa".into());
        assert!(plan(&target, None, &tunnels).unwrap_err().contains("injoignable"));
        let mut st = ServiceStatus::default();
        assert!(plan(&target, Some(&st), &tunnels).unwrap_err().contains("pas connecté"));
        st.tunnels.push(active("usa", None));
        assert!(plan(&target, Some(&st), &tunnels).unwrap_err().contains("mettez Cryptonaute à jour"));
        st.tunnels[0].device = Some("cryptonaute0".into());
        let (device, dns) = plan(&target, Some(&st), &tunnels).unwrap();
        assert_eq!(device, "cryptonaute0");
        assert_eq!(dns, [IpAddr::from([10, 2, 0, 1])]);
        assert!(plan(&Target::Tunnel("autre".into()), Some(&st), &tunnels).unwrap_err().contains("n’existe plus"));
        assert_eq!(plan(&Target::Interface("Wi-Fi".into()), None, &[]).unwrap().0, "Wi-Fi");
    }

    #[test]
    fn exits_follow_renames() {
        let mut cfg = RoutingConfig::default();
        cfg.exits.push(Exit { name: "usa".into(), target: Target::Tunnel("usa".into()), port: FIRST_PORT, manual_port: false });
        cfg.apps.push(AppRule { name: "Brave".into(), exit: "usa".into(), ..AppRule::default() });
        assert!(cfg.free_port() > FIRST_PORT);
        assert_eq!(cfg.exit_name_for(&Target::Tunnel("usa".into()), None), "usa 2");
        assert_eq!(cfg.exit_name_for(&Target::Tunnel("usa".into()), Some("usa")), "usa");
        assert_eq!(cfg.exit_name_for(&Target::Interface("Wi-Fi".into()), None), "Wi-Fi");
        assert!(cfg.check_exit("USA", FIRST_PORT + 1, None).is_err());
        assert!(cfg.check_exit("Travail", FIRST_PORT, None).unwrap_err().contains("déjà utilisé"));
        assert!(cfg.check_exit("usa", FIRST_PORT, Some("usa")).is_ok());
        // Le tunnel renommé emporte le nom de sa sortie et ses applications.
        assert!(cfg.rename_tunnel("usa", "etats-unis"));
        assert_eq!(cfg.exits[0].target, Target::Tunnel("etats-unis".into()));
        assert_eq!(cfg.exits[0].name, "etats-unis");
        assert_eq!(cfg.apps[0].exit, "etats-unis");
        cfg.rename_exit("etats-unis", "Privé");
        assert_eq!(cfg.apps[0].exit, "Privé");
        cfg.remove_exit("Privé");
        assert!(cfg.exits.is_empty() && cfg.apps.is_empty());
        assert!(validate_port("80").is_err() && validate_port("41080").is_ok());
    }

    #[test]
    fn config_round_trip() {
        let cfg = RoutingConfig {
            exits: vec![Exit { name: "Wi-Fi".into(), target: Target::Interface("Wi-Fi".into()), port: 41081, manual_port: true }],
            apps: vec![AppRule { name: "Brave".into(), program: "brave.exe".into(), exit: "Wi-Fi".into(), proxy_flag: true, ..AppRule::default() }],
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains(r#""target":{"type":"interface","name":"Wi-Fi"}"#), "{json}");
        assert_eq!(serde_json::from_str::<RoutingConfig>(&json).unwrap(), cfg);
    }
}
