//! Connexions liées à une interface réseau précise, sans privilèges :
//! - Windows : `IP_UNICAST_IF` / `IPV6_UNICAST_IF` (index de l'interface) ;
//! - Linux : `SO_BINDTODEVICE` (autorisé sans privilège depuis Linux 5.7) ;
//! - macOS : `IP_BOUND_IF` / `IPV6_BOUND_IF`.
//!
//! Par sécurité, chaque connexion est vérifiée après coup : son adresse locale
//! doit appartenir à l'interface voulue. Sinon, elle est refusée plutôt que de
//! passer par une autre interface (aucune fuite silencieuse).

use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};

/// Interface réseau à laquelle lier les connexions d'une sortie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Nom système (alias Windows, `wlan0`, `utun4`…).
    pub name: String,
    index: u32,
    /// Adresses de l'interface, relues à chaque rafraîchissement.
    pub addrs: Vec<IpAddr>,
}

fn is_link_local(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

impl Device {
    /// Interface `name`, si elle existe, est connectée et a une adresse.
    pub fn find(name: &str) -> Result<Device, String> {
        let (index, addrs) = sys::lookup(name)?;
        let device = Device { name: name.to_string(), index, addrs };
        if !device.has_family(true) && !device.has_family(false) {
            return Err(format!("l’interface « {name} » n’a pas d’adresse IP"));
        }
        Ok(device)
    }

    /// Interface simulée (mode démo) : aucune connexion n'est jamais ouverte.
    pub fn demo(name: &str) -> Device {
        Device { name: name.to_string(), index: 0, addrs: vec![IpAddr::from([10, 0, 0, 2])] }
    }

    /// Vrai si l'interface a une adresse IPv4 (`v4`) ou IPv6 globale.
    pub fn has_family(&self, v4: bool) -> bool {
        self.addrs.iter().any(|a| a.is_ipv4() == v4 && !(a.is_ipv6() && is_link_local(a)))
    }

    fn socket(&self, addr: &SocketAddr, ty: Type, protocol: Protocol) -> io::Result<Socket> {
        let socket = Socket::new(Domain::for_address(*addr), ty, Some(protocol))?;
        sys::bind(&socket, self, addr.is_ipv4())?;
        Ok(socket)
    }

    /// Refuse un socket dont l'adresse locale n'appartient pas à l'interface.
    fn verify(&self, socket: &Socket) -> io::Result<()> {
        let local = socket.local_addr()?.as_socket().map(|a| a.ip());
        match local {
            Some(ip) if self.addrs.contains(&ip) => Ok(()),
            Some(ip) => Err(io::Error::other(format!(
                "la connexion serait partie de {ip}, hors de « {} » : refusée",
                self.name
            ))),
            None => Err(io::Error::other("adresse locale inconnue")),
        }
    }

    /// Connexion TCP vers `addr` par cette interface uniquement.
    pub fn connect(&self, addr: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
        let socket = self.socket(&addr, Type::STREAM, Protocol::TCP)?;
        socket.connect_timeout(&addr.into(), timeout)?;
        self.verify(&socket)?;
        socket.set_tcp_nodelay(true)?;
        Ok(socket.into())
    }

    /// Socket UDP connecté à `addr` par cette interface uniquement (DNS).
    pub fn udp(&self, addr: SocketAddr) -> io::Result<UdpSocket> {
        let socket = self.socket(&addr, Type::DGRAM, Protocol::UDP)?;
        socket.connect(&addr.into())?;
        self.verify(&socket)?;
        Ok(socket.into())
    }
}

#[cfg(windows)]
mod sys {
    use std::io;
    use std::net::IpAddr;
    use std::os::windows::io::AsRawSocket;

    use socket2::Socket;
    use windows_sys::Win32::Foundation::NO_ERROR;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex, FreeMibTable, GetIfEntry2,
        GetUnicastIpAddressTable, MIB_IF_ROW2, MIB_UNICASTIPADDRESS_TABLE,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, AF_INET, AF_INET6, AF_UNSPEC, IPPROTO_IP, IPPROTO_IPV6, IPV6_UNICAST_IF, IP_UNICAST_IF, SOCKET,
    };

    use super::Device;

    /// Index et adresses de l'interface dont l'alias est `alias`.
    pub fn lookup(alias: &str) -> Result<(u32, Vec<IpAddr>), String> {
        let wide: Vec<u16> = alias.encode_utf16().chain(std::iter::once(0)).collect();
        let mut luid = NET_LUID_LH { Value: 0 };
        // SAFETY: chaîne UTF-16 terminée par un zéro, sortie vers une variable locale.
        if unsafe { ConvertInterfaceAliasToLuid(wide.as_ptr(), &mut luid) } != NO_ERROR {
            return Err(format!("interface « {alias} » introuvable"));
        }
        let mut index = 0u32;
        // SAFETY: LUID renseigné par l'API, sortie vers une variable locale.
        if unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) } != NO_ERROR {
            return Err(format!("interface « {alias} » introuvable"));
        }
        // SAFETY: ligne initialisée à zéro, LUID renseigné, puis complétée par l'API.
        let up = unsafe {
            let mut row: MIB_IF_ROW2 = std::mem::zeroed();
            row.InterfaceLuid = luid;
            GetIfEntry2(&mut row) == NO_ERROR && row.OperStatus == IfOperStatusUp
        };
        if !up {
            return Err(format!("l’interface « {alias} » n’est pas connectée"));
        }
        let mut addrs = Vec::new();
        let mut table: *mut MIB_UNICASTIPADDRESS_TABLE = std::ptr::null_mut();
        // SAFETY: table allouée par l'API, parcourue dans ses bornes puis libérée ;
        // la famille indique la variante valide de l'union d'adresse.
        unsafe {
            if GetUnicastIpAddressTable(AF_UNSPEC, &mut table) == NO_ERROR {
                let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
                for r in rows.iter().filter(|r| r.InterfaceIndex == index) {
                    match r.Address.si_family {
                        AF_INET => addrs.push(IpAddr::from(r.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes())),
                        AF_INET6 => addrs.push(IpAddr::from(r.Address.Ipv6.sin6_addr.u.Byte)),
                        _ => {}
                    }
                }
                FreeMibTable(table as *const _);
            }
        }
        Ok((index, addrs))
    }

    pub fn bind(socket: &Socket, device: &Device, v4: bool) -> io::Result<()> {
        // IPv4 : index en ordre réseau ; IPv6 : en ordre de l'hôte (documentation Winsock).
        let (level, name, value) = if v4 {
            (IPPROTO_IP, IP_UNICAST_IF, device.index.to_be())
        } else {
            (IPPROTO_IPV6, IPV6_UNICAST_IF, device.index)
        };
        // SAFETY: socket valide ; la valeur est un DWORD de la taille annoncée.
        let rc = unsafe {
            setsockopt(
                socket.as_raw_socket() as SOCKET,
                level,
                name,
                &value as *const u32 as *const u8,
                std::mem::size_of::<u32>() as i32,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::{CStr, CString};
    use std::io;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use socket2::Socket;

    use super::Device;

    /// Index et adresses de l'interface `name`.
    pub fn lookup(name: &str) -> Result<(u32, Vec<IpAddr>), String> {
        let c = CString::new(name).map_err(|_| format!("interface « {name} » introuvable"))?;
        // SAFETY: chaîne C valide ; renvoie 0 si l'interface n'existe pas.
        let index = unsafe { libc::if_nametoindex(c.as_ptr()) };
        if index == 0 {
            return Err(format!("interface « {name} » introuvable"));
        }
        let mut addrs = Vec::new();
        let mut up = false;
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: liste allouée par `getifaddrs`, parcourue puis libérée ; chaque
        // adresse est lue selon sa famille.
        unsafe {
            if libc::getifaddrs(&mut list) != 0 {
                return Err(format!("adresses de « {name} » illisibles"));
            }
            let mut p = list;
            while !p.is_null() {
                let ifa = &*p;
                p = ifa.ifa_next;
                if ifa.ifa_name.is_null() || CStr::from_ptr(ifa.ifa_name) != c.as_c_str() {
                    continue;
                }
                up |= ifa.ifa_flags & (libc::IFF_UP as libc::c_uint) != 0;
                if ifa.ifa_addr.is_null() {
                    continue;
                }
                match i32::from((*ifa.ifa_addr).sa_family) {
                    libc::AF_INET => {
                        let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                        addrs.push(IpAddr::V4(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr))));
                    }
                    libc::AF_INET6 => {
                        let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                        addrs.push(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr)));
                    }
                    _ => {}
                }
            }
            libc::freeifaddrs(list);
        }
        if !up {
            return Err(format!("l’interface « {name} » n’est pas connectée"));
        }
        Ok((index, addrs))
    }

    #[cfg(target_os = "linux")]
    pub fn bind(socket: &Socket, device: &Device, _v4: bool) -> io::Result<()> {
        socket.bind_device(Some(device.name.as_bytes())).map_err(|e| {
            if e.raw_os_error() == Some(libc::EPERM) {
                io::Error::other("liaison à l’interface refusée (Linux 5.7 ou ultérieur requis)")
            } else {
                e
            }
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn bind(socket: &Socket, device: &Device, v4: bool) -> io::Result<()> {
        let index = std::num::NonZeroU32::new(device.index).ok_or_else(|| io::Error::other("interface inconnue"))?;
        if v4 {
            socket.bind_device_by_index_v4(Some(index))
        } else {
            socket.bind_device_by_index_v6(Some(index))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_ignore_link_local_ipv6() {
        let mut d = Device::demo("x");
        d.addrs = vec!["fe80::1".parse().unwrap()];
        assert!(!d.has_family(false) && !d.has_family(true));
        d.addrs.push("2001:db8::2".parse().unwrap());
        assert!(d.has_family(false));
    }

    #[test]
    fn unknown_interface_is_reported() {
        let err = Device::find("cryptonaute-interface-absente").unwrap_err();
        assert!(err.contains("introuvable"), "{err}");
    }

    /// Une connexion liée à l'interface de bouclage reste sur elle.
    #[test]
    fn loopback_binding() {
        let name = if cfg!(windows) {
            "Loopback Pseudo-Interface 1"
        } else if cfg!(target_os = "macos") {
            "lo0"
        } else {
            "lo"
        };
        let Ok(device) = Device::find(name) else { return };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stream = match device.connect(addr, Duration::from_secs(2)) {
            // WSL en réseau « miroir » renvoie le bouclage vers Windows : la liaison à
            // `lo` n'y aboutit pas. Le test complet passe dans un espace de noms réseau.
            Err(e) if cfg!(target_os = "linux") && e.kind() == std::io::ErrorKind::TimedOut => {
                eprintln!("bouclage détourné par le système : test ignoré");
                return;
            }
            r => r.unwrap(),
        };
        assert_eq!(stream.local_addr().unwrap().ip(), IpAddr::from([127, 0, 0, 1]));
    }
}
