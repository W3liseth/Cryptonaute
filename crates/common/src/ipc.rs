//! Protocole entre l'interface (non privilégiée) et le service privilégié.
//!
//! Transport local, une requête JSON par ligne et une réponse JSON par ligne :
//! - Windows : named pipe créé par le service avec SYSTEM comme propriétaire ;
//! - Linux / macOS : socket Unix dans un dossier appartenant à root.
//!
//! Dans les deux cas, le client vérifie l'identité du serveur (SYSTEM ou root)
//! avant d'envoyer la moindre clé privée (protection contre l'usurpation).

use serde::{Deserialize, Serialize};

/// Named pipe du service (Windows).
pub const PIPE_NAME: &str = r"\\.\pipe\Cryptonaute\service";
/// Socket Unix du démon (Linux et macOS). Son dossier appartient à root.
pub const SOCKET_PATH: &str = "/var/run/cryptonaute/cryptonaute.sock";
/// Version 2 : plusieurs tunnels peuvent être actifs simultanément.
/// Version 3 : sessions d'application (`Attach` / `Detach`).
/// Version 4 : choix de l'interface réseau d'un tunnel (`Connect::interface`, `Interfaces`).
/// Version 5 : tunnels réservés aux applications (`Connect::apps_only`) et interface
/// système de chaque tunnel actif (`TunnelStatus::device`).
pub const PROTOCOL_VERSION: u32 = 5;
/// Première version du protocole qui comprend `Connect::interface`.
pub const INTERFACE_PROTOCOL: u32 = 4;
/// Première version du protocole qui comprend `Connect::apps_only` et `TunnelStatus::device`.
pub const APPS_ONLY_PROTOCOL: u32 = 5;
/// Taille maximale d'un message (une ligne JSON).
pub const MAX_MESSAGE_LEN: usize = 64 * 1024;
/// Nombre maximal de tunnels actifs en même temps.
pub const MAX_ACTIVE_TUNNELS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Hello,
    Status,
    /// Active le tunnel `name` avec la configuration `config` (format wg-quick),
    /// à côté des tunnels déjà actifs. Un tunnel du même nom est d'abord arrêté,
    /// de même que l'éventuel autre tunnel complet (un seul à la fois).
    ///
    /// `interface` : interface réseau par laquelle joindre les serveurs du tunnel
    /// (nom donné par `Interfaces`) ; absente, le système choisit (toutes les interfaces).
    ///
    /// `apps_only` : le tunnel ne reçoit que le trafic des applications qui lui sont
    /// explicitement liées (routage par application) : aucune route système ni DNS.
    Connect {
        name: String,
        config: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interface: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        apps_only: bool,
    },
    /// Arrête le tunnel `name`, ou tous les tunnels si `name` est absent.
    Disconnect {
        #[serde(default)]
        name: Option<String>,
    },
    /// Ouvre une session : l'application garde cette connexion ouverte tant
    /// qu'elle tourne (en envoyant `Hello` de temps en temps). Quand la dernière
    /// session se termine, le service déconnecte tous les tunnels : aussitôt après
    /// un `Detach`, après un court délai si la connexion est simplement perdue
    /// (plantage, fin de session), pour laisser à l'application le temps de revenir.
    Attach,
    /// Ferme la session : l'application est quittée.
    Detach,
    /// Liste les interfaces réseau utilisables pour joindre les serveurs.
    Interfaces,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Hello { protocol: u32, version: String },
    Status(ServiceStatus),
    /// Session ouverte (réponse à `Attach`) ou fermée (réponse à `Detach`).
    Session,
    Interfaces { interfaces: Vec<NetInterface> },
    Error { message: String },
}

/// Interface réseau physique (ou d'un autre VPN) qui peut porter un tunnel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetInterface {
    /// Nom système, qui identifie l'interface (« Wi-Fi », `wlan0`, `en0`…).
    pub name: String,
    /// Description lisible (modèle de la carte, « Wi-Fi »…), éventuellement vide.
    #[serde(default)]
    pub description: String,
}

/// État de l'ensemble des tunnels gérés par le service.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    /// Tunnels actifs, dans l'ordre de leur activation.
    pub tunnels: Vec<TunnelStatus>,
    /// Dernière erreur rencontrée par le service (échec de connexion, etc.).
    pub last_error: Option<String>,
}

impl ServiceStatus {
    pub fn tunnel(&self, name: &str) -> Option<&TunnelStatus> {
        self.tunnels.iter().find(|t| t.name == name)
    }

    pub fn is_active(&self, name: &str) -> bool {
        self.tunnel(name).is_some()
    }
}

/// État d'un tunnel actif.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStatus {
    pub name: String,
    /// Vrai si le tunnel route tout le trafic (les autres tunnels actifs restent
    /// prioritaires pour leurs propres réseaux).
    pub full_tunnel: bool,
    /// Horodatage Unix (secondes) de l'activation du tunnel.
    pub connected_since: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    /// Horodatage Unix (secondes) de la dernière poignée de main réussie.
    pub last_handshake: Option<u64>,
    /// Endpoint résolu du premier pair.
    pub endpoint: Option<String>,
    /// Interface réseau imposée pour joindre les serveurs (absente : automatique).
    #[serde(default)]
    pub interface: Option<String>,
    /// Tunnel réservé aux applications liées (aucune route système).
    #[serde(default)]
    pub apps_only: bool,
    /// Interface système du tunnel (alias Windows, `cryptonaute0`, `utun4`…), à
    /// laquelle les applications routées lient leurs connexions.
    #[serde(default)]
    pub device: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Sérialise un message en une ligne JSON terminée par `\n`.
pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    let mut v = serde_json::to_vec(msg).expect("sérialisation JSON infaillible");
    v.push(b'\n');
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnect_name_is_optional() {
        let all: Request = serde_json::from_str(r#"{"cmd":"disconnect"}"#).unwrap();
        assert!(matches!(all, Request::Disconnect { name: None }));
        let one: Request = serde_json::from_str(r#"{"cmd":"disconnect","name":"usa"}"#).unwrap();
        assert!(matches!(one, Request::Disconnect { name: Some(n) } if n == "usa"));
    }

    #[test]
    fn connect_interface_is_optional() {
        let auto: Request = serde_json::from_str(r#"{"cmd":"connect","name":"a","config":"x"}"#).unwrap();
        assert!(matches!(auto, Request::Connect { interface: None, .. }));
        // Sans interface, la requête reste lisible par un service de version 3.
        let json = String::from_utf8(encode(&auto)).unwrap();
        assert!(!json.contains("interface"), "{json}");
        let wifi: Request =
            serde_json::from_str(r#"{"cmd":"connect","name":"a","config":"x","interface":"Wi-Fi"}"#).unwrap();
        assert!(matches!(wifi, Request::Connect { interface: Some(i), .. } if i == "Wi-Fi"));
    }

    #[test]
    fn apps_only_is_optional() {
        let normal: Request = serde_json::from_str(r#"{"cmd":"connect","name":"a","config":"x"}"#).unwrap();
        assert!(matches!(normal, Request::Connect { apps_only: false, .. }));
        // Sans `apps_only`, la requête reste lisible par un service de version 4.
        let json = String::from_utf8(encode(&normal)).unwrap();
        assert!(!json.contains("apps_only"), "{json}");
        let apps: Request = serde_json::from_str(r#"{"cmd":"connect","name":"a","config":"x","apps_only":true}"#).unwrap();
        assert!(matches!(apps, Request::Connect { apps_only: true, .. }));
        // Statut d'un ancien service : champs absents.
        let st: TunnelStatus = serde_json::from_str(
            r#"{"name":"a","fullTunnel":true,"connectedSince":1,"rxBytes":0,"txBytes":0,"lastHandshake":null,"endpoint":null}"#,
        )
        .unwrap();
        assert!(!st.apps_only && st.device.is_none());
    }
}
