//! Extension de navigateur (Chromium : Brave, Chrome, Edge, Vivaldi…) qui fait
//! passer un profil, et séparément sa navigation privée, par une sortie : tous les
//! profils d'un navigateur partagent un même processus réseau, seul le navigateur
//! peut donc distinguer leurs connexions.
//!
//! Les fichiers sont intégrés à l'application et copiés dans le dossier de données,
//! d'où l'utilisateur charge l'extension (mode développeur du navigateur).

use std::path::PathBuf;

const FILES: &[(&str, &[u8])] = &[
    ("manifest.json", include_bytes!("../../browser-extension/manifest.json")),
    ("background.js", include_bytes!("../../browser-extension/background.js")),
    ("popup.html", include_bytes!("../../browser-extension/popup.html")),
    ("popup.js", include_bytes!("../../browser-extension/popup.js")),
    // Icônes de Cryptonaute (générées par scripts/gen-icons.ps1).
    ("icons/icon-16.png", include_bytes!("../../browser-extension/icons/icon-16.png")),
    ("icons/icon-32.png", include_bytes!("../../browser-extension/icons/icon-32.png")),
    ("icons/icon-48.png", include_bytes!("../../browser-extension/icons/icon-48.png")),
    ("icons/icon-128.png", include_bytes!("../../browser-extension/icons/icon-128.png")),
];

/// Dossier de l'extension.
pub fn dir() -> Result<PathBuf, String> {
    Ok(crate::paths::data_dir()?.join("extension-navigateur"))
}

/// Copie (ou met à jour) l'extension dans le dossier de données ; renvoie son dossier.
pub fn install() -> Result<PathBuf, String> {
    let dir = dir()?;
    std::fs::create_dir_all(dir.join("icons")).map_err(|e| format!("création de {} impossible : {e}", dir.display()))?;
    for (name, content) in FILES {
        std::fs::write(dir.join(name), content).map_err(|e| format!("écriture de l’extension impossible : {e}"))?;
    }
    Ok(dir)
}

/// Met à jour l'extension si elle a déjà été installée et que ses fichiers diffèrent.
pub fn refresh() {
    let Ok(dir) = dir() else { return };
    if !dir.join("manifest.json").is_file() {
        return;
    }
    let stale = FILES.iter().any(|(name, content)| std::fs::read(dir.join(name)).ok().as_deref() != Some(*content));
    if stale {
        let _ = install();
    }
}

/// Ouvre un dossier dans le gestionnaire de fichiers.
pub fn reveal(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(drop)
        .map_err(|e| format!("ouverture du dossier impossible : {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn manifest_is_valid_json() {
        let manifest: serde_json::Value = serde_json::from_slice(super::FILES[0].1).unwrap();
        assert_eq!(manifest["manifest_version"], 3);
        // Chaque icône déclarée est fournie, et c'est bien une image PNG.
        let icons = manifest["icons"].as_object().unwrap().values().chain(manifest["action"]["default_icon"].as_object().unwrap().values());
        for icon in icons {
            let path = icon.as_str().unwrap();
            let (_, bytes) = super::FILES.iter().find(|(name, _)| *name == path).unwrap_or_else(|| panic!("{path} absent"));
            assert!(bytes.starts_with(b"\x89PNG"), "{path}");
        }
        assert_eq!(manifest["incognito"], "spanning");
        let permissions = manifest["permissions"].as_array().unwrap();
        assert!(permissions.iter().any(|p| p == "proxy"));
    }
}
