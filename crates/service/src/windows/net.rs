//! Configuration IP de l'interface WireGuard via l'API IP Helper :
//! adresses, routes vers les `AllowedIPs`, MTU, métrique et DNS, ainsi que les
//! routes qui épinglent les endpoints d'un tunnel partiel sur la passerelle physique
//! (ou, pour tout tunnel, sur l'interface réseau choisie par l'utilisateur).

use std::collections::BTreeSet;
use std::net::IpAddr;

use anyhow::{anyhow, bail};
use ipnet::IpNet;
use cryptonaute_common::config::WgConfig;
use cryptonaute_common::ipc::NetInterface;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_OBJECT_ALREADY_EXISTS, NO_ERROR, WIN32_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToAlias, ConvertInterfaceLuidToGuid, CreateIpForwardEntry2, GetIfEntry2,
    IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_ROW2, CreateUnicastIpAddressEntry,
    DeleteIpForwardEntry2, FreeMibTable, GetIpForwardTable2, GetIpInterfaceEntry,
    InitializeIpForwardEntry, InitializeIpInterfaceEntry, InitializeUnicastIpAddressEntry,
    SetInterfaceDnsSettings, SetIpInterfaceEntry, DNS_INTERFACE_SETTINGS,
    DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_IPV6, DNS_SETTING_NAMESERVER,
    DNS_SETTING_SEARCHLIST, MIB_IPFORWARD_ROW2, MIB_IPFORWARD_TABLE2, MIB_IPINTERFACE_ROW,
    MIB_UNICASTIPADDRESS_ROW,
};
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows_sys::Win32::Networking::WinSock::{
    IpDadStatePreferred, RouterDiscoveryDisabled, ADDRESS_FAMILY, AF_INET, AF_INET6, IN6_ADDR,
    IN6_ADDR_0, IN_ADDR, IN_ADDR_0, SOCKADDR_INET,
};

const DEFAULT_MTU: u32 = 1420;
/// Métrique d'interface d'un tunnel complet : priorité maximale, y compris pour le DNS.
const FULL_TUNNEL_METRIC: u32 = 0;
/// Métrique d'un tunnel partiel : ses réseaux restent prioritaires (préfixe plus
/// long), mais le DNS d'un tunnel complet actif passe avant le sien.
const SPLIT_TUNNEL_METRIC: u32 = 5;
/// Métrique d'un tunnel réservé aux applications, et de sa route par défaut : elle
/// n'est jamais préférée par le système tant qu'une autre route par défaut existe,
/// mais sert aux connexions liées à son interface (`IP_UNICAST_IF`).
const APPS_ONLY_METRIC: u32 = 9000;

/// Routage d'un tunnel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Routing {
    /// Tout le trafic (route par défaut prioritaire).
    Full,
    /// Les réseaux de ses `AllowedIPs`.
    Split,
    /// Seulement les connexions liées à son interface : route par défaut de
    /// métrique maximale, ni `AllowedIPs` routées, ni DNS.
    AppsOnly,
}

fn os_err(context: &str, code: WIN32_ERROR) -> anyhow::Error {
    anyhow::anyhow!(
        "{context} : {}",
        std::io::Error::from_raw_os_error(code as i32)
    )
}

fn luid(value: u64) -> NET_LUID_LH {
    NET_LUID_LH { Value: value }
}

fn family_of(ip: &IpAddr) -> ADDRESS_FAMILY {
    if ip.is_ipv4() {
        AF_INET
    } else {
        AF_INET6
    }
}

fn write_sockaddr(dst: &mut SOCKADDR_INET, ip: IpAddr) {
    match ip {
        IpAddr::V4(v4) => {
            dst.si_family = AF_INET;
            dst.Ipv4.sin_addr = IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(v4.octets()),
                },
            };
        }
        IpAddr::V6(v6) => {
            dst.si_family = AF_INET6;
            dst.Ipv6.sin6_addr = IN6_ADDR {
                u: IN6_ADDR_0 { Byte: v6.octets() },
            };
        }
    }
}

fn add_address(luid_val: u64, net: &IpNet) -> anyhow::Result<()> {
    // SAFETY: structure initialisée par l'API puis complétée champ par champ.
    unsafe {
        let mut row: MIB_UNICASTIPADDRESS_ROW = std::mem::zeroed();
        InitializeUnicastIpAddressEntry(&mut row);
        row.InterfaceLuid = luid(luid_val);
        row.OnLinkPrefixLength = net.prefix_len();
        row.DadState = IpDadStatePreferred;
        write_sockaddr(&mut row.Address, net.addr());
        let err = CreateUnicastIpAddressEntry(&row);
        if err != NO_ERROR && err != ERROR_OBJECT_ALREADY_EXISTS {
            return Err(os_err(&format!("ajout de l'adresse {net}"), err));
        }
    }
    Ok(())
}

fn add_route(luid_val: u64, net: &IpNet, metric: u32) -> Result<(), WIN32_ERROR> {
    // SAFETY: structure initialisée par l'API ; passerelle nulle = route « on-link ».
    unsafe {
        let mut row: MIB_IPFORWARD_ROW2 = std::mem::zeroed();
        InitializeIpForwardEntry(&mut row);
        row.InterfaceLuid = luid(luid_val);
        row.Metric = metric;
        write_sockaddr(&mut row.DestinationPrefix.Prefix, net.network());
        row.DestinationPrefix.PrefixLength = net.prefix_len();
        row.NextHop.si_family = family_of(&net.addr());
        let err = CreateIpForwardEntry2(&row);
        if err != NO_ERROR && err != ERROR_OBJECT_ALREADY_EXISTS {
            return Err(err);
        }
    }
    Ok(())
}

/// Fixe MTU et métrique d'interface pour une famille d'adresses.
fn set_interface_params(luid_val: u64, family: ADDRESS_FAMILY, mtu: u32, metric: u32) -> Result<(), WIN32_ERROR> {
    // SAFETY: lecture-modification-écriture de la ligne d'interface fournie par l'API.
    unsafe {
        let mut row: MIB_IPINTERFACE_ROW = std::mem::zeroed();
        InitializeIpInterfaceEntry(&mut row);
        row.InterfaceLuid = luid(luid_val);
        row.Family = family;
        let err = GetIpInterfaceEntry(&mut row);
        if err != NO_ERROR {
            return Err(err);
        }
        row.UseAutomaticMetric = 0;
        row.Metric = metric;
        row.NlMtu = mtu;
        row.SitePrefixLength = 0;
        if family == AF_INET6 {
            row.RouterDiscoveryBehavior = RouterDiscoveryDisabled;
            row.DadTransmits = 0;
            row.ManagedAddressConfigurationSupported = 0;
            row.OtherStatefulConfigurationSupported = 0;
        }
        let err = SetIpInterfaceEntry(&mut row);
        if err != NO_ERROR {
            return Err(err);
        }
    }
    Ok(())
}

fn interface_guid(luid_val: u64) -> anyhow::Result<GUID> {
    let mut guid: GUID = unsafe { std::mem::zeroed() };
    let err = unsafe { ConvertInterfaceLuidToGuid(&luid(luid_val), &mut guid) };
    if err != NO_ERROR {
        return Err(os_err("ConvertInterfaceLuidToGuid", err));
    }
    Ok(guid)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Applique serveurs DNS et domaines de recherche (Windows 10 2004 et ultérieur).
fn set_dns(guid: GUID, ipv6: bool, servers: &[IpAddr], search: Option<&[String]>) -> Result<(), WIN32_ERROR> {
    let mut name_server = wide(
        &servers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(","),
    );
    let mut search_list = wide(&search.unwrap_or_default().join(","));
    let mut flags = DNS_SETTING_NAMESERVER as u64;
    if ipv6 {
        flags |= DNS_SETTING_IPV6 as u64;
    }
    if search.is_some() {
        flags |= DNS_SETTING_SEARCHLIST as u64;
    }
    // SAFETY: les tampons UTF-16 restent vivants pendant l'appel.
    unsafe {
        let mut settings: DNS_INTERFACE_SETTINGS = std::mem::zeroed();
        settings.Version = DNS_INTERFACE_SETTINGS_VERSION1;
        settings.Flags = flags;
        settings.NameServer = name_server.as_mut_ptr();
        settings.SearchList = search_list.as_mut_ptr();
        let err = SetInterfaceDnsSettings(guid, &settings);
        if err != NO_ERROR {
            return Err(err);
        }
    }
    Ok(())
}

pub fn configure(luid_val: u64, cfg: &WgConfig, routing: Routing) -> anyhow::Result<()> {
    let iface = &cfg.interface;
    let mtu = iface.mtu.map(u32::from).unwrap_or(DEFAULT_MTU);
    let metric = match routing {
        Routing::Full => FULL_TUNNEL_METRIC,
        Routing::Split => SPLIT_TUNNEL_METRIC,
        Routing::AppsOnly => APPS_ONLY_METRIC,
    };
    let has_v4 = iface.addresses.iter().any(|a| a.addr().is_ipv4());
    let has_v6 = iface.addresses.iter().any(|a| a.addr().is_ipv6());

    for (family, present) in [(AF_INET, has_v4), (AF_INET6, has_v6)] {
        if let Err(err) = set_interface_params(luid_val, family, mtu, metric) {
            if present {
                return Err(os_err("paramétrage de l'interface", err));
            }
            log::warn!("famille {family} non configurable : {}", std::io::Error::from_raw_os_error(err as i32));
        }
    }

    for addr in &iface.addresses {
        add_address(luid_val, addr)?;
    }

    if routing == Routing::AppsOnly {
        // Une route par défaut par famille d'adresses du tunnel : Windows ne lie une
        // connexion à une interface (`IP_UNICAST_IF`) que si celle-ci a une route
        // vers la destination. WireGuard ne laisse ensuite passer que les `AllowedIPs`.
        for (default, present) in [("0.0.0.0/0", has_v4), ("::/0", has_v6)] {
            let net: IpNet = default.parse().expect("route par défaut valide");
            if present {
                add_route(luid_val, &net, APPS_ONLY_METRIC).map_err(|e| os_err(&format!("ajout de la route {net}"), e))?;
            }
        }
        return Ok(());
    }

    let routes: BTreeSet<IpNet> = cfg
        .peers
        .iter()
        .flat_map(|p| p.allowed_ips.iter().copied())
        .collect();
    for route in &routes {
        if let Err(err) = add_route(luid_val, route, 0) {
            let family_present = if route.addr().is_ipv4() { has_v4 } else { has_v6 };
            if family_present {
                return Err(os_err(&format!("ajout de la route {route}"), err));
            }
            log::warn!("route {route} ignorée (aucune adresse de cette famille sur l'interface)");
        }
    }

    if !iface.dns_servers.is_empty() || !iface.dns_search.is_empty() {
        let guid = interface_guid(luid_val)?;
        let v4: Vec<IpAddr> = iface.dns_servers.iter().copied().filter(IpAddr::is_ipv4).collect();
        let v6: Vec<IpAddr> = iface.dns_servers.iter().copied().filter(IpAddr::is_ipv6).collect();
        set_dns(guid, false, &v4, Some(&iface.dns_search))
            .map_err(|e| os_err("configuration DNS IPv4", e))?;
        if !v6.is_empty() {
            if let Err(e) = set_dns(guid, true, &v6, None) {
                if has_v6 {
                    bail!(os_err("configuration DNS IPv6", e));
                }
                log::warn!("DNS IPv6 ignorés : {}", std::io::Error::from_raw_os_error(e as i32));
            }
        }
    }
    Ok(())
}

/// Efface les réglages DNS persistés dans le registre pour cette interface.
pub fn clear_dns(luid_val: u64) {
    if let Ok(guid) = interface_guid(luid_val) {
        let _ = set_dns(guid, false, &[], Some(&[]));
        let _ = set_dns(guid, true, &[], None);
    }
}

/// Route d'hôte vers un endpoint, créée par [`pin_endpoints`]. Elle peut être
/// partagée par plusieurs tunnels joignant le même serveur.
#[derive(Clone)]
pub struct PinnedRoute {
    pub ip: IpAddr,
    row: MIB_IPFORWARD_ROW2,
}

// SAFETY: simple copie d'une ligne de la table de routage, sans pointeur.
unsafe impl Send for PinnedRoute {}

fn interface_metric(luid_val: u64, family: ADDRESS_FAMILY) -> Option<u32> {
    // SAFETY: ligne initialisée par l'API puis lue.
    unsafe {
        let mut row: MIB_IPINTERFACE_ROW = std::mem::zeroed();
        InitializeIpInterfaceEntry(&mut row);
        row.InterfaceLuid = luid(luid_val);
        row.Family = family;
        (GetIpInterfaceEntry(&mut row) == NO_ERROR && row.Connected != 0).then_some(row.Metric)
    }
}

/// Meilleure route par défaut qui ne passe par aucun des adaptateurs `excluded`.
fn physical_default_route(family: ADDRESS_FAMILY, excluded: &[u64]) -> Option<MIB_IPFORWARD_ROW2> {
    best_default_route(family, |luid| !excluded.contains(&luid))
}

/// Meilleure route par défaut (métrique de route + d'interface) parmi les
/// interfaces connectées retenues par `keep`.
fn best_default_route(family: ADDRESS_FAMILY, keep: impl Fn(u64) -> bool) -> Option<MIB_IPFORWARD_ROW2> {
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    // SAFETY: table allouée par l'API, parcourue dans ses bornes puis libérée.
    unsafe {
        if GetIpForwardTable2(family, &mut table) != NO_ERROR {
            return None;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let best = rows
            .iter()
            .filter(|r| r.DestinationPrefix.PrefixLength == 0 && keep(r.InterfaceLuid.Value))
            .filter_map(|r| Some((r.Metric.saturating_add(interface_metric(r.InterfaceLuid.Value, family)?), *r)))
            .min_by_key(|(metric, _)| *metric)
            .map(|(_, r)| r);
        FreeMibTable(table as *const _);
        best
    }
}

/// Fait passer le trafic vers chaque endpoint par la passerelle physique, quelle
/// que soit la route par défaut des autres tunnels. Échoue sans conséquence : le
/// tunnel fonctionne alors à travers le tunnel complet.
pub fn pin_endpoints(endpoints: &[IpAddr], excluded: &[u64]) -> Vec<PinnedRoute> {
    let mut pinned = Vec::new();
    for &ip in endpoints.iter().collect::<BTreeSet<_>>() {
        let family = family_of(&ip);
        let Some(gateway) = physical_default_route(family, excluded) else {
            log::warn!("aucune passerelle physique trouvée pour joindre {ip}");
            continue;
        };
        // SAFETY: ligne initialisée par l'API puis complétée champ par champ.
        unsafe {
            let mut row: MIB_IPFORWARD_ROW2 = std::mem::zeroed();
            InitializeIpForwardEntry(&mut row);
            row.InterfaceLuid = gateway.InterfaceLuid;
            row.NextHop = gateway.NextHop;
            row.Metric = 0;
            write_sockaddr(&mut row.DestinationPrefix.Prefix, ip);
            row.DestinationPrefix.PrefixLength = if ip.is_ipv4() { 32 } else { 128 };
            match CreateIpForwardEntry2(&row) {
                NO_ERROR => pinned.push(PinnedRoute { ip, row }),
                // Déjà posée (autre tunnel vers le même serveur) : on ne la retirera pas.
                ERROR_OBJECT_ALREADY_EXISTS => {}
                err => log::warn!(
                    "route vers l'endpoint {ip} impossible : {}",
                    std::io::Error::from_raw_os_error(err as i32)
                ),
            }
        }
    }
    pinned
}

/// Fait passer le trafic vers chaque endpoint par l'interface `via` (LUID), quelle
/// que soit la route par défaut du système. Contrairement à [`pin_endpoints`],
/// l'échec est une erreur : le tunnel ne doit pas passer par une autre interface.
pub fn pin_endpoints_via(endpoints: &[IpAddr], via: u64, alias: &str) -> anyhow::Result<Vec<PinnedRoute>> {
    let mut pinned = Vec::new();
    for &ip in endpoints.iter().collect::<BTreeSet<_>>() {
        let family = family_of(&ip);
        let Some(gateway) = best_default_route(family, |l| l == via) else {
            unpin(&pinned);
            bail!(
                "l'interface « {alias} » n'est pas connectée ou n'a pas de passerelle {} pour joindre {ip}",
                if ip.is_ipv4() { "IPv4" } else { "IPv6" }
            );
        };
        // SAFETY: ligne initialisée par l'API puis complétée champ par champ.
        unsafe {
            let mut row: MIB_IPFORWARD_ROW2 = std::mem::zeroed();
            InitializeIpForwardEntry(&mut row);
            row.InterfaceLuid = gateway.InterfaceLuid;
            row.NextHop = gateway.NextHop;
            row.Metric = 0;
            write_sockaddr(&mut row.DestinationPrefix.Prefix, ip);
            row.DestinationPrefix.PrefixLength = if ip.is_ipv4() { 32 } else { 128 };
            match CreateIpForwardEntry2(&row) {
                NO_ERROR => pinned.push(PinnedRoute { ip, row }),
                // Route identique déjà présente (posée par l'administrateur) : on la garde.
                ERROR_OBJECT_ALREADY_EXISTS => {}
                err => {
                    unpin(&pinned);
                    return Err(os_err(&format!("route vers {ip} par « {alias} »"), err));
                }
            }
        }
    }
    Ok(pinned)
}

/// LUID de l'interface réseau dont l'alias (nom affiché par Windows) est `alias`.
pub fn luid_of_alias(alias: &str) -> anyhow::Result<u64> {
    let wide: Vec<u16> = alias.encode_utf16().chain(std::iter::once(0)).collect();
    let mut value = luid(0);
    // SAFETY: chaîne UTF-16 terminée par un zéro, sortie vers une variable locale.
    let err = unsafe { ConvertInterfaceAliasToLuid(wide.as_ptr(), &mut value) };
    if err != NO_ERROR {
        return Err(anyhow!("interface réseau « {alias} » introuvable"));
    }
    // SAFETY: union de 64 bits initialisée par l'API.
    Ok(unsafe { value.Value })
}

/// Alias (nom affiché par Windows) de l'interface `luid`.
pub fn alias_of(luid_val: u64) -> Option<String> {
    let mut buf = [0u16; 257];
    // SAFETY: tampon local de la taille annoncée (IF_MAX_STRING_SIZE + 1 caractères).
    let err = unsafe { ConvertInterfaceLuidToAlias(&luid(luid_val), buf.as_mut_ptr(), buf.len()) };
    (err == NO_ERROR).then(|| wide_str(&buf)).filter(|a| !a.is_empty())
}

fn wide_str(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Interfaces actives (hors bouclage et adaptateurs `excluded`) qui portent une
/// route par défaut IPv4 ou IPv6, triées par alias.
pub fn interfaces(excluded: &[u64]) -> Vec<NetInterface> {
    let mut luids = BTreeSet::new();
    for family in [AF_INET, AF_INET6] {
        let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
        // SAFETY: table allouée par l'API, parcourue dans ses bornes puis libérée.
        unsafe {
            if GetIpForwardTable2(family, &mut table) != NO_ERROR {
                continue;
            }
            let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            luids.extend(
                rows.iter()
                    .filter(|r| r.DestinationPrefix.PrefixLength == 0)
                    .map(|r| r.InterfaceLuid.Value)
                    .filter(|l| !excluded.contains(l)),
            );
            FreeMibTable(table as *const _);
        }
    }
    let mut list: Vec<NetInterface> = luids
        .into_iter()
        .filter_map(|l| {
            // SAFETY: ligne initialisée à zéro, LUID renseigné, puis complétée par l'API.
            let row = unsafe {
                let mut row: MIB_IF_ROW2 = std::mem::zeroed();
                row.InterfaceLuid = luid(l);
                (GetIfEntry2(&mut row) == NO_ERROR).then_some(row)?
            };
            (row.Type != IF_TYPE_SOFTWARE_LOOPBACK && row.OperStatus == IfOperStatusUp).then(|| NetInterface {
                name: wide_str(&row.Alias),
                description: wide_str(&row.Description),
            })
        })
        .filter(|i| !i.name.is_empty())
        .collect();
    list.sort_by_key(|i| i.name.to_lowercase());
    list.dedup_by(|a, b| a.name == b.name);
    list
}

/// Interface de la route par défaut IPv4 actuelle (tests).
#[cfg(test)]
pub fn default_interface() -> Option<u64> {
    // SAFETY: union de 64 bits renseignée par l'API.
    best_default_route(AF_INET, |_| true).map(|r| unsafe { r.InterfaceLuid.Value })
}

/// Adresse d'une passerelle (`None` : famille inconnue).
fn next_hop(addr: &SOCKADDR_INET) -> Option<IpAddr> {
    // SAFETY: la famille indique la variante valide de l'union.
    unsafe {
        match addr.si_family {
            AF_INET => Some(IpAddr::from(addr.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes())),
            AF_INET6 => Some(IpAddr::from(addr.Ipv6.sin6_addr.u.Byte)),
            _ => None,
        }
    }
}

/// Repose la route d'un endpoint lié à l'interface `via` si elle a disparu (perte
/// puis retour du Wi-Fi), ou la déplace si la passerelle de l'interface a changé
/// (autre réseau). Sans passerelle sur l'interface, rien n'est fait : le pare-feu
/// bloque alors le serveur. Vrai si la ligne de `route` a changé.
pub fn repin(route: &mut PinnedRoute, via: u64) -> bool {
    let Some(gateway) = best_default_route(family_of(&route.ip), |l| l == via) else {
        return false;
    };
    let moved = next_hop(&gateway.NextHop) != next_hop(&route.row.NextHop);
    // SAFETY: lignes de la table de routage, copiées par valeur.
    unsafe {
        if moved {
            let _ = DeleteIpForwardEntry2(&route.row);
            route.row.NextHop = gateway.NextHop;
            route.row.InterfaceLuid = gateway.InterfaceLuid;
        }
        match CreateIpForwardEntry2(&route.row) {
            NO_ERROR => log::info!(
                "route vers {} rétablie{}",
                route.ip,
                next_hop(&route.row.NextHop).map(|g| format!(" via {g}")).unwrap_or_default()
            ),
            ERROR_OBJECT_ALREADY_EXISTS => {}
            err => log::debug!("route vers {} : {}", route.ip, std::io::Error::from_raw_os_error(err as i32)),
        }
    }
    moved
}

pub fn unpin(routes: &[PinnedRoute]) {
    for route in routes {
        // SAFETY: ligne créée par `pin_endpoints`.
        let err = unsafe { DeleteIpForwardEntry2(&route.row) };
        if err != NO_ERROR {
            log::warn!("suppression d'une route d'endpoint : {}", std::io::Error::from_raw_os_error(err as i32));
        }
    }
}

#[cfg(test)]
mod tests {
    /// Affiche les interfaces de la machine (`cargo test -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn list_interfaces() {
        let list = super::interfaces(&[]);
        for i in &list {
            let luid = super::luid_of_alias(&i.name).unwrap();
            println!("{} — {} (LUID {luid:#x})", i.name, i.description);
        }
        assert!(!list.is_empty());
    }
}
