//! Tunnels réservés aux applications (Linux et macOS) : aucune route système, mais
//! une route par défaut que seules les connexions liées à l'interface du tunnel
//! utilisent (`SO_BINDTODEVICE` sous Linux, `IP_BOUND_IF` sous macOS). Les
//! applications routées par Cryptonaute passent ainsi par le tunnel, et rien d'autre.
//!
//! - Linux : table de routage propre au tunnel (`default dev <interface>`), consultée
//!   par une règle `oif <interface>`, qui ne concerne que les sockets liés à cette
//!   interface ; les autres ne la voient jamais.
//! - macOS : route par défaut « scopée » sur l'interface (`-ifscope`), que le
//!   système n'utilise que pour les sockets liés à elle.

use std::process::Command;

use anyhow::{bail, Context};

fn run(cmd: &str, args: &[&str]) -> anyhow::Result<()> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("exécution de {cmd} impossible"))?;
    if !out.status.success() {
        bail!("{cmd} {} : {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Première table de routage des tunnels réservés aux applications (une par
/// interface `cryptonauteN` : table `TABLE_BASE + N`).
#[cfg(target_os = "linux")]
const TABLE_BASE: u32 = 52_000;
/// Priorité des règles `oif` : avant la table principale (32766) et les règles
/// d'un tunnel complet, après la table `local` (0).
#[cfg(target_os = "linux")]
const PRIORITY_BASE: u32 = 5_200;
/// Nombre maximal d'interfaces `cryptonauteN` (voir `tunnel::interface_name`).
#[cfg(target_os = "linux")]
const MAX_INTERFACES: u32 = 64;

/// Numéro de l'interface `cryptonauteN`.
#[cfg(target_os = "linux")]
fn index_of(ifname: &str) -> anyhow::Result<u32> {
    ifname
        .strip_prefix(super::tunnel::IFNAME_PREFIX)
        .and_then(|n| n.parse().ok())
        .filter(|n| *n < MAX_INTERFACES)
        .with_context(|| format!("nom d'interface inattendu : {ifname}"))
}

#[cfg(target_os = "linux")]
fn families(v4: bool, v6: bool) -> impl Iterator<Item = &'static str> {
    [("-4", v4), ("-6", v6)].into_iter().filter(|(_, on)| *on).map(|(f, _)| f)
}

/// Pose la route par défaut réservée aux connexions liées à `ifname`, pour chaque
/// famille d'adresses du tunnel.
#[cfg(target_os = "linux")]
pub fn add(ifname: &str, v4: bool, v6: bool) -> anyhow::Result<()> {
    let n = index_of(ifname)?;
    let table = (TABLE_BASE + n).to_string();
    let priority = (PRIORITY_BASE + n).to_string();
    remove(ifname);
    for family in families(v4, v6) {
        run("ip", &[family, "route", "replace", "default", "dev", ifname, "table", &table])
            .context("route du tunnel réservé aux applications")?;
        run("ip", &[family, "rule", "add", "oif", ifname, "lookup", &table, "priority", &priority])
            .context("règle du tunnel réservé aux applications")?;
    }
    Ok(())
}

/// Retire la règle et la table de `ifname` (sans effet si elles n'existent pas).
#[cfg(target_os = "linux")]
pub fn remove(ifname: &str) {
    if let Ok(n) = index_of(ifname) {
        clear(n);
    }
}

#[cfg(target_os = "linux")]
fn clear(n: u32) {
    let table = (TABLE_BASE + n).to_string();
    let priority = (PRIORITY_BASE + n).to_string();
    for family in ["-4", "-6"] {
        // Une règle par appel : on boucle tant qu'il en reste (16 au plus).
        for _ in 0..16 {
            let deleted = Command::new("ip")
                .args([family, "rule", "del", "priority", &priority, "lookup", &table])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !deleted {
                break;
            }
        }
        let _ = Command::new("ip")
            .args([family, "route", "flush", "table", &table])
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Retire les règles et tables laissées par une exécution précédente interrompue.
#[cfg(target_os = "linux")]
pub fn remove_stale() {
    for n in 0..MAX_INTERFACES {
        clear(n);
    }
}

/// Pose une route par défaut « scopée » sur `ifname` : seuls les sockets liés à
/// l'interface l'utilisent. Elle disparaît avec l'interface.
#[cfg(not(target_os = "linux"))]
pub fn add(ifname: &str, v4: bool, v6: bool) -> anyhow::Result<()> {
    for (family, on) in [("-inet", v4), ("-inet6", v6)] {
        if on {
            run("route", &["-q", "-n", "add", family, "default", "-interface", ifname, "-ifscope", ifname])
                .context("route du tunnel réservé aux applications")?;
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn remove(_ifname: &str) {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn interface_index() {
        assert_eq!(super::index_of("cryptonaute3").unwrap(), 3);
        assert!(super::index_of("cryptonaute64").is_err());
        assert!(super::index_of("wg0").is_err());
    }
}
