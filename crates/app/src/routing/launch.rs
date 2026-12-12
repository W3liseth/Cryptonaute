//! Lancement d'une application à travers une sortie, et détection des
//! navigateurs Chromium installés (et de leurs profils) pour les ajouter en un clic.
//!
//! L'application reçoit l'adresse du proxy de la sortie :
//! - variables `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` (outils en ligne de
//!   commande, nombreuses bibliothèques) ;
//! - pour les navigateurs Chromium et les applications Electron, l'option
//!   `--proxy-server` (SOCKS5, résolution DNS par la sortie), et la politique
//!   WebRTC qui empêche tout trafic UDP hors du proxy.
//!
//! Le programme est lancé directement (jamais à travers un shell).

use std::path::{Path, PathBuf};
use std::process::Command;

use super::AppRule;

/// Exécutables connus des navigateurs Chromium.
const CHROMIUM: &[&str] = &[
    "brave",
    "brave-browser",
    "brave browser",
    "chrome",
    "google-chrome",
    "google-chrome-stable",
    "google chrome",
    "chromium",
    "chromium-browser",
    "msedge",
    "microsoft-edge",
    "microsoft edge",
    "vivaldi",
    "opera",
    "thorium",
];

/// Nom du programme, sans dossier ni extension (séparateurs `/` et `\\` acceptés).
fn file_stem(program: &str) -> String {
    let file = program.trim().trim_matches('"').trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
    match file.rsplit_once('.') {
        Some((base, ext)) if ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("app") => base.to_string(),
        _ => file.to_string(),
    }
}

fn stem(program: &str) -> String {
    file_stem(program).to_lowercase()
}

/// Vrai pour un navigateur Chromium (l'option `--proxy-server` est alors ajoutée).
pub fn is_chromium(program: &str) -> bool {
    CHROMIUM.contains(&stem(program).as_str())
}

/// Nom lisible d'un programme (« brave.exe » → « Brave »).
pub fn display_name(program: &str) -> String {
    let s = file_stem(program);
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => "Application".into(),
    }
}

/// Découpe une ligne d'arguments : espaces comme séparateurs, guillemets doubles
/// pour les arguments qui en contiennent (`--profile-directory="Profile 1"`).
pub fn split_args(line: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return Err("guillemet non refermé dans les arguments".into());
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

/// Arguments ajoutés pour faire passer un navigateur Chromium par la sortie.
pub fn chromium_args(port: u16) -> Vec<String> {
    vec![
        format!("--proxy-server=socks5://127.0.0.1:{port}"),
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp".into(),
    ]
}

/// Variables d'environnement du proxy de la sortie.
pub fn proxy_env(port: u16) -> Vec<(String, String)> {
    let http = format!("http://127.0.0.1:{port}");
    let socks = format!("socks5h://127.0.0.1:{port}");
    let mut env = Vec::new();
    for (name, value) in [("HTTP_PROXY", &http), ("HTTPS_PROXY", &http), ("ALL_PROXY", &socks)] {
        env.push((name.to_string(), value.clone()));
        env.push((name.to_lowercase(), value.clone()));
    }
    env.push(("NO_PROXY".into(), "localhost,127.0.0.1,::1".into()));
    env.push(("no_proxy".into(), "localhost,127.0.0.1,::1".into()));
    env
}

/// Exécutable d'un paquet `.app` (macOS) : `Contents/MacOS/<nom>`.
fn executable(program: &Path) -> PathBuf {
    if program.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) {
        let dir = program.join("Contents").join("MacOS");
        let same = dir.join(program.file_stem().unwrap_or_default());
        if same.is_file() {
            return same;
        }
        if let Some(first) = std::fs::read_dir(&dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.is_file())) {
            return first;
        }
    }
    program.to_path_buf()
}

/// Ligne de commande complète d'une application lancée par la sortie `port`.
pub fn command_line(rule: &AppRule, port: u16) -> Result<(PathBuf, Vec<String>), String> {
    let program = PathBuf::from(rule.program.trim().trim_matches('"'));
    let mut args = split_args(&rule.args)?;
    if rule.proxy_flag {
        // Les options du proxy remplacent celles déjà présentes.
        args.retain(|a| !a.starts_with("--proxy-server") && !a.starts_with("--force-webrtc-ip-handling-policy"));
        args.extend(chromium_args(port));
    }
    Ok((executable(&program), args))
}

/// Lance l'application `rule` à travers la sortie `port`.
pub fn launch(rule: &AppRule, port: u16) -> Result<(), String> {
    let (program, args) = command_line(rule, port)?;
    if !program.is_file() {
        return Err(format!("programme introuvable : {}", program.display()));
    }
    let mut cmd = Command::new(&program);
    cmd.args(&args).envs(proxy_env(port));
    if let Some(dir) = program.parent() {
        cmd.current_dir(dir);
    }
    cmd.spawn().map(drop).map_err(|e| format!("lancement de {} impossible : {e}", rule.name))
}

/// Navigateur Chromium installé, avec ses profils.
#[derive(Clone, Debug)]
pub struct Browser {
    pub name: String,
    pub program: String,
    /// (dossier du profil, nom affiché).
    pub profiles: Vec<(String, String)>,
}

/// Profils d'un dossier de données Chromium (fichier `Local State`).
fn profiles(user_data: &Path) -> Vec<(String, String)> {
    let Ok(bytes) = std::fs::read(user_data.join("Local State")) else { return Vec::new() };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    let Some(cache) = json.pointer("/profile/info_cache").and_then(|c| c.as_object()) else { return Vec::new() };
    let mut list: Vec<(String, String)> = cache
        .iter()
        .map(|(dir, info)| {
            let name = info.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).unwrap_or(dir);
            (dir.clone(), name.to_string())
        })
        .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

/// (nom, exécutables possibles, dossier de données).
fn candidates() -> Vec<(&'static str, Vec<PathBuf>, Option<PathBuf>)> {
    #[cfg(windows)]
    {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let local = env("LOCALAPPDATA");
        let bases: Vec<PathBuf> = [env("PROGRAMFILES"), env("PROGRAMFILES(X86)"), local.clone()].into_iter().flatten().collect();
        let progs = |rel: &str| bases.iter().map(|b| b.join(rel)).collect::<Vec<_>>();
        let data = |rel: &str| local.as_ref().map(|l| l.join(rel));
        vec![
            ("Brave", progs(r"BraveSoftware\Brave-Browser\Application\brave.exe"), data(r"BraveSoftware\Brave-Browser\User Data")),
            ("Chrome", progs(r"Google\Chrome\Application\chrome.exe"), data(r"Google\Chrome\User Data")),
            ("Edge", progs(r"Microsoft\Edge\Application\msedge.exe"), data(r"Microsoft\Edge\User Data")),
            ("Vivaldi", progs(r"Vivaldi\Application\vivaldi.exe"), data(r"Vivaldi\User Data")),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let support = home.join("Library/Application Support");
        let app = |name: &str| vec![PathBuf::from(format!("/Applications/{name}.app")), home.join(format!("Applications/{name}.app"))];
        vec![
            ("Brave", app("Brave Browser"), Some(support.join("BraveSoftware/Brave-Browser"))),
            ("Chrome", app("Google Chrome"), Some(support.join("Google/Chrome"))),
            ("Edge", app("Microsoft Edge"), Some(support.join("Microsoft Edge"))),
            ("Vivaldi", app("Vivaldi"), Some(support.join("Vivaldi"))),
        ]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        let bin = |names: &[&str]| {
            names.iter().flat_map(|n| [PathBuf::from("/usr/bin").join(n), PathBuf::from("/opt").join(n)]).collect::<Vec<_>>()
        };
        vec![
            ("Brave", bin(&["brave-browser", "brave", "brave.com/brave/brave-browser"]), Some(config.join("BraveSoftware/Brave-Browser"))),
            ("Chrome", bin(&["google-chrome", "google-chrome-stable"]), Some(config.join("google-chrome"))),
            ("Chromium", bin(&["chromium", "chromium-browser"]), Some(config.join("chromium"))),
            ("Edge", bin(&["microsoft-edge", "microsoft-edge-stable"]), Some(config.join("microsoft-edge"))),
            ("Vivaldi", bin(&["vivaldi", "vivaldi-stable"]), Some(config.join("vivaldi"))),
        ]
    }
}

/// Navigateurs Chromium installés.
pub fn detect_browsers() -> Vec<Browser> {
    candidates()
        .into_iter()
        .filter_map(|(name, programs, data)| {
            let program = programs.into_iter().find(|p| p.exists())?;
            Some(Browser {
                name: name.to_string(),
                program: program.to_string_lossy().into_owned(),
                profiles: data.map(|d| profiles(&d)).unwrap_or_default(),
            })
        })
        .collect()
}

/// Règles proposées pour un navigateur : chaque profil, et la navigation privée.
pub fn browser_rules(browser: &Browser, exit: &str) -> Vec<AppRule> {
    let rule = |name: String, args: String| AppRule { name, program: browser.program.clone(), args, exit: exit.to_string(), proxy_flag: true };
    let mut rules: Vec<AppRule> = browser
        .profiles
        .iter()
        .map(|(dir, name)| rule(format!("{} — {name}", browser.name), format!("--profile-directory=\"{dir}\"")))
        .collect();
    if rules.is_empty() {
        rules.push(rule(browser.name.clone(), String::new()));
    }
    rules.push(rule(format!("{} — navigation privée", browser.name), "--incognito".into()));
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_split_like_a_command_line() {
        assert_eq!(split_args(r#"--profile-directory="Profile 1" --incognito"#).unwrap(), ["--profile-directory=Profile 1", "--incognito"]);
        assert_eq!(split_args("  a   b ").unwrap(), ["a", "b"]);
        assert_eq!(split_args(r#""""#).unwrap(), [""]);
        assert!(split_args(r#"--x="a"#).is_err());
        assert!(split_args("").unwrap().is_empty());
    }

    #[test]
    fn chromium_browsers_get_the_proxy_flag() {
        assert!(is_chromium(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"));
        assert!(is_chromium("/Applications/Brave Browser.app"));
        assert!(is_chromium("/usr/bin/google-chrome-stable"));
        assert!(!is_chromium("/usr/bin/firefox"));
        assert_eq!(display_name("C:/x/msedge.exe"), "Msedge");
        assert_eq!(display_name("/Applications/Brave Browser.app"), "Brave Browser");

        let rule = AppRule {
            program: "brave.exe".into(),
            args: r#"--proxy-server=direct:// --incognito"#.into(),
            proxy_flag: true,
            ..AppRule::default()
        };
        let (_, args) = command_line(&rule, 41080).unwrap();
        assert_eq!(
            args,
            ["--incognito", "--proxy-server=socks5://127.0.0.1:41080", "--force-webrtc-ip-handling-policy=disable_non_proxied_udp"]
        );
        assert!(proxy_env(41080).contains(&("ALL_PROXY".into(), "socks5h://127.0.0.1:41080".into())));
    }

    #[test]
    fn browser_profiles_become_rules() {
        let dir = std::env::temp_dir().join(format!("cryptonaute-profils-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Local State"),
            r#"{"profile":{"info_cache":{"Default":{"name":"Perso"},"Profile 1":{"name":"Travail"}}}}"#,
        )
        .unwrap();
        let browser = Browser { name: "Brave".into(), program: "brave.exe".into(), profiles: profiles(&dir) };
        let _ = std::fs::remove_dir_all(&dir);
        let rules = browser_rules(&browser, "VPN");
        let names: Vec<&str> = rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Brave — Perso", "Brave — Travail", "Brave — navigation privée"]);
        assert_eq!(rules[1].args, r#"--profile-directory="Profile 1""#);
        assert!(rules.iter().all(|r| r.proxy_flag && r.exit == "VPN"));
    }
}
