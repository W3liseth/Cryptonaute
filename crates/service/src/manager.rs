//! Tunnels actifs et règles de coexistence, communs à toutes les plateformes.
//!
//! Plusieurs tunnels peuvent être actifs en même temps, chacun sur sa propre
//! interface. Le routage repose sur la correspondance du plus long préfixe : les
//! réseaux d'un tunnel partiel (ex. 10.8.0.0/24) l'emportent sur la route par
//! défaut d'un tunnel complet, qui garde tout le reste du trafic. D'où les règles :
//! - un seul tunnel complet à la fois (en activer un autre remplace le premier) ;
//! - deux tunnels ne peuvent pas router des réseaux qui se chevauchent, ni
//!   partager une adresse : le résultat serait ambigu.
//!
//! Un tunnel « réservé aux applications » ne pose aucune route système : seules
//! les connexions des applications routées par Cryptonaute, liées à son interface,
//! l'empruntent. Il n'entre donc en conflit avec aucun réseau (seulement avec une
//! adresse identique) et ne compte pas comme tunnel complet.
//!
//! La création des interfaces est déléguée au [`Backend`] de la plateforme.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cryptonaute_common::config::{validate_interface_name, validate_tunnel_name, WgConfig};
use cryptonaute_common::ipc::{NetInterface, ServiceStatus, TunnelStatus, MAX_ACTIVE_TUNNELS};

/// Compteurs d'un tunnel actif.
#[derive(Default)]
pub struct Stats {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub last_handshake: Option<u64>,
    pub endpoint: Option<String>,
}

/// Un tunnel actif : sa configuration et l'interface créée par la plateforme.
pub struct Active<T> {
    pub name: String,
    pub cfg: WgConfig,
    /// Interface réseau imposée pour joindre les serveurs (`None` : automatique).
    pub interface: Option<String>,
    /// Réservé aux applications liées : aucune route système, ni DNS.
    pub apps_only: bool,
    pub since: SystemTime,
    pub tunnel: T,
}

impl<T> Active<T> {
    /// Vrai si le tunnel reçoit tout le trafic du système (route par défaut).
    pub fn routes_all(&self) -> bool {
        self.cfg.is_full_tunnel() && !self.apps_only
    }
}

/// Création et suppression des interfaces WireGuard d'une plateforme.
pub trait Backend {
    type Tunnel: Send;

    /// Crée et configure l'interface du tunnel `name`, à côté des tunnels `others`
    /// déjà actifs. Si `via` est donnée, les serveurs du tunnel sont joints par
    /// cette interface réseau uniquement. Avec `apps_only`, aucune route système
    /// ni DNS n'est posé : seule une route par défaut réservée aux connexions liées
    /// à l'interface du tunnel (voir [`Backend::device`]). En cas d'échec, plus rien
    /// ne doit subsister de l'interface.
    fn up(
        &self,
        name: &str,
        cfg: &WgConfig,
        via: Option<&str>,
        apps_only: bool,
        others: &[Active<Self::Tunnel>],
    ) -> anyhow::Result<Self::Tunnel>;

    /// Supprime l'interface du tunnel, avec ses routes et son DNS. Les routes
    /// encore utiles aux tunnels `remaining` (même serveur) sont conservées.
    fn down(&self, tunnel: Self::Tunnel, cfg: &WgConfig, remaining: &[Active<Self::Tunnel>]);

    fn stats(&self, tunnel: &Self::Tunnel) -> Stats;

    /// Nom système de l'interface du tunnel, auquel les applications routées lient
    /// leurs connexions.
    fn device(&self, _tunnel: &Self::Tunnel) -> Option<String> {
        None
    }

    /// Interfaces réseau par lesquelles un tunnel peut joindre ses serveurs.
    fn interfaces(&self, active: &[Active<Self::Tunnel>]) -> anyhow::Result<Vec<NetInterface>>;

    /// Appelé après chaque changement de l'ensemble des tunnels actifs.
    fn changed(&self, _active: &[Active<Self::Tunnel>]) {}

    /// Surveillance périodique (toutes les [`WATCH_INTERVAL`]) : les routes des
    /// tunnels liés à une interface sont reposées quand elle revient (reconnexion
    /// au Wi-Fi, nouvelle passerelle…). Pendant son absence, leurs serveurs restent
    /// injoignables par toute autre interface.
    fn maintain(&self, _active: &mut [Active<Self::Tunnel>]) {}
}

/// Intervalle de [`Backend::maintain`].
pub const WATCH_INTERVAL: Duration = Duration::from_secs(2);

/// Refuse qu'un serveur soit joint par deux interfaces différentes : la route
/// d'hôte vers un endpoint est commune à tous les tunnels qui le joignent.
/// `endpoints` donne les adresses des serveurs d'un tunnel actif.
pub fn check_shared_endpoints<T>(
    ips: &[IpAddr],
    via: Option<&str>,
    others: &[Active<T>],
    endpoints: impl Fn(&T) -> Vec<IpAddr>,
) -> anyhow::Result<()> {
    for a in others {
        if a.interface.as_deref() == via {
            continue;
        }
        if let Some(ip) = endpoints(&a.tunnel).into_iter().find(|ip| ips.contains(ip)) {
            let how = a.interface.as_deref().map_or("avec l'interface automatique".to_string(), |i| format!("par « {i} »"));
            anyhow::bail!(
                "« {} » joint déjà le serveur {ip} {how} : un même serveur ne peut pas être joint par deux interfaces différentes",
                a.name
            );
        }
    }
    Ok(())
}

struct Inner<T> {
    active: Vec<Active<T>>,
    last_error: Option<String>,
}

pub struct Manager<B: Backend> {
    backend: B,
    inner: Mutex<Inner<B::Tunnel>>,
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl<B: Backend> Manager<B> {
    pub fn new(backend: B) -> Self {
        Manager {
            backend,
            inner: Mutex::new(Inner {
                active: Vec::new(),
                last_error: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<B::Tunnel>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> ServiceStatus {
        let inner = self.lock();
        ServiceStatus {
            tunnels: inner
                .active
                .iter()
                .map(|a| {
                    let stats = self.backend.stats(&a.tunnel);
                    TunnelStatus {
                        name: a.name.clone(),
                        full_tunnel: a.routes_all(),
                        connected_since: unix_secs(a.since),
                        rx_bytes: stats.rx_bytes,
                        tx_bytes: stats.tx_bytes,
                        last_handshake: stats.last_handshake,
                        endpoint: stats.endpoint,
                        interface: a.interface.clone(),
                        apps_only: a.apps_only,
                        device: self.backend.device(&a.tunnel),
                    }
                })
                .collect(),
            last_error: inner.last_error.clone(),
        }
    }

    pub fn interfaces(&self) -> Result<Vec<NetInterface>, String> {
        let inner = self.lock();
        self.backend.interfaces(&inner.active).map_err(|e| format!("{e:#}"))
    }

    pub fn connect(&self, name: &str, config_text: &str, via: Option<&str>, apps_only: bool) -> Result<ServiceStatus, String> {
        validate_tunnel_name(name)?;
        if let Some(i) = via {
            validate_interface_name(i)?;
        }
        // Le service revalide toujours la configuration : le client n'est pas digne de confiance.
        let cfg = WgConfig::parse(config_text).map_err(|e| e.to_string())?;
        let full = cfg.is_full_tunnel() && !apps_only;

        let mut inner = self.lock();
        // Tunnels remplacés : celui du même nom (reconnexion) et, pour un tunnel
        // complet, l'éventuel autre tunnel complet.
        let replaced = |a: &Active<B::Tunnel>| {
            a.name.eq_ignore_ascii_case(name) || (full && a.routes_all())
        };
        let kept: Vec<&Active<B::Tunnel>> = inner.active.iter().filter(|a| !replaced(a)).collect();
        let refusal = kept
            .iter()
            .find_map(|a| {
                let conflict = if apps_only || a.apps_only {
                    cfg.address_conflict_with(&a.cfg)
                } else {
                    cfg.conflict_with(&a.cfg)
                };
                conflict.map(|why| {
                    format!("« {name} » ne peut pas être actif en même temps que « {} » : {why}", a.name)
                })
            })
            .or_else(|| {
                (kept.len() >= MAX_ACTIVE_TUNNELS)
                    .then(|| format!("{MAX_ACTIVE_TUNNELS} tunnels au plus peuvent être actifs en même temps"))
            });
        if let Some(msg) = refusal {
            log::warn!("activation de « {name} » refusée : {msg}");
            inner.last_error = Some(msg.clone());
            return Err(msg);
        }

        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut inner.active).into_iter().partition(replaced);
        inner.active = kept;
        for a in gone.iter().rev() {
            if !a.name.eq_ignore_ascii_case(name) {
                log::info!("« {} » remplacé par « {name} » (un seul tunnel complet à la fois)", a.name);
            }
        }
        let had_replacements = !gone.is_empty();
        for a in gone {
            self.down(a, &inner.active);
        }
        inner.last_error = None;

        match self.backend.up(name, &cfg, via, apps_only, &inner.active) {
            Ok(tunnel) => {
                log::info!(
                    "tunnel « {name} » actif ({}, {}, {} tunnel(s) actif(s))",
                    if apps_only { "réservé aux applications" } else if full { "complet" } else { "partiel" },
                    via.map_or("interface automatique".to_string(), |i| format!("via « {i} »")),
                    inner.active.len() + 1
                );
                inner.active.push(Active {
                    name: name.to_string(),
                    cfg,
                    interface: via.map(str::to_string),
                    apps_only,
                    since: SystemTime::now(),
                    tunnel,
                });
                self.backend.changed(&inner.active);
                drop(inner);
                Ok(self.status())
            }
            Err(e) => {
                let msg = format!("{e:#}");
                log::error!("échec de l'activation de « {name} » : {msg}");
                inner.last_error = Some(msg.clone());
                if had_replacements {
                    self.backend.changed(&inner.active);
                }
                Err(msg)
            }
        }
    }

    /// Arrête le tunnel `name`, ou tous les tunnels. Sans effet sur un tunnel inactif.
    pub fn disconnect(&self, name: Option<&str>) -> ServiceStatus {
        let mut inner = self.lock();
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut inner.active)
            .into_iter()
            .partition(|a| name.is_none_or(|n| a.name.eq_ignore_ascii_case(n)));
        inner.active = kept;
        if !gone.is_empty() {
            for a in gone.into_iter().rev() {
                self.down(a, &inner.active);
            }
            self.backend.changed(&inner.active);
        }
        drop(inner);
        self.status()
    }

    fn down(&self, a: Active<B::Tunnel>, remaining: &[Active<B::Tunnel>]) {
        self.backend.down(a.tunnel, &a.cfg, remaining);
        log::info!("tunnel « {} » arrêté", a.name);
    }

    /// Une passe de surveillance (voir [`Backend::maintain`]).
    pub fn maintain(&self) {
        let mut inner = self.lock();
        if inner.active.iter().any(|a| a.interface.is_some()) {
            self.backend.maintain(&mut inner.active);
        }
    }
}

impl<B: Backend + Send + Sync + 'static> Manager<B> {
    /// Lance la surveillance périodique des tunnels, pour toute la durée du service.
    pub fn spawn_watch(self: &Arc<Self>) {
        let manager = Arc::downgrade(self);
        std::thread::spawn(move || loop {
            std::thread::sleep(WATCH_INTERVAL);
            match manager.upgrade() {
                Some(m) => m.maintain(),
                None => break,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Backend factice : journalise les créations et suppressions d'interfaces.
    #[derive(Default)]
    struct Fake {
        log: Mutex<Vec<String>>,
    }

    impl Backend for Fake {
        type Tunnel = String;

        fn up(
            &self,
            name: &str,
            _cfg: &WgConfig,
            _via: Option<&str>,
            _apps_only: bool,
            _others: &[Active<String>],
        ) -> anyhow::Result<String> {
            if name == "panne" {
                anyhow::bail!("échec simulé");
            }
            self.log.lock().unwrap().push(format!("+{name}"));
            Ok(name.to_string())
        }

        fn down(&self, tunnel: String, _cfg: &WgConfig, _remaining: &[Active<String>]) {
            self.log.lock().unwrap().push(format!("-{tunnel}"));
        }

        fn stats(&self, _tunnel: &String) -> Stats {
            Stats::default()
        }

        fn interfaces(&self, _active: &[Active<String>]) -> anyhow::Result<Vec<NetInterface>> {
            Ok(Vec::new())
        }
    }

    fn config(address: &str, allowed: &str) -> String {
        format!(
            "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = {address}\n\
             [Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\n\
             Endpoint = 198.51.100.1:51820\nAllowedIPs = {allowed}\n"
        )
    }

    fn names(status: &ServiceStatus) -> Vec<&str> {
        status.tunnels.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn full_and_split_tunnels_coexist() {
        let m = Manager::new(Fake::default());
        let usa = config("10.2.0.2/32", "0.0.0.0/0, ::/0");
        let infra = config("10.8.0.2/32", "10.8.0.0/24");

        m.connect("usa", &usa, None, false).unwrap();
        let st = m.connect("infra", &infra, None, false).unwrap();
        assert_eq!(names(&st), ["usa", "infra"]);
        assert!(st.tunnel("usa").unwrap().full_tunnel);
        assert!(!st.tunnel("infra").unwrap().full_tunnel);

        // Un second tunnel complet remplace le premier, le partiel reste actif.
        let st = m.connect("japon", &config("10.3.0.2/32", "0.0.0.0/0"), None, false).unwrap();
        assert_eq!(names(&st), ["infra", "japon"]);

        // Réseaux qui se chevauchent : refus, sans toucher aux tunnels actifs.
        let err = m.connect("lab", &config("10.9.0.2/32", "10.0.0.0/8"), None, false).unwrap_err();
        assert!(err.contains("« infra »"), "{err}");
        assert_eq!(names(&m.status()), ["infra", "japon"]);
        assert!(m.status().last_error.is_some());

        // Reconnexion d'un tunnel actif (même nom, casse comprise) : remplacé, pas refusé.
        let st = m.connect("INFRA", &infra, None, false).unwrap();
        assert_eq!(names(&st), ["japon", "INFRA"]);
        assert!(st.last_error.is_none());

        assert_eq!(names(&m.disconnect(Some("japon"))), ["INFRA"]);
        assert!(m.disconnect(None).tunnels.is_empty());
        assert_eq!(
            *m.backend.log.lock().unwrap(),
            ["+usa", "+infra", "-usa", "+japon", "-infra", "+INFRA", "-japon", "-INFRA"]
        );
    }

    #[test]
    fn failed_connection_keeps_other_tunnels() {
        let m = Manager::new(Fake::default());
        m.connect("usa", &config("10.2.0.2/32", "0.0.0.0/0"), None, false).unwrap();
        assert!(m.connect("panne", &config("10.8.0.2/32", "10.8.0.0/24"), None, false).is_err());
        let st = m.status();
        assert_eq!(names(&st), ["usa"]);
        assert!(st.last_error.unwrap().contains("échec simulé"));
    }

    #[test]
    fn interface_is_reported_and_validated() {
        let m = Manager::new(Fake::default());
        let st = m.connect("usa", &config("10.2.0.2/32", "0.0.0.0/0"), Some("Wi-Fi"), false).unwrap();
        assert_eq!(st.tunnel("usa").unwrap().interface.as_deref(), Some("Wi-Fi"));
        assert!(m.connect("infra", &config("10.8.0.2/32", "10.8.0.0/24"), Some("-x"), false).is_err());
    }

    #[test]
    fn shared_endpoint_needs_same_interface() {
        let active = |name: &str, via: Option<&str>| Active {
            name: name.into(),
            cfg: WgConfig::parse(&config("10.2.0.2/32", "0.0.0.0/0")).unwrap(),
            interface: via.map(str::to_string),
            apps_only: false,
            since: SystemTime::now(),
            tunnel: "198.51.100.1".parse::<IpAddr>().unwrap(),
        };
        let ip: IpAddr = "198.51.100.1".parse().unwrap();
        let ips = |t: &IpAddr| vec![*t];
        let others = [active("usa", Some("Wi-Fi"))];
        assert!(check_shared_endpoints(&[ip], Some("Wi-Fi"), &others, ips).is_ok());
        let err = check_shared_endpoints(&[ip], None, &others, ips).unwrap_err().to_string();
        assert!(err.contains("« usa »") && err.contains("Wi-Fi"), "{err}");
        assert!(check_shared_endpoints(&["203.0.113.1".parse().unwrap()], None, &others, ips).is_ok());
    }

    #[test]
    fn apps_only_tunnels_route_nothing() {
        let m = Manager::new(Fake::default());
        let full = |addr: &str| config(addr, "0.0.0.0/0, ::/0");
        m.connect("usa", &full("10.2.0.2/32"), None, false).unwrap();
        // Deux tunnels complets réservés aux applications : ils ne remplacent pas le
        // tunnel complet du système, ni l'un l'autre.
        m.connect("france", &full("10.3.0.2/32"), None, true).unwrap();
        let st = m.connect("japon", &full("10.4.0.2/32"), None, true).unwrap();
        assert_eq!(names(&st), ["usa", "france", "japon"]);
        assert!(st.tunnel("usa").unwrap().full_tunnel);
        let japon = st.tunnel("japon").unwrap();
        assert!(japon.apps_only && !japon.full_tunnel);

        // Aucun chevauchement de réseaux avec un tunnel partiel…
        m.connect("lab", &config("10.9.0.2/32", "10.0.0.0/8"), None, false).unwrap();
        m.connect("infra", &config("10.8.0.2/32", "10.8.0.0/24"), None, true).unwrap();
        // … mais pas d'adresse commune.
        let err = m.connect("bis", &full("10.3.0.2/32"), None, true).unwrap_err();
        assert!(err.contains("« france »") && err.contains("10.3.0.2"), "{err}");

        // Un nouveau tunnel complet du système ne remplace que « usa ».
        let st = m.connect("canada", &full("10.5.0.2/32"), None, false).unwrap();
        assert_eq!(names(&st), ["france", "japon", "lab", "infra", "canada"]);
    }

    #[test]
    fn active_tunnels_are_limited() {
        let m = Manager::new(Fake::default());
        for i in 0..MAX_ACTIVE_TUNNELS {
            m.connect(&format!("t{i}"), &config(&format!("10.{i}.0.2/32"), &format!("10.{i}.0.0/24")), None, false)
                .unwrap();
        }
        let err = m.connect("trop", &config("10.99.0.2/32", "10.99.0.0/24"), None, false).unwrap_err();
        assert!(err.contains("au plus"), "{err}");
    }
}
