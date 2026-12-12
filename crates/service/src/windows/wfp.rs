//! Pare-feu (Windows Filtering Platform) d'un tunnel lié à une interface réseau :
//! ses serveurs ne sont joignables que par cette interface. Si elle tombe (Wi-Fi
//! perdu, câble débranché), le trafic vers eux est bloqué au lieu de basculer sur
//! une autre interface, jusqu'à ce qu'elle revienne.
//!
//! Les filtres appartiennent à une session dynamique : Windows les retire à sa
//! fermeture, y compris si le service s'arrête brutalement.

use std::collections::BTreeSet;
use std::net::IpAddr;

use anyhow::anyhow;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FWPM_CONDITION_IP_LOCAL_INTERFACE,
    FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_FILTER0, FWPM_FILTER_CONDITION0, FWPM_LAYER_OUTBOUND_IPPACKET_V4,
    FWPM_LAYER_OUTBOUND_IPPACKET_V6, FWPM_SESSION0, FWPM_SESSION_FLAG_DYNAMIC, FWP_ACTION_BLOCK,
    FWP_BYTE_ARRAY16, FWP_BYTE_ARRAY16_TYPE, FWP_CONDITION_VALUE0, FWP_CONDITION_VALUE0_0, FWP_MATCH_EQUAL,
    FWP_MATCH_NOT_EQUAL, FWP_UINT32, FWP_UINT64,
};
use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_WINNT;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wfp_err(context: &str, code: u32) -> anyhow::Error {
    anyhow!("{context} : {}", std::io::Error::from_raw_os_error(code as i32))
}

/// Filtres qui réservent les serveurs d'un tunnel à une interface ; retirés
/// quand la valeur est libérée.
pub struct InterfaceLock {
    engine: HANDLE,
}

// SAFETY: handle de session WFP, utilisable depuis n'importe quel thread.
unsafe impl Send for InterfaceLock {}

impl InterfaceLock {
    /// Bloque tout paquet vers `endpoints` qui ne sortirait pas par l'interface
    /// `via` (LUID).
    pub fn new(endpoints: &[IpAddr], via: u64, alias: &str) -> anyhow::Result<Self> {
        let name = wide("Cryptonaute");
        let mut engine: HANDLE = std::ptr::null_mut();
        // SAFETY: session initialisée à zéro puis complétée ; `name` vit jusqu'à
        // la fin de l'appel ; handle écrit dans une variable locale.
        let err = unsafe {
            let mut session: FWPM_SESSION0 = std::mem::zeroed();
            session.flags = FWPM_SESSION_FLAG_DYNAMIC;
            session.displayData.name = name.as_ptr().cast_mut();
            FwpmEngineOpen0(std::ptr::null(), RPC_C_AUTHN_WINNT, std::ptr::null(), &session, &mut engine)
        };
        if err != 0 {
            return Err(wfp_err("ouverture du pare-feu Windows (WFP) impossible", err));
        }
        let lock = InterfaceLock { engine };
        for &ip in endpoints.iter().collect::<BTreeSet<_>>() {
            lock.block(ip, via)
                .map_err(|e| e.context(format!("blocage de {ip} hors de « {alias} »")))?;
        }
        Ok(lock)
    }

    fn block(&self, ip: IpAddr, via: u64) -> anyhow::Result<()> {
        let name = wide("Cryptonaute : serveur réservé à une interface");
        let mut luid = via;
        let mut v6 = FWP_BYTE_ARRAY16 { byteArray16: [0; 16] };
        let (layer, remote) = match ip {
            IpAddr::V4(a) => (
                FWPM_LAYER_OUTBOUND_IPPACKET_V4,
                // Adresse IPv4 en ordre d'octets de l'hôte, comme l'attend WFP.
                FWP_CONDITION_VALUE0 { r#type: FWP_UINT32, Anonymous: FWP_CONDITION_VALUE0_0 { uint32: u32::from(a) } },
            ),
            IpAddr::V6(a) => {
                v6.byteArray16 = a.octets();
                (
                    FWPM_LAYER_OUTBOUND_IPPACKET_V6,
                    FWP_CONDITION_VALUE0 {
                        r#type: FWP_BYTE_ARRAY16_TYPE,
                        Anonymous: FWP_CONDITION_VALUE0_0 { byteArray16: &mut v6 },
                    },
                )
            }
        };
        let mut conditions = [
            FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
                matchType: FWP_MATCH_EQUAL,
                conditionValue: remote,
            },
            FWPM_FILTER_CONDITION0 {
                fieldKey: FWPM_CONDITION_IP_LOCAL_INTERFACE,
                matchType: FWP_MATCH_NOT_EQUAL,
                conditionValue: FWP_CONDITION_VALUE0 {
                    r#type: FWP_UINT64,
                    Anonymous: FWP_CONDITION_VALUE0_0 { uint64: &mut luid },
                },
            },
        ];
        // SAFETY: filtre initialisé à zéro (poids automatique, sous-couche par
        // défaut) puis complété ; les conditions, `luid`, `v6` et `name` vivent
        // jusqu'à la fin de l'appel, qui les copie.
        let err = unsafe {
            let mut filter: FWPM_FILTER0 = std::mem::zeroed();
            filter.displayData.name = name.as_ptr().cast_mut();
            filter.layerKey = layer;
            filter.numFilterConditions = conditions.len() as u32;
            filter.filterCondition = conditions.as_mut_ptr();
            filter.action.r#type = FWP_ACTION_BLOCK;
            FwpmFilterAdd0(self.engine, &filter, std::ptr::null_mut(), std::ptr::null_mut())
        };
        if err != 0 {
            return Err(wfp_err("filtre refusé", err));
        }
        Ok(())
    }
}

impl Drop for InterfaceLock {
    fn drop(&mut self) {
        // SAFETY: handle ouvert par `FwpmEngineOpen0`, fermé une seule fois ; la
        // session étant dynamique, ses filtres disparaissent avec elle.
        unsafe {
            FwpmEngineClose0(self.engine);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    fn reachable(addr: SocketAddr) -> bool {
        TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok()
    }

    /// À lancer dans un terminal administrateur :
    /// `cargo test -p cryptonaute-service -- --ignored interface_lock`.
    #[test]
    #[ignore]
    fn interface_lock_blocks_other_interfaces() {
        let server: SocketAddr = "1.1.1.1:443".parse().unwrap();
        assert!(reachable(server), "1.1.1.1:443 doit être joignable sans filtre");

        // Interface inexistante (LUID nul) : toute sortie vers le serveur est bloquée.
        let lock = InterfaceLock::new(&[server.ip()], 0, "aucune").expect("droits administrateur requis");
        assert!(!reachable(server), "le serveur reste joignable malgré le filtre");
        drop(lock);
        assert!(reachable(server), "le filtre doit disparaître avec la session");

        // Interface réellement empruntée : rien n'est bloqué.
        let via = crate::platform::net::default_interface().expect("route par défaut");
        let _lock = InterfaceLock::new(&[server.ip()], via, "par défaut").unwrap();
        assert!(reachable(server), "l'interface choisie doit rester autorisée");
    }
}
