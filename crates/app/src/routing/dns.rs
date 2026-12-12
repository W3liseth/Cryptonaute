//! Résolution DNS par l'interface d'une sortie : les noms demandés par une
//! application routée dans un tunnel sont résolus par les serveurs DNS de ce
//! tunnel, à travers lui, et non par le DNS du système (pas de fuite de noms).
//!
//! Client minimal (RFC 1035) : requêtes A et AAAA en UDP, réponses lues jusqu'aux
//! enregistrements d'adresse (les CNAME qui précèdent sont ignorés).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use super::net::Device;

const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;
const TIMEOUT: Duration = Duration::from_millis(2500);

/// Adresses de `host` selon les serveurs `servers`, joints par `device`. Seules
/// les familles d'adresses présentes sur l'interface sont demandées.
pub fn resolve(device: &Device, servers: &[IpAddr], host: &str) -> Result<Vec<IpAddr>, String> {
    let query_types: Vec<u16> = [(TYPE_A, true), (TYPE_AAAA, false)]
        .into_iter()
        .filter(|(_, v4)| device.has_family(*v4))
        .map(|(t, _)| t)
        .collect();
    let usable: Vec<IpAddr> = servers.iter().copied().filter(|s| device.has_family(s.is_ipv4())).take(3).collect();
    if usable.is_empty() {
        return Err("aucun serveur DNS du tunnel n’est joignable par son interface".into());
    }
    let mut last_error = String::new();
    for server in usable {
        let mut found = Vec::new();
        let mut answered = false;
        for &qtype in &query_types {
            match query(device, server, host, qtype) {
                Ok(addrs) => {
                    answered = true;
                    found.extend(addrs);
                }
                Err(e) => last_error = e,
            }
        }
        if !found.is_empty() {
            return Ok(found);
        }
        if answered {
            return Err(format!("{host} : nom inconnu"));
        }
    }
    Err(format!("résolution de {host} impossible : {last_error}"))
}

fn random_id() -> u16 {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish() as u16
}

/// Requête DNS (en-tête, question). `None` si le nom est invalide.
fn encode(id: u16, host: &str, qtype: u16) -> Option<Vec<u8>> {
    let host = host.trim_end_matches('.');
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return None;
    }
    let mut msg = Vec::with_capacity(18 + host.len());
    msg.extend_from_slice(&id.to_be_bytes());
    msg.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // RD, une question
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        msg.push(label.len() as u8);
        msg.extend_from_slice(label.as_bytes());
    }
    msg.push(0);
    msg.extend_from_slice(&qtype.to_be_bytes());
    msg.extend_from_slice(&1u16.to_be_bytes()); // classe IN
    Some(msg)
}

/// Saute un nom (étiquettes ou pointeur de compression) à partir de `pos`.
fn skip_name(msg: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *msg.get(pos)? as usize;
        if len == 0 {
            return Some(pos + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Some(pos + 2);
        }
        pos += 1 + len;
    }
}

fn u16_at(msg: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*msg.get(pos)?, *msg.get(pos + 1)?]))
}

/// Adresses de type `qtype` d'une réponse à la requête `id`.
fn decode(msg: &[u8], id: u16, qtype: u16) -> Result<Vec<IpAddr>, String> {
    let bad = || "réponse DNS invalide".to_string();
    if msg.len() < 12 || u16_at(msg, 0) != Some(id) || msg[2] & 0x80 == 0 {
        return Err(bad());
    }
    if msg[2] & 0x02 != 0 {
        return Err("réponse DNS tronquée".into());
    }
    match msg[3] & 0x0f {
        0 => {}
        3 => return Ok(Vec::new()), // NXDOMAIN
        code => return Err(format!("le serveur DNS a répondu par une erreur ({code})")),
    }
    let questions = u16_at(msg, 4).ok_or_else(bad)?;
    let answers = u16_at(msg, 6).ok_or_else(bad)?;
    let mut pos = 12;
    for _ in 0..questions {
        pos = skip_name(msg, pos).ok_or_else(bad)? + 4;
    }
    let mut out = Vec::new();
    for _ in 0..answers {
        pos = skip_name(msg, pos).ok_or_else(bad)?;
        let rtype = u16_at(msg, pos).ok_or_else(bad)?;
        let len = u16_at(msg, pos + 8).ok_or_else(bad)? as usize;
        let data = msg.get(pos + 10..pos + 10 + len).ok_or_else(bad)?;
        match (rtype, len) {
            (TYPE_A, 4) if qtype == TYPE_A => out.push(IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3]))),
            (TYPE_AAAA, 16) if qtype == TYPE_AAAA => {
                let bytes: [u8; 16] = data.try_into().map_err(|_| bad())?;
                out.push(IpAddr::V6(Ipv6Addr::from(bytes)));
            }
            _ => {}
        }
        pos += 10 + len;
    }
    Ok(out)
}

fn query(device: &Device, server: IpAddr, host: &str, qtype: u16) -> Result<Vec<IpAddr>, String> {
    let id = random_id();
    let msg = encode(id, host, qtype).ok_or_else(|| format!("nom d’hôte invalide : {host}"))?;
    let socket = device.udp(SocketAddr::new(server, 53)).map_err(|e| e.to_string())?;
    socket.set_read_timeout(Some(TIMEOUT)).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 1500];
    for _attempt in 0..2 {
        socket.send(&msg).map_err(|e| e.to_string())?;
        // Ignore les réponses qui ne correspondent pas à la requête.
        for _ in 0..4 {
            match socket.recv(&mut buf) {
                Ok(n) => match decode(&buf[..n], id, qtype) {
                    Err(e) if e == "réponse DNS invalide" => continue,
                    other => return other,
                },
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Err(format!("pas de réponse du serveur DNS {server}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Réponse à « example.org A » : un CNAME puis une adresse, avec compression.
    fn sample(id: u16) -> Vec<u8> {
        let mut m = encode(id, "example.org", TYPE_A).unwrap();
        m[2] = 0x81;
        m[3] = 0x80;
        m[7] = 2; // deux réponses
        m.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 6, 3, b'w', b'w', b'w', 0xc0, 12]);
        m.extend_from_slice(&[0xc0, 29, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 215, 14]);
        m
    }

    #[test]
    fn decodes_addresses_after_cname() {
        let addrs = decode(&sample(7), 7, TYPE_A).unwrap();
        assert_eq!(addrs, [IpAddr::from([93, 184, 215, 14])]);
        assert!(decode(&sample(7), 8, TYPE_A).is_err(), "identifiant différent");
        assert!(decode(&sample(7)[..40], 7, TYPE_A).is_err(), "réponse tronquée");
    }

    #[test]
    fn rejects_invalid_names() {
        assert!(encode(1, "", TYPE_A).is_none());
        assert!(encode(1, "a..b", TYPE_A).is_none());
        assert!(encode(1, &"a".repeat(64), TYPE_A).is_none());
        assert!(encode(1, "exämple.org", TYPE_A).is_none());
        assert_eq!(encode(1, "a.b.", TYPE_A).unwrap().len(), 12 + 5 + 4);
    }

    #[test]
    fn nxdomain_is_empty() {
        let mut m = sample(3);
        m[3] = 0x83;
        assert!(decode(&m, 3, TYPE_A).unwrap().is_empty());
    }
}
