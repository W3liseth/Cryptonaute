//! Proxy local d'une sortie : SOCKS5 et HTTP (`CONNECT` et requêtes absolues) sur
//! le même port, n'écoutant que sur `127.0.0.1`. Chaque connexion sortante est liée
//! à l'interface de la sortie ; si celle-ci est indisponible (tunnel déconnecté,
//! Wi-Fi perdu), la connexion est refusée : jamais de repli sur une autre interface.
//!
//! `GET /cryptonaute/sorties` (requête directe, sans proxy) renvoie la liste des
//! sorties : l'extension de navigateur s'en sert pour proposer ses choix.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use super::dns;
use super::net::Device;

/// Connexions simultanées au plus par sortie (deux fils d'exécution chacune).
const MAX_CONNECTIONS: usize = 512;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Délai accordé au client pour envoyer sa demande.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HEADER: usize = 16 * 1024;
const STACK_SIZE: usize = 128 * 1024;

/// Interface et DNS d'une sortie prête.
#[derive(Clone, Debug)]
pub struct Binding {
    pub device: Device,
    /// Serveurs DNS joints par l'interface (vide : résolution du système).
    pub dns: Vec<IpAddr>,
}

/// Sortie en service : port d'écoute, interface actuelle et compteurs.
pub struct Gate {
    name: RwLock<String>,
    pub port: u16,
    binding: RwLock<Result<Binding, String>>,
    pub active: AtomicUsize,
    pub rx: AtomicU64,
    pub tx: AtomicU64,
    stop: AtomicBool,
    /// Erreur d'écoute (port déjà utilisé…).
    pub error: Mutex<Option<String>>,
    /// Dernière connexion refusée ou en échec.
    pub last_failure: Mutex<Option<String>>,
}

/// Liste des sorties servie par `GET /cryptonaute/sorties` (JSON).
static DIRECTORY: Mutex<String> = Mutex::new(String::new());

pub fn set_directory(json: String) {
    *DIRECTORY.lock().unwrap_or_else(|e| e.into_inner()) = json;
}

impl Gate {
    pub fn new(name: &str, port: u16) -> Arc<Gate> {
        Arc::new(Gate {
            name: RwLock::new(name.to_string()),
            port,
            binding: RwLock::new(Err("en attente".into())),
            active: AtomicUsize::new(0),
            rx: AtomicU64::new(0),
            tx: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            error: Mutex::new(None),
            last_failure: Mutex::new(None),
        })
    }

    pub fn name(&self) -> String {
        self.name.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_name(&self, name: &str) {
        *self.name.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
    }

    pub fn set_binding(&self, binding: Result<Binding, String>) {
        *self.binding.write().unwrap_or_else(|e| e.into_inner()) = binding;
    }

    pub fn binding(&self) -> Result<Binding, String> {
        self.binding.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn listen_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Ouvre le port et accepte les connexions dans un fil d'exécution dédié.
    pub fn start(self: &Arc<Self>) {
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)) {
            Ok(l) => l,
            Err(e) => {
                let msg = if e.kind() == io::ErrorKind::AddrInUse {
                    format!("le port {} est déjà utilisé", self.port)
                } else {
                    format!("écoute sur le port {} impossible : {e}", self.port)
                };
                *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                return;
            }
        };
        let gate = Arc::clone(self);
        let _ = std::thread::Builder::new().name(format!("sortie-{}", self.port)).spawn(move || {
            for stream in listener.incoming() {
                if gate.stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                // Le port n'écoute que sur 127.0.0.1 : on le vérifie tout de même.
                if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
                    continue;
                }
                if gate.active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    continue;
                }
                gate.active.fetch_add(1, Ordering::SeqCst);
                let g = Arc::clone(&gate);
                let spawned = std::thread::Builder::new().stack_size(STACK_SIZE).spawn(move || {
                    let _ = handle(stream, &g);
                    g.active.fetch_sub(1, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    gate.active.fetch_sub(1, Ordering::SeqCst);
                }
            }
        });
    }

    /// Arrête l'écoute (les connexions en cours se terminent d'elles-mêmes).
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        // Débloque `accept`.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(300));
    }
}

/// Destination demandée par le client.
#[derive(Debug, PartialEq, Eq)]
enum Dest {
    Ip(SocketAddr),
    Name(String, u16),
}

/// Cause d'un échec d'ouverture, traduite en code SOCKS ou HTTP.
#[derive(Debug)]
enum Failure {
    Unavailable(String),
    Forbidden(String),
    Unreachable(String),
    Refused(String),
}

impl Failure {
    fn socks_code(&self) -> u8 {
        match self {
            Failure::Unavailable(_) => 0x03,
            Failure::Forbidden(_) => 0x02,
            Failure::Unreachable(_) => 0x04,
            Failure::Refused(_) => 0x05,
        }
    }

    fn message(&self) -> &str {
        match self {
            Failure::Unavailable(m) | Failure::Forbidden(m) | Failure::Unreachable(m) | Failure::Refused(m) => m,
        }
    }
}

/// Destinations jamais jointes par une sortie (services locaux du poste).
fn forbidden(ip: &IpAddr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || ip.is_multicast()
}

/// Ouvre la connexion vers `dest` par l'interface de la sortie.
fn open(gate: &Gate, dest: &Dest) -> Result<TcpStream, Failure> {
    let binding = gate.binding().map_err(|e| Failure::Unavailable(format!("sortie « {} » indisponible : {e}", gate.name())))?;
    let addrs: Vec<SocketAddr> = match dest {
        Dest::Ip(a) => vec![*a],
        Dest::Name(host, port) => match host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, *port)],
            Err(_) if !binding.dns.is_empty() => dns::resolve(&binding.device, &binding.dns, host)
                .map_err(Failure::Unreachable)?
                .into_iter()
                .map(|ip| SocketAddr::new(ip, *port))
                .collect(),
            Err(_) => (host.as_str(), *port)
                .to_socket_addrs()
                .map_err(|e| Failure::Unreachable(format!("résolution de {host} impossible : {e}")))?
                .collect(),
        },
    };
    if addrs.iter().any(|a| forbidden(&a.ip())) {
        return Err(Failure::Forbidden("destination locale refusée".into()));
    }
    let usable: Vec<SocketAddr> = addrs.into_iter().filter(|a| binding.device.has_family(a.is_ipv4())).collect();
    if usable.is_empty() {
        return Err(Failure::Unreachable(format!("aucune adresse joignable par « {} »", binding.device.name)));
    }
    let mut last = None;
    for addr in usable.iter().take(4) {
        match binding.device.connect(*addr, CONNECT_TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    let e = last.expect("au moins une tentative");
    Err(match e.kind() {
        io::ErrorKind::ConnectionRefused => Failure::Refused(format!("connexion refusée : {e}")),
        io::ErrorKind::Other => Failure::Unavailable(e.to_string()),
        _ => Failure::Unreachable(e.to_string()),
    })
}

fn handle(client: TcpStream, gate: &Gate) -> io::Result<()> {
    client.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    client.set_nodelay(true)?;
    let mut first = [0u8; 1];
    if client.peek(&mut first)? == 0 {
        return Ok(());
    }
    if first[0] == 5 {
        socks5(client, gate)
    } else {
        http(client, gate)
    }
}

// ---------- SOCKS5 (RFC 1928, sans authentification, CONNECT seulement) ----------

fn read_exact<const N: usize>(s: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut buf = [0u8; N];
    s.read_exact(&mut buf)?;
    Ok(buf)
}

fn socks_reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0])
}

fn socks5(mut client: TcpStream, gate: &Gate) -> io::Result<()> {
    let [_, n] = read_exact::<2>(&mut client)?;
    let mut methods = vec![0u8; n as usize];
    client.read_exact(&mut methods)?;
    if !methods.contains(&0) {
        return client.write_all(&[5, 0xff]);
    }
    client.write_all(&[5, 0])?;
    let [ver, cmd, _, atyp] = read_exact::<4>(&mut client)?;
    if ver != 5 {
        return Ok(());
    }
    let dest = match atyp {
        1 => {
            let ip = read_exact::<4>(&mut client)?;
            let port = u16::from_be_bytes(read_exact::<2>(&mut client)?);
            Dest::Ip(SocketAddr::from((ip, port)))
        }
        4 => {
            let ip = read_exact::<16>(&mut client)?;
            let port = u16::from_be_bytes(read_exact::<2>(&mut client)?);
            Dest::Ip(SocketAddr::from((ip, port)))
        }
        3 => {
            let [len] = read_exact::<1>(&mut client)?;
            let mut name = vec![0u8; len as usize];
            client.read_exact(&mut name)?;
            let port = u16::from_be_bytes(read_exact::<2>(&mut client)?);
            Dest::Name(String::from_utf8_lossy(&name).into_owned(), port)
        }
        _ => return socks_reply(&mut client, 0x08),
    };
    if cmd != 1 {
        return socks_reply(&mut client, 0x07);
    }
    match open(gate, &dest) {
        Ok(remote) => {
            socks_reply(&mut client, 0)?;
            relay(client, remote, gate, &[]);
            Ok(())
        }
        Err(f) => {
            log_failure(gate, &f);
            socks_reply(&mut client, f.socks_code())
        }
    }
}

fn log_failure(gate: &Gate, f: &Failure) {
    *gate.last_failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(f.message().to_string());
}

// ---------- HTTP (CONNECT et requêtes en forme absolue) ----------

/// Lit l'en-tête de la requête ; renvoie (en-tête, octets déjà reçus après lui).
fn read_header(client: &mut TcpStream) -> io::Result<Option<(String, Vec<u8>)>> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        let n = client.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(end + 4);
            return Ok(Some((String::from_utf8_lossy(&buf).into_owned(), rest)));
        }
        if buf.len() > MAX_HEADER {
            return Ok(None);
        }
    }
}

fn http_error(client: &mut TcpStream, status: &str, message: &str) -> io::Result<()> {
    let body = format!("Cryptonaute : {message}\n");
    write!(
        client,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// `hôte:port` (crochets autorisés pour IPv6), port par défaut `default`.
fn split_host(authority: &str, default: u16) -> Option<(String, u16)> {
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None if after.is_empty() => default,
            None => return None,
        };
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
        None => Some((authority.to_string(), default)),
    }
    .filter(|(h, _)| !h.is_empty())
}

fn dest_of(host: String, port: u16) -> Dest {
    match host.parse::<IpAddr>() {
        Ok(ip) => Dest::Ip(SocketAddr::new(ip, port)),
        Err(_) => Dest::Name(host, port),
    }
}

fn http(mut client: TcpStream, gate: &Gate) -> io::Result<()> {
    let Some((header, rest)) = read_header(&mut client)? else { return Ok(()) };
    let mut lines = header.split("\r\n");
    let request = lines.next().unwrap_or_default();
    let mut parts = request.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return http_error(&mut client, "400 Bad Request", "requête invalide");
    };

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = split_host(target, 443) else {
            return http_error(&mut client, "400 Bad Request", "destination invalide");
        };
        return match open(gate, &dest_of(host, port)) {
            Ok(remote) => {
                client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
                relay(client, remote, gate, &rest);
                Ok(())
            }
            Err(f) => {
                log_failure(gate, &f);
                http_error(&mut client, "502 Bad Gateway", f.message())
            }
        };
    }

    if target.starts_with('/') {
        return local_endpoint(&mut client, gate, method, target, lines);
    }

    let Some(url) = target.strip_prefix("http://") else {
        return http_error(&mut client, "400 Bad Request", "seules les adresses http:// sont relayées sans CONNECT");
    };
    let (authority, path) = match url.find('/') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, "/"),
    };
    let Some((host, port)) = split_host(authority, 80) else {
        return http_error(&mut client, "400 Bad Request", "destination invalide");
    };
    let mut out = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|l| !l.is_empty()) {
        let name = line.split(':').next().unwrap_or_default().trim().to_ascii_lowercase();
        if !matches!(name.as_str(), "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive") {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    // Une requête par connexion : le relais reste un simple tuyau.
    out.push_str("Connection: close\r\n\r\n");
    match open(gate, &dest_of(host, port)) {
        Ok(mut remote) => {
            remote.write_all(out.as_bytes())?;
            relay(client, remote, gate, &rest);
            Ok(())
        }
        Err(f) => {
            log_failure(gate, &f);
            http_error(&mut client, "502 Bad Gateway", f.message())
        }
    }
}

/// Requête adressée au proxy lui-même : liste des sorties pour l'extension.
fn local_endpoint<'a>(
    client: &mut TcpStream,
    gate: &Gate,
    method: &str,
    path: &str,
    headers: impl Iterator<Item = &'a str>,
) -> io::Result<()> {
    // Protection contre le « DNS rebinding » : l'hôte doit être local.
    let host_ok = headers
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("host"))
        .is_some_and(|(_, v)| {
            let v = v.trim();
            v == format!("127.0.0.1:{}", gate.port) || v == format!("localhost:{}", gate.port)
        });
    if method != "GET" || path != "/cryptonaute/sorties" || !host_ok {
        return http_error(client, "404 Not Found", "proxy local de Cryptonaute");
    }
    let body = DIRECTORY.lock().unwrap_or_else(|e| e.into_inner()).clone();
    write!(
        client,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Copie `from` vers `to` en comptant les octets, puis ferme l'écriture de `to`.
fn pump(mut from: TcpStream, mut to: TcpStream, counter: &AtomicU64) {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
                counter.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

/// Relaie les deux sens jusqu'à la fermeture. `early` : octets déjà lus du client.
fn relay(client: TcpStream, mut remote: TcpStream, gate: &Gate, early: &[u8]) {
    let _ = client.set_read_timeout(None);
    if !early.is_empty() && remote.write_all(early).is_err() {
        return;
    }
    gate.tx.fetch_add(early.len() as u64, Ordering::Relaxed);
    let (Ok(c2), Ok(r2)) = (client.try_clone(), remote.try_clone()) else { return };
    std::thread::scope(|s| {
        let up = std::thread::Builder::new().stack_size(STACK_SIZE).spawn_scoped(s, || pump(c2, r2, &gate.tx));
        pump(remote, client, &gate.rx);
        if let Ok(h) = up {
            let _ = h.join();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_parsing() {
        assert_eq!(split_host("example.org:8443", 443), Some(("example.org".into(), 8443)));
        assert_eq!(split_host("example.org", 80), Some(("example.org".into(), 80)));
        assert_eq!(split_host("[2001:db8::1]:443", 80), Some(("2001:db8::1".into(), 443)));
        assert_eq!(split_host("[2001:db8::1]", 80), Some(("2001:db8::1".into(), 80)));
        assert_eq!(split_host("user@example.org:81", 80), Some(("example.org".into(), 81)));
        assert_eq!(split_host(":80", 80), None);
        assert_eq!(split_host("a:b", 80), None);
        assert_eq!(dest_of("10.0.0.1".into(), 80), Dest::Ip("10.0.0.1:80".parse().unwrap()));
    }

    #[test]
    fn local_destinations_are_forbidden() {
        assert!(forbidden(&"127.0.0.1".parse().unwrap()));
        assert!(forbidden(&"::1".parse().unwrap()));
        assert!(forbidden(&"0.0.0.0".parse().unwrap()));
        assert!(!forbidden(&"93.184.215.14".parse().unwrap()));
    }

    /// Sortie indisponible : la connexion est refusée (code SOCKS 3, HTTP 502).
    #[test]
    fn unavailable_exit_refuses() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let gate = Gate::new("test", port);
        gate.set_binding(Err("tunnel déconnecté".into()));
        gate.start();
        assert!(gate.listen_error().is_none());

        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(&[5, 1, 0]).unwrap();
        assert_eq!(read_exact::<2>(&mut s).unwrap(), [5, 0]);
        s.write_all(&[5, 1, 0, 3, 11]).unwrap();
        s.write_all(b"example.org").unwrap();
        s.write_all(&443u16.to_be_bytes()).unwrap();
        assert_eq!(read_exact::<2>(&mut s).unwrap(), [5, 3]);

        let mut h = TcpStream::connect(("127.0.0.1", port)).unwrap();
        h.write_all(b"CONNECT example.org:443 HTTP/1.1\r\nHost: example.org:443\r\n\r\n").unwrap();
        let mut reply = String::new();
        h.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 502"), "{reply}");
        assert!(reply.contains("tunnel déconnecté"), "{reply}");

        set_directory(r#"{"sorties":[]}"#.into());
        let mut d = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(d, "GET /cryptonaute/sorties HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        let mut reply = String::new();
        d.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200") && reply.ends_with(r#"{"sorties":[]}"#), "{reply}");

        // Hôte étranger (rebinding) : refusé.
        let mut r = TcpStream::connect(("127.0.0.1", port)).unwrap();
        r.write_all(b"GET /cryptonaute/sorties HTTP/1.1\r\nHost: evil.example\r\n\r\n").unwrap();
        let mut reply = String::new();
        r.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 404"), "{reply}");
        gate.stop();
    }

    /// Bout à bout : un serveur local joint par une sortie liée au bouclage.
    /// Banc d'essai réel, lancé à la main : une sortie liée à l'interface
    /// `CRYPTONAUTE_SORTIE_INTERFACE` (DNS facultatif : `CRYPTONAUTE_SORTIE_DNS`)
    /// écoute sur `CRYPTONAUTE_SORTIE_PORT` pendant `CRYPTONAUTE_SORTIE_DUREE` secondes.
    #[test]
    #[ignore = "banc d'essai réseau réel (espaces de noms réseau)"]
    fn real_exit() {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let device = Device::find(&var("CRYPTONAUTE_SORTIE_INTERFACE")).unwrap();
        let dns = var("CRYPTONAUTE_SORTIE_DNS").split(',').filter_map(|d| d.trim().parse().ok()).collect();
        let gate = Gate::new("essai", var("CRYPTONAUTE_SORTIE_PORT").parse().unwrap());
        gate.set_binding(Ok(Binding { device, dns }));
        gate.start();
        std::thread::sleep(Duration::from_secs(var("CRYPTONAUTE_SORTIE_DUREE").parse().unwrap_or(30)));
        assert!(gate.listen_error().is_none());
        eprintln!("dernier échec : {:?}", gate.last_failure.lock().unwrap());
        gate.stop();
    }

    #[test]
    fn relays_through_bound_interface() {
        let name = if cfg!(windows) {
            "Loopback Pseudo-Interface 1"
        } else if cfg!(target_os = "macos") {
            "lo0"
        } else {
            "lo"
        };
        let Ok(device) = Device::find(name) else { return };
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = server.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = server.accept().unwrap();
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).unwrap();
            s.write_all(&buf).unwrap();
        });
        let gate = Gate::new("bouclage", 0);
        gate.set_binding(Ok(Binding { device, dns: Vec::new() }));
        // La destination locale est interdite aux clients ; on appelle le relais
        // directement pour vérifier la liaison et la copie des données.
        let remote = match gate.binding().unwrap().device.connect(target, CONNECT_TIMEOUT) {
            // Voir `net::tests::loopback_binding` (WSL en réseau « miroir »).
            Err(e) if cfg!(target_os = "linux") && e.kind() == io::ErrorKind::TimedOut => return,
            r => r.unwrap(),
        };
        let pair = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(pair.local_addr().unwrap()).unwrap();
        let (accepted, _) = pair.accept().unwrap();
        let g = Arc::clone(&gate);
        let t = std::thread::spawn(move || relay(accepted, remote, &g, b"pi"));
        client.write_all(b"ng").unwrap();
        let mut echo = [0u8; 4];
        client.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"ping");
        drop(client);
        t.join().unwrap();
        assert_eq!(gate.tx.load(Ordering::Relaxed), 4);
    }
}
