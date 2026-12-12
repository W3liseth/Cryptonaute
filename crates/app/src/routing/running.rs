//! Applications ouvertes de l'utilisateur, proposées pour être lancées à
//! travers une sortie :
//! - Windows : programmes qui ont une fenêtre visible (hors programmes du système) ;
//! - Linux : programmes de l'utilisateur rattachés à la session graphique ;
//! - macOS : applications (`.app`) en cours d'exécution.

use std::collections::BTreeMap;
use std::path::Path;

use super::launch;

/// Application ouverte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningApp {
    pub name: String,
    /// Exécutable (paquet `.app` sous macOS).
    pub program: String,
}

/// Applications ouvertes, une par programme, triées par nom.
pub fn list() -> Vec<RunningApp> {
    let own = std::env::current_exe().ok();
    let mut found: BTreeMap<String, RunningApp> = BTreeMap::new();
    for program in sys::programs() {
        if own.as_deref().is_some_and(|o| Path::new(&program) == o) || launch::display_name(&program).eq_ignore_ascii_case("cryptonaute") {
            continue;
        }
        let key = program.to_lowercase();
        found.entry(key).or_insert_with(|| {
            let name = sys::describe(&program).unwrap_or_else(|| launch::display_name(&program));
            RunningApp { name, program }
        });
    }
    let mut apps: Vec<RunningApp> = found.into_values().collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
        GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW,
    };

    /// Ajoute à la liste (`lparam`) le processus d'une fenêtre principale visible.
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` est l'adresse du vecteur passé à `EnumWindows`, vivant
        // pendant toute l'énumération ; `hwnd` est fourni par le système.
        unsafe {
            let pids = &mut *(lparam as *mut Vec<u32>);
            let tool = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
            if IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() && !tool && GetWindowTextLengthW(hwnd) > 0 {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid != 0 && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        1
    }

    fn image_path(pid: u32) -> Option<String> {
        // SAFETY: accès en lecture limitée ; la poignée est fermée avant de sortir.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    /// Description du fichier (ressource de version), ex. « Visual Studio Code ».
    pub fn describe(program: &str) -> Option<String> {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let path = wide(program);
        // SAFETY: chaîne terminée par un zéro ; le tampon a la taille demandée par
        // le système, et les pointeurs renvoyés par VerQueryValueW pointent dans ce
        // tampon, lu seulement pendant qu'il est vivant, dans la longueur indiquée.
        unsafe {
            let size = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
            if size == 0 {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            let key = wide("\\VarFileInfo\\Translation");
            if VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) == 0 || len < 4 {
                return None;
            }
            let lang = *(ptr as *const u16);
            let codepage = *(ptr as *const u16).add(1);
            let key = wide(&format!("\\StringFileInfo\\{lang:04x}{codepage:04x}\\FileDescription"));
            if VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) == 0 || len == 0 {
                return None;
            }
            let text = std::slice::from_raw_parts(ptr as *const u16, len as usize);
            let text = String::from_utf16_lossy(text);
            let text = text.trim_end_matches('\0').trim();
            (!text.is_empty()).then(|| text.to_string())
        }
    }

    pub fn programs() -> Vec<String> {
        let mut pids: Vec<u32> = Vec::new();
        // SAFETY: le rappel ne conserve pas le pointeur au-delà de l'appel.
        unsafe {
            EnumWindows(Some(collect), &mut pids as *mut Vec<u32> as LPARAM);
        }
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
        pids.into_iter()
            .filter_map(image_path)
            // Explorateur, hôtes d'applications et autres programmes du système.
            .filter(|p| !p.to_lowercase().starts_with(&windir))
            .collect()
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use std::process::Command;

    pub fn describe(_program: &str) -> Option<String> {
        None
    }

    /// Paquets `.app` dont un exécutable tourne pour l'utilisateur.
    pub fn programs() -> Vec<String> {
        let Ok(out) = Command::new("/bin/ps").args(["-x", "-o", "comm="]).output() else { return Vec::new() };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                // Le premier « .app » est le paquet principal (les assistants sont imbriqués).
                let end = line.find(".app/Contents/MacOS/")? + ".app".len();
                Some(line[..end].to_string())
            })
            .filter(|p| !p.starts_with("/System/") && !p.starts_with("/Library/Apple/"))
            .collect()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use std::os::unix::fs::MetadataExt;

    /// Programmes d'infrastructure, jamais proposés.
    const IGNORED: &[&str] = &[
        "bash", "sh", "zsh", "fish", "dash", "systemd", "dbus-daemon", "dbus-broker", "pipewire", "pipewire-pulse",
        "wireplumber", "pulseaudio", "xwayland", "xorg", "gnome-shell", "kwin_wayland", "kwin_x11", "plasmashell",
        "ssh-agent", "gpg-agent", "at-spi-bus-launcher", "at-spi2-registryd", "xdg-desktop-portal",
    ];

    pub fn describe(_program: &str) -> Option<String> {
        None
    }

    /// Programmes de l'utilisateur rattachés à la session graphique.
    pub fn programs() -> Vec<String> {
        // SAFETY: getuid ne peut pas échouer.
        let uid = unsafe { libc::getuid() };
        let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
        entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit()))
            .filter(|e| e.metadata().is_ok_and(|m| m.uid() == uid))
            .filter(|e| {
                std::fs::read(e.path().join("environ"))
                    .is_ok_and(|env| env.split(|b| *b == 0).any(|v| v.starts_with(b"DISPLAY=") || v.starts_with(b"WAYLAND_DISPLAY=")))
            })
            .filter_map(|e| std::fs::read_link(e.path().join("exe")).ok())
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|p| !p.ends_with(" (deleted)") && !p.starts_with("/usr/libexec/") && !p.contains("/lib/systemd/"))
            .filter(|p| {
                let name = p.rsplit('/').next().unwrap_or_default().to_lowercase();
                !IGNORED.contains(&name.as_str()) && !name.starts_with("xdg-") && !name.starts_with("gvfs")
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn listing_never_fails() {
        // Aucune application n'est garantie (machine sans session graphique) :
        // la liste doit simplement être cohérente.
        let apps = super::list();
        assert!(apps.iter().all(|a| !a.name.is_empty() && !a.program.is_empty()));
        assert!(apps.iter().all(|a| !a.name.eq_ignore_ascii_case("cryptonaute")));
    }
}
