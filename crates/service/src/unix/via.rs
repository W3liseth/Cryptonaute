//! Interface réseau imposée à un tunnel (Linux et macOS) : liste des interfaces
//! qui portent une route par défaut, et route d'hôte vers un endpoint qui passe
//! par l'interface choisie plutôt que par la route par défaut du système.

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
    routes
        .iter()
        .filter(|r| r.get("type").is_none_or(|t| t == "unicast"))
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
/// table principale, remplaçant celle qui existe).
#[cfg(target_os = "linux")]
pub fn bind_endpoint(ip: IpAddr, dev: &str) -> anyhow::Result<()> {
    let family = if ip.is_ipv4() { "-4" } else { "-6" };
    let json = run("ip", &["-j", family, "route", "show", "table", "main", "dev", dev])
        .map_err(|_| anyhow!("interface réseau « {dev} » introuvable"))?;
    let gateway = best_route(&json, ip).ok_or_else(|| {
        anyhow!("l'interface « {dev} » n'a pas de route {} pour joindre {ip}", family_name(ip))
    })?;
    let host = format!("{ip}/{}", if ip.is_ipv4() { 32 } else { 128 });
    let mut args = vec![family, "route", "replace", host.as_str()];
    let gw = gateway.map(|g| g.to_string());
    if let Some(g) = &gw {
        args.extend(["via", g.as_str()]);
    }
    args.extend(["dev", dev, "table", "main"]);
    run("ip", &args).with_context(|| format!("route vers {ip} par « {dev} »"))?;
    log::debug!("{ip} joint par « {dev} »{}", gw.map(|g| format!(" via {g}")).unwrap_or_default());
    Ok(())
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

/// Fait passer le trafic vers `ip` par l'interface `dev`, à la place de la route
/// d'hôte posée par la bibliothèque WireGuard via la passerelle par défaut.
#[cfg(target_os = "macos")]
pub fn bind_endpoint(ip: IpAddr, dev: &str) -> anyhow::Result<()> {
    let (gateway, _) = defaults(ip.is_ipv4())?
        .into_iter()
        .find(|(_, d)| d == dev)
        .ok_or_else(|| anyhow!("l'interface « {dev} » n'a pas de passerelle {} pour joindre {ip}", family_name(ip)))?;
    let family = if ip.is_ipv4() { "-inet" } else { "-inet6" };
    let host = ip.to_string();
    let _ = Command::new("route").args(["-n", "delete", family, "-host", &host]).output();
    let mut args = vec!["-n", "add", family, "-host", host.as_str()];
    if gateway.starts_with("link#") {
        args.extend(["-interface", dev]);
    } else {
        args.push(gateway.as_str());
    }
    run("route", &args).with_context(|| format!("route vers {ip} par « {dev} »"))?;
    log::debug!("{ip} joint par « {dev} » via {gateway}");
    Ok(())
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
