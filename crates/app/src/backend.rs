//! Accès aux données de l'interface : configurations (stockage chiffré) et
//! service privilégié (IPC). Les appels bloquants sont exécutés hors du thread
//! de l'interface par l'appelant.
//!
//! En développement, `CRYPTONAUTE_DEMO=1` remplace le stockage et le service par
//! des données simulées : l'interface se teste sans toucher aux tunnels réels.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use cryptonaute_common::config::{TunnelSummary, WgConfig};
use cryptonaute_common::ipc::{
    NetInterface, Request, Response, ServiceStatus, TunnelStatus, APPS_ONLY_PROTOCOL, INTERFACE_PROTOCOL,
};

use crate::client::{self, ClientError};
use crate::routing::{RoutingConfig, Target, Exit, AppRule};
use crate::settings;
use crate::store::Store;

/// Un tunnel enregistré, avec son résumé ou l'erreur qui empêche de le lire.
#[derive(Clone)]
pub struct TunnelEntry {
    pub name: String,
    pub summary: Option<TunnelSummary>,
    pub error: Option<String>,
    /// Interface réseau imposée (`None` : toutes les interfaces).
    pub interface: Option<String>,
    /// Réservé aux applications routées (aucune route système).
    pub apps_only: bool,
}

pub trait Backend: Send + Sync {
    fn list(&self) -> Result<Vec<TunnelEntry>, String>;
    fn load(&self, name: &str) -> Result<String, String>;
    fn save(&self, name: &str, config: &str, previous: Option<&str>) -> Result<(), String>;
    fn delete(&self, name: &str) -> Result<(), String>;
    fn status(&self) -> Result<ServiceStatus, String>;
    fn version(&self) -> Result<String, String>;
    fn connect(&self, name: &str) -> Result<ServiceStatus, String>;
    fn disconnect(&self, name: Option<&str>) -> Result<ServiceStatus, String>;
    /// Interfaces réseau utilisables pour joindre les serveurs.
    fn interfaces(&self) -> Result<Vec<NetInterface>, String>;
    /// Impose une interface réseau au tunnel `name` (`None` : toutes les interfaces).
    fn set_interface(&self, name: &str, interface: Option<String>) -> Result<(), String>;
    /// Réserve (ou non) le tunnel `name` aux applications routées.
    fn set_apps_only(&self, name: &str, on: bool) -> Result<(), String>;
    /// Sorties réseau et applications routées.
    fn routing(&self) -> RoutingConfig;
    fn save_routing(&self, routing: &RoutingConfig) -> Result<(), String>;
}

static BACKEND: OnceLock<Arc<dyn Backend>> = OnceLock::new();

/// Backend de l'application (réel, ou démo en développement).
pub fn get() -> Arc<dyn Backend> {
    BACKEND
        .get_or_init(|| {
            if is_demo() {
                Arc::new(Demo::default())
            } else {
                Arc::new(Real)
            }
        })
        .clone()
}

pub fn is_demo() -> bool {
    cfg!(debug_assertions) && std::env::var_os("CRYPTONAUTE_DEMO").is_some()
}

fn entry(name: String, text: Result<String, String>, interface: Option<String>, apps_only: bool) -> TunnelEntry {
    match text.and_then(|t| WgConfig::parse(&t).map_err(|e| e.to_string())) {
        Ok(cfg) => TunnelEntry {
            name,
            summary: Some(cfg.summary()),
            error: None,
            interface,
            apps_only,
        },
        Err(e) => TunnelEntry {
            name,
            summary: None,
            error: Some(e),
            interface,
            apps_only,
        },
    }
}

pub fn status_from(resp: Result<Response, ClientError>) -> Result<ServiceStatus, String> {
    match resp.map_err(|e| e.to_string())? {
        Response::Status(s) => Ok(s),
        Response::Error { message } => Err(message),
        Response::Hello { .. } | Response::Session | Response::Interfaces { .. } => {
            Err("réponse inattendue du service".into())
        }
    }
}

/// Vérifie que le service comprend le protocole `wanted` (`feature` : ce qui en dépend).
fn require_protocol(wanted: u32, feature: &str) -> Result<(), String> {
    match client::request(&Request::Hello).map_err(|e| e.to_string())? {
        Response::Hello { protocol, .. } if protocol >= wanted => Ok(()),
        Response::Hello { version, .. } => Err(format!(
            "le service installé (version {version}) ne permet pas encore {feature} : mettez Cryptonaute à jour"
        )),
        _ => Err("réponse inattendue du service".into()),
    }
}

/// Vérifie que le service sait imposer une interface réseau (protocole 4).
fn require_interface_support() -> Result<(), String> {
    require_protocol(INTERFACE_PROTOCOL, "de choisir l’interface")
}

/// Stockage chiffré de l'utilisateur et service installé.
struct Real;

impl Backend for Real {
    fn list(&self) -> Result<Vec<TunnelEntry>, String> {
        let store = Store::open()?;
        let prefs = settings::load();
        let mut interfaces = prefs.tunnel_interfaces;
        Ok(store.names().into_iter().map(|n| {
            let text = store.load(&n);
            let interface = interfaces.remove(&n);
            let apps_only = prefs.apps_only_tunnels.contains(&n);
            entry(n, text, interface, apps_only)
        }).collect())
    }

    fn load(&self, name: &str) -> Result<String, String> {
        Store::open()?.load(name)
    }

    fn save(&self, name: &str, config: &str, previous: Option<&str>) -> Result<(), String> {
        WgConfig::parse(config).map_err(|e| e.to_string())?;
        Store::open()?.save(name, config, previous)?;
        // Renommage : l'interface choisie suit le tunnel.
        if let Some(prev) = previous.filter(|p| *p != name) {
            let interface = settings::tunnel_interface(prev);
            settings::set_tunnel_interface(name, Some(prev), interface)?;
            settings::rename_tunnel_routing(prev, Some(name))?;
        }
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        Store::open()?.delete(name)?;
        settings::set_tunnel_interface(name, None, None)?;
        settings::rename_tunnel_routing(name, None)
    }

    fn status(&self) -> Result<ServiceStatus, String> {
        status_from(client::request(&Request::Status))
    }

    fn version(&self) -> Result<String, String> {
        match client::request(&Request::Hello).map_err(|e| e.to_string())? {
            Response::Hello { version, .. } => Ok(version),
            _ => Err("réponse inattendue du service".into()),
        }
    }

    fn connect(&self, name: &str) -> Result<ServiceStatus, String> {
        let config = Store::open()?.load(name)?;
        let interface = settings::tunnel_interface(name);
        let apps_only = settings::apps_only(name);
        // Un service plus ancien ignorerait l'interface ou le mode demandés sans le dire.
        if apps_only {
            require_protocol(APPS_ONLY_PROTOCOL, "de réserver un tunnel aux applications")?;
        } else if interface.is_some() {
            require_interface_support()?;
        }
        status_from(client::request(&Request::Connect {
            name: name.to_string(),
            config,
            interface,
            apps_only,
        }))
    }

    fn disconnect(&self, name: Option<&str>) -> Result<ServiceStatus, String> {
        status_from(client::request(&Request::Disconnect {
            name: name.map(str::to_string),
        }))
    }

    fn interfaces(&self) -> Result<Vec<NetInterface>, String> {
        require_interface_support()?;
        match client::request(&Request::Interfaces).map_err(|e| e.to_string())? {
            Response::Interfaces { interfaces } => Ok(interfaces),
            Response::Error { message } => Err(message),
            _ => Err("réponse inattendue du service".into()),
        }
    }

    fn set_interface(&self, name: &str, interface: Option<String>) -> Result<(), String> {
        settings::set_tunnel_interface(name, None, interface)
    }

    fn set_apps_only(&self, name: &str, on: bool) -> Result<(), String> {
        settings::set_apps_only(name, on)
    }

    fn routing(&self) -> RoutingConfig {
        settings::load().routing
    }

    fn save_routing(&self, routing: &RoutingConfig) -> Result<(), String> {
        settings::save_routing(routing)
    }
}

/// Données simulées (développement uniquement).
struct Demo {
    state: Mutex<DemoState>,
}

struct DemoActive {
    name: String,
    full: bool,
    since: u64,
    rx: f64,
    tx: f64,
    interface: Option<String>,
    apps_only: bool,
}

struct DemoState {
    configs: BTreeMap<String, String>,
    active: Vec<DemoActive>,
    interfaces: BTreeMap<String, String>,
    apps_only: std::collections::BTreeSet<String>,
    routing: RoutingConfig,
}

impl Default for Demo {
    fn default() -> Self {
        let mut configs = BTreeMap::new();
        configs.insert(
            "bureau-paris".to_string(),
            "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.8.0.2/32\nDNS = 10.8.0.1\n\n[Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nEndpoint = vpn.paris.example:51820\nAllowedIPs = 0.0.0.0/0, ::/0\nPersistentKeepalive = 25\n".to_string(),
        );
        configs.insert(
            "homelab".to_string(),
            "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 192.168.50.7/24\n\n[Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nEndpoint = 82.64.12.9:51820\nAllowedIPs = 192.168.1.0/24, 192.168.50.0/24\n".to_string(),
        );
        // `CRYPTONAUTE_DEMO=empty` : aucun tunnel (écran d'accueil).
        if std::env::var("CRYPTONAUTE_DEMO").as_deref() == Ok("empty") {
            configs.clear();
        }
        // Deux sorties : le tunnel « bureau-paris » et le Wi-Fi.
        let exit = |target: Target, port| Exit { name: target.name().to_string(), target, port, manual_port: false };
        let mut routing = RoutingConfig::default();
        if !configs.is_empty() {
            routing.exits = vec![
                exit(Target::Tunnel("bureau-paris".into()), 41080),
                exit(Target::Interface("Wi-Fi".into()), 41081),
            ];
            let brave = r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe";
            let rule = |name: &str, args: &str, exit: &str| AppRule {
                name: name.into(),
                program: brave.into(),
                args: args.into(),
                exit: exit.into(),
                proxy_flag: true,
            };
            routing.apps = vec![
                rule("Brave — Perso", r#"--profile-directory="Default""#, "bureau-paris"),
                rule("Brave — navigation privée", "--incognito", "bureau-paris"),
                rule("Brave — Travail", r#"--profile-directory="Profile 1""#, "Wi-Fi"),
            ];
        }
        Demo {
            state: Mutex::new(DemoState {
                configs,
                active: Vec::new(),
                interfaces: BTreeMap::new(),
                apps_only: std::collections::BTreeSet::new(),
                routing,
            }),
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Demo {
    fn lock(&self) -> std::sync::MutexGuard<'_, DemoState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn snapshot(state: &mut DemoState) -> ServiceStatus {
        let t = now() as f64;
        ServiceStatus {
            tunnels: state
                .active
                .iter_mut()
                .map(|a| {
                    let wave = 1.0 + (t / 4.0).sin();
                    a.rx += pseudo_random(t + a.since as f64) * 900_000.0 * wave;
                    a.tx += pseudo_random(t * 1.7) * 160_000.0;
                    TunnelStatus {
                        name: a.name.clone(),
                        full_tunnel: a.full && !a.apps_only,
                        connected_since: a.since,
                        rx_bytes: a.rx as u64,
                        tx_bytes: a.tx as u64,
                        last_handshake: Some(now() - 12),
                        endpoint: Some("203.0.113.10:51820".into()),
                        interface: a.interface.clone(),
                        apps_only: a.apps_only,
                        device: Some(format!("Cryptonaute-{}", a.name)),
                    }
                })
                .collect(),
            last_error: None,
        }
    }
}

/// Valeur pseudo-aléatoire dans [0, 1[ (animation des débits simulés).
fn pseudo_random(seed: f64) -> f64 {
    ((seed * 12.9898).sin() * 43758.5453).fract().abs()
}

impl Backend for Demo {
    fn list(&self) -> Result<Vec<TunnelEntry>, String> {
        let state = self.lock();
        Ok(state
            .configs
            .iter()
            .map(|(n, c)| entry(n.clone(), Ok(c.clone()), state.interfaces.get(n).cloned(), state.apps_only.contains(n)))
            .collect())
    }

    fn load(&self, name: &str) -> Result<String, String> {
        self.lock().configs.get(name).cloned().ok_or_else(|| format!("tunnel « {name} » introuvable"))
    }

    fn save(&self, name: &str, config: &str, previous: Option<&str>) -> Result<(), String> {
        WgConfig::parse(config).map_err(|e| e.to_string())?;
        let mut state = self.lock();
        if let Some(prev) = previous.filter(|p| *p != name) {
            state.configs.remove(prev);
            if state.apps_only.remove(prev) {
                state.apps_only.insert(name.to_string());
            }
            state.routing.rename_tunnel(prev, name);
        }
        state.configs.insert(name.to_string(), config.to_string());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        let mut state = self.lock();
        state.configs.remove(name);
        state.apps_only.remove(name);
        Ok(())
    }

    fn status(&self) -> Result<ServiceStatus, String> {
        Ok(Self::snapshot(&mut self.lock()))
    }

    fn version(&self) -> Result<String, String> {
        Ok(format!("{} (démo)", env!("CARGO_PKG_VERSION")))
    }

    fn connect(&self, name: &str) -> Result<ServiceStatus, String> {
        std::thread::sleep(std::time::Duration::from_millis(1400));
        let mut state = self.lock();
        let text = state.configs.get(name).cloned().ok_or("tunnel introuvable")?;
        let full = WgConfig::parse(&text).map_err(|e| e.to_string())?.is_full_tunnel();
        let apps_only = state.apps_only.contains(name);
        state.active.retain(|a| a.name != name && !(full && !apps_only && a.full && !a.apps_only));
        let interface = state.interfaces.get(name).cloned();
        state.active.push(DemoActive {
            name: name.to_string(),
            full,
            since: now(),
            rx: 0.0,
            tx: 0.0,
            interface,
            apps_only,
        });
        Ok(Self::snapshot(&mut state))
    }

    fn disconnect(&self, name: Option<&str>) -> Result<ServiceStatus, String> {
        std::thread::sleep(std::time::Duration::from_millis(600));
        let mut state = self.lock();
        state.active.retain(|a| name.is_some_and(|n| a.name != n));
        Ok(Self::snapshot(&mut state))
    }

    fn interfaces(&self) -> Result<Vec<NetInterface>, String> {
        let iface = |name: &str, description: &str| NetInterface { name: name.into(), description: description.into() };
        Ok(vec![iface("Ethernet", "Intel(R) Ethernet Controller I225-V"), iface("Wi-Fi", "Intel(R) Wi-Fi 6E AX211 160MHz")])
    }

    fn set_interface(&self, name: &str, interface: Option<String>) -> Result<(), String> {
        let mut state = self.lock();
        match interface {
            Some(i) => state.interfaces.insert(name.to_string(), i),
            None => state.interfaces.remove(name),
        };
        Ok(())
    }

    fn set_apps_only(&self, name: &str, on: bool) -> Result<(), String> {
        let mut state = self.lock();
        if on {
            state.apps_only.insert(name.to_string());
        } else {
            state.apps_only.remove(name);
        }
        Ok(())
    }

    fn routing(&self) -> RoutingConfig {
        self.lock().routing.clone()
    }

    fn save_routing(&self, routing: &RoutingConfig) -> Result<(), String> {
        self.lock().routing = routing.clone();
        Ok(())
    }
}
