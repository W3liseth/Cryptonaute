//! Interface réseau imposée à un tunnel (Linux et macOS) : liste des interfaces
//! qui portent une route par défaut, et route d'hôte vers un endpoint qui passe
//! par l'interface choisie plutôt que par la route par défaut du système.
//!
//! Le serveur ne doit jamais être joint par une autre interface, même quand la
//! choisie tombe (perte du Wi-Fi) : sous Linux, une route « blackhole » de
//! métrique maximale prend alors le relais de la route d'hôte ; sous macOS, la
//! surveillance périodique remplace la route par une route « blackhole ». Dans
//! les deux cas, la route d'hôte est reposée quand l'interface revient.

use std::net::IpAddr;
use std::process::Command;

use anyhow::{anyhow, bail, Context};
use cryptonaute_common::ipc::NetInterface;

fn run(cmd: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("exécution de {cmd} impossible"))?;
    if !out.status.success() {
        bail!("{cmd} {} : {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn family_name(ip: IpAddr) -> &'static str {
    if ip.is_ipv4() {
        "IPv4"
    } else {
        "IPv6"
    }
}

// ---------- Linux (iproute2, sortie JSON) ----------

/// Interfaces des routes par défaut d'une sortie `ip -j route show default`.
#[cfg(any(test, target_os = "linux"))]
fn default_route_devs(json: &str) -> Vec<String> {
    let routes: Vec<serde_json::Value> = serde_json::from_str(json).unwrap_or_default();
    routes
        .iter()
        .filter(|r| r.get("type").is_none_or(|t| t == "unicast"))
        .filter_map(|r| r.get("dev")?.as_str().map(str::to_string))
        .collect()
}

/// Route la plus spécifique vers `ip` parmi celles d'une interface (sortie de
/// `ip -j route show table main dev <interface>`) : `Some(passerelle)`, la
/// passerelle étant absente si la destination est sur le lien.
#[cfg(any(test, target_os = "linux"))]
fn best_route(json: &str, ip: IpAddr) -> Option<Option<IpAddr>> {
    let routes: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    best_of(routes.iter(), ip)
}

#[cfg(any(test, target_os = "linux"))]
fn is_unicast(r: &serde_json::Value) -> bool {
    r.get("type").is_none_or(|t| t == "unicast")
}

#[cfg(any(test, target_os = "linux"))]
fn best_of<'a>(routes: impl Iterator<Item = &'a serde_json::Value>, ip: IpAddr) -> Option<Option<IpAddr>> {
    routes
        .filter(|r| is_unicast(r))
        .filter_map(|r| {
            let dst = r.get("dst")?.as_str()?;
            let net: ipnet::IpNet = match dst {
                "default" if ip.is_ipv4() => "0.0.0.0/0".parse().ok()?,
                "default" => "::/0".parse().ok()?,
                d => d.parse().or_else(|_| d.parse::<IpAddr>().map(ipnet::IpNet::from)).ok()?,
            };
            let gateway = r.get("gateway").and_then(|g| g.as_str()?.parse::<IpAddr>().ok());
            net.contains(&ip).then_some((net.prefix_len(), gateway))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, gateway)| gateway)
}

/// Ce que la surveillance doit corriger pour l'endpoint `ip` lié à `dev`.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, PartialEq)]
struct Plan {
    /// La route « blackhole » de secours a disparu.
    block_missing: bool,
    /// Route d'hôte à reposer par `dev`, avec sa passerelle (`None` : sur le lien).
    rebind: Option<Option<IpAddr>>,
}

/// Compare la table principale (`ip -j route show table main`) à l'état voulu pour
/// l'endpoint `ip` lié à `dev`. Si `dev` n'a plus de route, rien n'est reposé : la
/// route « blackhole » bloque le serveur jusqu'à son retour.
#[cfg(any(test, target_os = "linux"))]
fn plan(json: &str, ip: IpAddr, dev: &str) -> Plan {
    let routes: Vec<serde_json::Value> = serde_json::from_str(json).unwrap_or_default();
    let is_host = |r: &serde_json::Value| {
        r.get("dst").and_then(|d| d.as_str()).is_some_and(|d| {
            d.split_once('/').map_or(d, |(a, _)| a).parse::<IpAddr>().is_ok_and(|a| a == ip)
                && d.split_once('/').is_none_or(|(_, len)| len == if ip.is_ipv4() { "32" } else { "128" })
        })
    };
    let dev_of = |r: &serde_json::Value| r.get("dev").and_then(|d| d.as_str()).map(str::to_string);
    let gateway_of = |r: &serde_json::Value| r.get("gateway").and_then(|g| g.as_str()?.parse::<IpAddr>().ok());
    let metric = |r: &serde_json::Value| r.get("metric").and_then(serde_json::Value::as_u64).unwrap_or(0);

    let block_missing = !routes.iter().any(|r| is_host(r) && r.get("type").is_some_and(|t| t == "blackhole"));
    let current = routes
        .iter()
        .filter(|r| is_host(r) && is_unicast(r))
        .min_by_key(|r| metric(r))
        .map(|r| (dev_of(r), gateway_of(r)));
    let wanted = best_of(routes.iter().filter(|r| !is_host(r) && dev_of(r).as_deref() == Some(dev)), ip);
    let rebind = wanted.filter(|gw| current != Some((Some(dev.to_string()), *gw)));
    Plan { block_missing, rebind }
}

/// Protocole (au sens d'iproute2) des routes « blackhole » de Cryptonaute, pour
/// les retrouver après un arrêt brutal du service.
#[cfg(target_os = "linux")]
const BLOCK_PROTO: &str = "241";
/// Métrique maximale : la route « blackhole » ne sert qu'en l'absence de toute autre.
#[cfg(target_os = "linux")]
const BLOCK_METRIC: &str = "4294967295";

#[cfg(target_os = "linux")]
fn host(ip: IpAddr) -> String {
    format!("{ip}/{}", if ip.is_ipv4() { 32 } else { 128 })
}

#[cfg(target_os = "linux")]
fn family_flag(ip: IpAddr) -> &'static str {
    if ip.is_ipv4() {
        "-4"
    } else {
        "-6"
    }
}

/// Interdit de joindre `ip` par la route par défaut : la route « blackhole » prend
/// le relais dès que la route d'hôte disparaît.
#[cfg(target_os = "linux")]
fn block(ip: IpAddr) -> anyhow::Result<()> {
    let host = host(ip);
    run(
        "ip",
        &[family_flag(ip), "route", "replace", "blackhole", &host, "metric", BLOCK_METRIC, "proto", BLOCK_PROTO, "table", "main"],
    )
    .with_context(|| format!("blocage de {ip} hors de l'interface choisie"))?;
    Ok(())
}

/// Retire la route « blackhole » vers `ip`, si elle existe.
#[cfg(target_os = "linux")]
pub fn unblock(ip: IpAddr) {
    let _ = Command::new("ip")
        .args([family_flag(ip), "route", "del", "blackhole", &host(ip), "metric", BLOCK_METRIC, "table", "main"])
        .stderr(std::process::Stdio::null())
        .status();
}

/// Retire les routes « blackhole » laissées par une exécution interrompue.
#[cfg(target_os = "linux")]
pub fn remove_stale_blocks() {
    for family in ["-4", "-6"] {
        let _ = Command::new("ip")
            .args([family, "route", "flush", "table", "main", "proto", BLOCK_PROTO])
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Pose la route d'hôte vers `ip` par `dev`, avec la passerelle `gateway`.
#[cfg(target_os = "linux")]
fn set_route(ip: IpAddr, dev: &str, gateway: Option<IpAddr>) -> anyhow::Result<()> {
    let host = host(ip);
    let gw = gateway.map(|g| g.to_string());
    let mut args = vec![family_flag(ip), "route", "replace", host.as_str()];
    if let Some(g) = &gw {
        args.extend(["via", g.as_str()]);
    }
    args.extend(["dev", dev, "table", "main"]);
    run("ip", &args).with_context(|| format!("route vers {ip} par « {dev} »"))?;
    log::debug!("{ip} joint par « {dev} »{}", gw.map(|g| format!(" via {g}")).unwrap_or_default());
    Ok(())
}

/// Surveillance : repose la route d'hôte vers `ip` quand `dev` revient (ou change
/// de passerelle), et la route « blackhole » si elle a disparu.
#[cfg(target_os = "linux")]
pub fn ensure_endpoint(ip: IpAddr, dev: &str) {
    let json = match run("ip", &["-j", family_flag(ip), "route", "show", "table", "main"]) {
        Ok(json) => json,
        Err(e) => return log::debug!("lecture des routes : {e:#}"),
    };
    let plan = plan(&json, ip, dev);
    if plan.block_missing {
        if let Err(e) = block(ip) {
            log::warn!("{e:#}");
        }
    }
    if let Some(gateway) = plan.rebind {
        match set_route(ip, dev, gateway) {
            Ok(()) => log::info!("{ip} de nouveau joint par « {dev} »"),
            Err(e) => log::warn!("{e:#}"),
        }
    }
}

#[cfg(target_os = "linux")]
pub fn interfaces(ours: &[&str]) -> anyhow::Result<Vec<NetInterface>> {
    let mut names: Vec<String> = Vec::new();
    for family in ["-4", "-6"] {
        let json = run("ip", &["-j", family, "route", "show", "default"])?;
        names.extend(default_route_devs(&json));
    }
    names.retain(|n| n != "lo" && !ours.contains(&n.as_str()));
    names.sort();
    names.dedup();
    let sys = std::path::Path::new("/sys/class/net");
    Ok(names
        .into_iter()
        .map(|name| {
            let description = if sys.join(&name).join("wireless").exists() {
                "Wi-Fi"
            } else if sys.join(&name).join("device").exists() {
                "Ethernet"
            } else {
                ""
            };
            NetInterface { name, description: description.into() }
        })
        .collect())
}

/// Fait passer le trafic vers `ip` par l'interface `dev` (route d'hôte dans la
/// table principale, remplaçant celle qui existe), et uniquement par elle.
#[cfg(target_os = "linux")]
pub fn bind_endpoint(ip: IpAddr, dev: &str) -> anyhow::Result<()> {
    let json = run("ip", &["-j", family_flag(ip), "route", "show", "table", "main", "dev", dev])
        .map_err(|_| anyhow!("interface réseau « {dev} » introuvable"))?;
    let gateway = best_route(&json, ip).ok_or_else(|| {
        anyhow!("l'interface « {dev} » n'a pas de route {} pour joindre {ip}", family_name(ip))
    })?;
    block(ip)?;
    set_route(ip, dev, gateway)
}

// ---------- macOS (netstat / route) ----------

/// Routes par défaut d'une sortie `netstat -rn -f inet|inet6` : (passerelle, interface).
#[cfg(any(test, target_os = "macos"))]
fn netstat_defaults(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            (cols.first() == Some(&"default") && cols.len() >= 4).then(|| (cols[1].to_string(), cols[3].to_string()))
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn defaults(ip_v4: bool) -> anyhow::Result<Vec<(String, String)>> {
    Ok(netstat_defaults(&run("netstat", &["-rn", "-f", if ip_v4 { "inet" } else { "inet6" }])?))
}

#[cfg(target_os = "macos")]
pub fn interfaces(ours: &[&str]) -> anyhow::Result<Vec<NetInterface>> {
    let mut names: Vec<String> = defaults(true)?.into_iter().chain(defaults(false)?).map(|(_, dev)| dev).collect();
    names.retain(|n| n != "lo0" && !ours.contains(&n.as_str()));
    names.sort();
    names.dedup();
    Ok(names.into_iter().map(|name| NetInterface { name, description: String::new() }).collect())
}

/// Passerelle de l'interface `dev` pour la famille de `ip`.
#[cfg(target_os = "macos")]
fn gateway_of(ip: IpAddr, dev: &str) -> anyhow::Result<Option<String>> {
    Ok(defaults(ip.is_ipv4())?.into_iter().find(|(_, d)| d == dev).map(|(g, _)| g))
}

#[cfg(target_os = "macos")]
fn family_flag(ip: IpAddr) -> &'static str {
    if ip.is_ipv4() {
        "-inet"
    } else {
        "-inet6"
    }
}

/// Remplace la route d'hôte vers `ip` par une route via `gateway` sur `dev`.
#[cfg(target_os = "macos")]
fn set_route(ip: IpAddr, dev: &str, gateway: &str) -> anyhow::Result<()> {
    let family = family_flag(ip);
    let host = ip.to_string();
    let _ = Command::new("route").args(["-n", "delete", family, "-host", &host]).output();
    let mut args = vec!["-n", "add", family, "-host", host.as_str()];
    if gateway.starts_with("link#") {
        args.extend(["-interface", dev]);
    } else {
        args.push(gateway);
    }
    run("route", &args).with_context(|| format!("route vers {ip} par « {dev} »"))?;
    log::debug!("{ip} joint par « {dev} » via {gateway}");
    Ok(())
}

/// Fait passer le trafic vers `ip` par l'interface `dev`, à la place de la route
/// d'hôte posée par la bibliothèque WireGuard via la passerelle par défaut.
#[cfg(target_os = "macos")]
pub fn bind_endpoint(ip: IpAddr, dev: &str) -> anyhow::Result<()> {
    let gateway = gateway_of(ip, dev)?
        .ok_or_else(|| anyhow!("l'interface « {dev} » n'a pas de passerelle {} pour joindre {ip}", family_name(ip)))?;
    set_route(ip, dev, &gateway)
}

/// Route d'hôte actuelle d'après `route -n get` : (passerelle, interface,
/// « blackhole »), ou `None` si aucune route d'hôte vers `ip` n'existe.
#[cfg(any(test, target_os = "macos"))]
fn current_route(text: &str, ip: IpAddr) -> Option<(Option<String>, Option<String>, bool)> {
    let field = |name: &str| {
        text.lines()
            .filter_map(|l| l.trim().split_once(':'))
            .find(|(k, _)| k.trim() == name)
            .map(|(_, v)| v.trim().to_string())
    };
    let destination = field("destination")?;
    if destination.parse::<IpAddr>().ok() != Some(ip) {
        return None;
    }
    let blackhole = field("flags").is_some_and(|f| f.contains("BLACKHOLE"));
    Some((field("gateway"), field("interface"), blackhole))
}

/// Surveillance : sans passerelle sur `dev` (Wi-Fi perdu…), le serveur est bloqué
/// par une route « blackhole » ; quand elle revient (ou change), la route d'hôte
/// par `dev` est reposée.
#[cfg(target_os = "macos")]
pub fn ensure_endpoint(ip: IpAddr, dev: &str) {
    let gateway = match gateway_of(ip, dev) {
        Ok(g) => g,
        Err(e) => return log::debug!("lecture des routes : {e:#}"),
    };
    let host = ip.to_string();
    let current = run("route", &["-n", "get", family_flag(ip), &host]).ok().and_then(|t| current_route(&t, ip));
    match gateway {
        Some(gw) => {
            let fine = current.as_ref().is_some_and(|(g, i, blackhole)| {
                !blackhole && i.as_deref() == Some(dev) && (gw.starts_with("link#") || g.as_deref() == Some(gw.as_str()))
            });
            if !fine {
                match set_route(ip, dev, &gw) {
                    Ok(()) => log::info!("{ip} de nouveau joint par « {dev} »"),
                    Err(e) => log::warn!("{e:#}"),
                }
            }
        }
        None if current.as_ref().is_some_and(|(_, _, blackhole)| *blackhole) => {}
        None => {
            let family = family_flag(ip);
            let loopback = if ip.is_ipv4() { "127.0.0.1" } else { "::1" };
            let _ = Command::new("route").args(["-n", "delete", family, "-host", &host]).output();
            match run("route", &["-n", "add", family, "-host", &host, loopback, "-blackhole"]) {
                Ok(_) => log::warn!("« {dev} » indisponible : {ip} bloqué jusqu'à son retour"),
                Err(e) => log::error!("blocage de {ip} impossible : {e:#}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_devices() {
        let json = r#"[{"dst":"default","gateway":"192.168.1.1","dev":"wlp3s0","protocol":"dhcp","metric":600,"flags":[]},
            {"dst":"default","gateway":"10.0.0.1","dev":"enp2s0","metric":100,"flags":[]},
            {"type":"unreachable","dst":"default","dev":"lo","flags":[]}]"#;
        assert_eq!(default_route_devs(json), ["wlp3s0", "enp2s0"]);
        assert!(default_route_devs("").is_empty());
    }

    #[test]
    fn most_specific_route_of_device() {
        let json = r#"[{"dst":"default","gateway":"192.168.1.1","protocol":"dhcp","metric":600,"flags":[]},
            {"dst":"192.168.1.0/24","protocol":"kernel","scope":"link","prefsrc":"192.168.1.20","flags":[]},
            {"dst":"203.0.113.7","gateway":"192.168.1.254","flags":[]}]"#;
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(best_route(json, ip("198.51.100.1")), Some(Some(ip("192.168.1.1"))));
        assert_eq!(best_route(json, ip("192.168.1.77")), Some(None));
        assert_eq!(best_route(json, ip("203.0.113.7")), Some(Some(ip("192.168.1.254"))));
        // Aucune route de l'interface ne couvre la destination.
        let lan = r#"[{"dst":"192.168.1.0/24","scope":"link","flags":[]}]"#;
        assert_eq!(best_route(lan, ip("198.51.100.1")), None);
        assert_eq!(best_route("[]", ip("2001:db8::1")), None);
        let v6 = r#"[{"dst":"default","gateway":"fe80::1","flags":[]}]"#;
        assert_eq!(best_route(v6, ip("2001:db8::1")), Some(Some(ip("fe80::1"))));
    }

    #[test]
    fn watch_plan() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let ep = ip("198.51.100.1");
        let block = r#"{"type":"blackhole","dst":"198.51.100.1","protocol":"241","metric":4294967295,"flags":[]}"#;
        let defaults = r#"{"dst":"default","gateway":"10.0.1.1","dev":"eth-a","metric":100,"flags":[]},
            {"dst":"default","gateway":"10.0.2.1","dev":"eth-b","metric":200,"flags":[]},
            {"dst":"10.0.2.0/24","dev":"eth-b","scope":"link","flags":[]}"#;
        // Tout est en place.
        let ok = format!(r#"[{defaults},{block},{{"dst":"198.51.100.1","gateway":"10.0.2.1","dev":"eth-b","flags":[]}}]"#);
        assert_eq!(plan(&ok, ep, "eth-b"), Plan { block_missing: false, rebind: None });
        // eth-b revenue, mais sa route d'hôte a disparu : à reposer.
        let gone = format!("[{defaults},{block}]");
        assert_eq!(plan(&gone, ep, "eth-b"), Plan { block_missing: false, rebind: Some(Some(ip("10.0.2.1"))) });
        // Route d'hôte par une autre interface (bibliothèque WireGuard) : à remplacer.
        let other = format!(r#"[{defaults},{block},{{"dst":"198.51.100.1","gateway":"10.0.1.1","dev":"eth-a","flags":[]}}]"#);
        assert_eq!(plan(&other, ep, "eth-b").rebind, Some(Some(ip("10.0.2.1"))));
        // eth-b absente : rien à reposer, le blackhole bloque ; puis blackhole disparu.
        let down = format!(r#"[{{"dst":"default","gateway":"10.0.1.1","dev":"eth-a","flags":[]}},{block}]"#);
        assert_eq!(plan(&down, ep, "eth-b"), Plan { block_missing: false, rebind: None });
        assert_eq!(plan("[]", ep, "eth-b"), Plan { block_missing: true, rebind: None });
        // Notation avec préfixe, et adresse voisine qui n'est pas l'endpoint.
        let prefixed = format!(r#"[{defaults},{block},{{"dst":"198.51.100.1/32","gateway":"10.0.2.1","dev":"eth-b","flags":[]}}]"#);
        assert_eq!(plan(&prefixed, ep, "eth-b").rebind, None);
        assert!(plan(&ok, ip("198.51.100.10"), "eth-b").block_missing);
    }

    #[test]
    fn route_get_output() {
        let ip: IpAddr = "198.51.100.1".parse().unwrap();
        let bound = "   route to: 198.51.100.1\ndestination: 198.51.100.1\n    gateway: 192.168.1.1\n  interface: en0\n      flags: <UP,GATEWAY,HOST,DONE,STATIC>\n";
        assert_eq!(current_route(bound, ip), Some((Some("192.168.1.1".into()), Some("en0".into()), false)));
        let blocked = "   route to: 198.51.100.1\ndestination: 198.51.100.1\n    gateway: 127.0.0.1\n  interface: lo0\n      flags: <UP,GATEWAY,HOST,DONE,STATIC,BLACKHOLE>\n";
        assert_eq!(current_route(blocked, ip).map(|r| r.2), Some(true));
        let default = "   route to: 198.51.100.1\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en0\n";
        assert_eq!(current_route(default, ip), None);
    }

    #[test]
    fn netstat_default_routes() {
        let text = "Routing tables\n\nInternet:\nDestination        Gateway            Flags               Netif Expire\n\
                    default            192.168.1.1        UGScg                 en0       \n\
                    default            link#18            UCSIg               utun3       \n\
                    127                127.0.0.1          UCS                   lo0       \n";
        assert_eq!(
            netstat_defaults(text),
            [("192.168.1.1".to_string(), "en0".to_string()), ("link#18".to_string(), "utun3".to_string())]
        );
    }
}
