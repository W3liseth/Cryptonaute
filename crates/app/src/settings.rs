//! Préférences de l'utilisateur, stockées dans `settings.json` du dossier de
//! données (voir `paths`).
//! (Le lancement au démarrage est géré par le système : voir `autostart`.)

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Afficher l'icône dans la zone de notification. Si elle est masquée,
    /// fermer la fenêtre quitte l'application.
    pub show_tray: bool,
    /// Rechercher automatiquement les mises à jour (au démarrage puis toutes les 6 h)
    /// et proposer de les installer.
    pub auto_update: bool,
    /// Interface réseau imposée à chaque tunnel (nom du tunnel → nom de
    /// l'interface). Un tunnel absent utilise toutes les interfaces.
    pub tunnel_interfaces: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            show_tray: true,
            auto_update: true,
            tunnel_interfaces: BTreeMap::new(),
        }
    }
}

fn path() -> Option<PathBuf> {
    crate::paths::data_dir().ok().map(|d| d.join("settings.json"))
}

pub fn load() -> Settings {
    path()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let path = path().ok_or("dossier de données introuvable")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| format!("enregistrement des options : {e}"))
}

/// Interface réseau imposée au tunnel `name`, s'il y en a une.
pub fn tunnel_interface(name: &str) -> Option<String> {
    load().tunnel_interfaces.get(name).cloned()
}

/// Impose (ou non) une interface au tunnel `name`, renommé depuis `previous` le cas
/// échéant. Ne fait rien si rien ne change.
pub fn set_tunnel_interface(name: &str, previous: Option<&str>, interface: Option<String>) -> Result<(), String> {
    let mut settings = load();
    let map = &mut settings.tunnel_interfaces;
    let before = map.clone();
    if let Some(prev) = previous {
        map.remove(prev);
    }
    match interface {
        Some(i) => map.insert(name.to_string(), i),
        None => map.remove(name),
    };
    if *map == before {
        return Ok(());
    }
    save(&settings)
}
