//! Icône d'une application, pour l'afficher dans les listes :
//! - Windows : icône de l'exécutable, convertie en PNG ;
//! - Linux : icône du lanceur (`.desktop`) dans le thème `hicolor` ou `pixmaps` ;
//! - macOS : image PNG du fichier `.icns` du paquet `.app`.

/// Image encodée (PNG ou SVG), prête pour les chargeurs d'images d'egui.
#[derive(Clone, Debug)]
pub struct IconBytes {
    pub bytes: Vec<u8>,
    pub svg: bool,
}

/// Icône de `program`, si elle peut être trouvée.
pub fn load(program: &str) -> Option<IconBytes> {
    let program = program.trim().trim_matches('"');
    if program.is_empty() {
        return None;
    }
    sys::load(program)
}

#[cfg(windows)]
mod sys {
    use std::io::Cursor;

    use windows_sys::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HBITMAP,
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows_sys::Win32::UI::Shell::{SHDefExtractIconW, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

    use super::IconBytes;

    /// Pixels (BGRA, de haut en bas) d'un bitmap, avec ses dimensions.
    ///
    /// # Safety
    /// `bitmap` doit être un bitmap valide.
    unsafe fn pixels(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
        // SAFETY: (pour tout le bloc) structures locales de la bonne taille, tampon
        // dimensionné pour `width × height` pixels de 32 bits, DC libéré en sortie.
        unsafe {
            let mut info: BITMAP = std::mem::zeroed();
            if GetObjectW(bitmap, std::mem::size_of::<BITMAP>() as i32, (&mut info as *mut BITMAP).cast()) == 0 {
                return None;
            }
            let (w, h) = (info.bmWidth, info.bmHeight.abs());
            if w <= 0 || h <= 0 || w > 512 || h > 512 {
                return None;
            }
            let mut header: BITMAPINFO = std::mem::zeroed();
            header.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut buf = vec![0u8; (w * h * 4) as usize];
            let dc = GetDC(std::ptr::null_mut());
            let lines = GetDIBits(dc, bitmap, 0, h as u32, buf.as_mut_ptr().cast(), &mut header, DIB_RGB_COLORS);
            ReleaseDC(std::ptr::null_mut(), dc);
            (lines == h).then_some((w as u32, h as u32, buf))
        }
    }

    /// Image RGBA d'une icône (transparence comprise).
    ///
    /// # Safety
    /// `icon` doit être une icône valide ; elle n'est pas détruite ici.
    unsafe fn rgba(icon: HICON) -> Option<(u32, u32, Vec<u8>)> {
        // SAFETY: les bitmaps renvoyés par GetIconInfo appartiennent à l'appelant
        // et sont supprimés avant de sortir.
        unsafe {
            let mut info: ICONINFO = std::mem::zeroed();
            if GetIconInfo(icon, &mut info) == 0 {
                return None;
            }
            let color = (!info.hbmColor.is_null()).then(|| pixels(info.hbmColor)).flatten();
            let mask = (!info.hbmMask.is_null()).then(|| pixels(info.hbmMask)).flatten();
            if !info.hbmColor.is_null() {
                DeleteObject(info.hbmColor);
            }
            if !info.hbmMask.is_null() {
                DeleteObject(info.hbmMask);
            }
            let (w, h, mut px) = color?;
            let has_alpha = px.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
            for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                p.swap(0, 2); // BGRA → RGBA
                if !has_alpha {
                    // Icône sans canal alpha : le masque (blanc = transparent) le donne.
                    let transparent = mask.as_ref().is_some_and(|(_, _, m)| m.get(i * 4).is_some_and(|v| *v != 0));
                    p[3] = if transparent { 0 } else { 255 };
                }
            }
            Some((w, h, px))
        }
    }

    pub fn load(program: &str) -> Option<IconBytes> {
        let path: Vec<u16> = program.encode_utf16().chain([0]).collect();
        let mut icon: HICON = std::ptr::null_mut();
        // SAFETY: chemin terminé par un zéro ; l'icône obtenue est détruite plus bas.
        let hr = unsafe { SHDefExtractIconW(path.as_ptr(), 0, 0, &mut icon, std::ptr::null_mut(), 48) };
        if hr != 0 || icon.is_null() {
            // Repli : icône fournie par l'Explorateur (32 pixels).
            let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
            // SAFETY: structure locale de la taille indiquée.
            let ok = unsafe {
                SHGetFileInfoW(
                    path.as_ptr(),
                    FILE_ATTRIBUTE_NORMAL,
                    &mut info,
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    SHGFI_ICON | SHGFI_LARGEICON,
                )
            };
            if ok == 0 || info.hIcon.is_null() {
                return None;
            }
            icon = info.hIcon;
        }
        // SAFETY: icône valide obtenue ci-dessus, détruite après conversion.
        let image = unsafe {
            let image = rgba(icon);
            DestroyIcon(icon);
            image
        };
        let (w, h, px) = image?;
        let img = image::RgbaImage::from_raw(w, h, px)?;
        let mut png = Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(IconBytes { bytes: png.into_inner(), svg: false })
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use std::path::{Path, PathBuf};

    use super::IconBytes;

    /// Fichier `.icns` du paquet : `CFBundleIconFile` (Info.plist XML), sinon
    /// `AppIcon.icns` ou le premier `.icns` des ressources.
    fn icns_path(bundle: &Path) -> Option<PathBuf> {
        let resources = bundle.join("Contents/Resources");
        let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap_or_default();
        if let Some(rest) = plist.split("<key>CFBundleIconFile</key>").nth(1) {
            let name = rest.split("<string>").nth(1)?.split("</string>").next()?.trim().to_string();
            let file = if name.ends_with(".icns") { name } else { format!("{name}.icns") };
            let path = resources.join(file);
            if path.is_file() {
                return Some(path);
            }
        }
        let app_icon = resources.join("AppIcon.icns");
        if app_icon.is_file() {
            return Some(app_icon);
        }
        std::fs::read_dir(&resources)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "icns"))
    }

    /// Image PNG la plus proche de 256 pixels dans un fichier `.icns`.
    pub(super) fn png_from_icns(data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 8 || &data[..4] != b"icns" {
            return None;
        }
        let mut best: Option<(u32, &[u8])> = None;
        let mut i = 8;
        while i + 8 <= data.len() {
            let len = u32::from_be_bytes(data[i + 4..i + 8].try_into().ok()?) as usize;
            if len < 8 || i + len > data.len() {
                break;
            }
            let chunk = &data[i + 8..i + len];
            if chunk.starts_with(b"\x89PNG\r\n\x1a\n") && chunk.len() >= 24 {
                let width = u32::from_be_bytes(chunk[16..20].try_into().ok()?);
                let score = width.abs_diff(256);
                if best.is_none_or(|(s, _)| score < s) {
                    best = Some((score, chunk));
                }
            }
            i += len;
        }
        best.map(|(_, png)| png.to_vec())
    }

    pub fn load(program: &str) -> Option<IconBytes> {
        let bundle = Path::new(program);
        let data = std::fs::read(icns_path(bundle)?).ok()?;
        Some(IconBytes { bytes: png_from_icns(&data)?, svg: false })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use std::path::{Path, PathBuf};

    use super::IconBytes;

    fn data_dirs() -> Vec<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let mut dirs = vec![home.join(".local/share")];
        let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
        dirs.push(home.join(".local/share/flatpak/exports/share"));
        dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
        dirs
    }

    /// Valeur `Icon=` du lanceur qui correspond à `program`.
    fn desktop_icon(program: &str) -> Option<String> {
        let base = program.rsplit('/').next().unwrap_or(program).to_lowercase();
        let mut by_stem = None;
        for dir in data_dirs() {
            let Ok(entries) = std::fs::read_dir(dir.join("applications")) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "desktop") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim().to_string());
                let Some(icon) = field("Icon=") else { continue };
                let exec = field("Exec=").unwrap_or_default();
                let target = exec.split_whitespace().find(|t| !t.contains('=') && *t != "env").unwrap_or_default().trim_matches('"');
                if target == program || target.rsplit('/').next().is_some_and(|t| t.to_lowercase() == base) {
                    return Some(icon);
                }
                // Lanceur d'un script (ex. brave-browser pour /opt/brave.com/brave/brave).
                let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                if by_stem.is_none() && (stem == base || stem.starts_with(&format!("{base}-")) || stem.ends_with(&format!(".{base}"))) {
                    by_stem = Some(icon);
                }
            }
        }
        by_stem
    }

    /// Fichier d'une icône nommée, dans le thème `hicolor` puis `pixmaps`.
    fn themed(name: &str) -> Option<PathBuf> {
        for dir in data_dirs() {
            let theme = dir.join("icons/hicolor");
            for size in ["256x256", "128x128", "96x96", "64x64", "48x48"] {
                let png = theme.join(size).join("apps").join(format!("{name}.png"));
                if png.is_file() {
                    return Some(png);
                }
            }
            let svg = theme.join("scalable/apps").join(format!("{name}.svg"));
            if svg.is_file() {
                return Some(svg);
            }
            for ext in ["png", "svg"] {
                let pixmap = dir.join("pixmaps").join(format!("{name}.{ext}"));
                if pixmap.is_file() {
                    return Some(pixmap);
                }
            }
        }
        None
    }

    pub fn load(program: &str) -> Option<IconBytes> {
        let base = program.rsplit('/').next().unwrap_or(program).to_string();
        let path = match desktop_icon(program) {
            Some(icon) if icon.starts_with('/') => Some(PathBuf::from(icon)),
            Some(icon) => themed(&icon),
            None => None,
        }
        .or_else(|| themed(&base))?;
        let svg = Path::new(&path).extension().is_some_and(|e| e == "svg");
        Some(IconBytes { bytes: std::fs::read(&path).ok()?, svg })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn missing_program_has_no_icon() {
        assert!(super::load("").is_none());
        assert!(super::load("/chemin/absent/cryptonaute-introuvable").is_none());
    }

    /// L'icône d'un exécutable du système est extraite et encodée en PNG.
    #[cfg(windows)]
    #[test]
    fn windows_executable_icon() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let icon = super::load(&format!(r"{windir}\explorer.exe")).expect("icône de l'Explorateur");
        assert!(!icon.svg && icon.bytes.starts_with(b"\x89PNG"));
        let img = image::load_from_memory(&icon.bytes).unwrap();
        assert!(img.width() >= 32);
        assert!(img.to_rgba8().pixels().any(|p| p[3] == 0), "transparence perdue");
    }

    /// Icône trouvée par le lanceur `.desktop` dont `Exec=` désigne le programme.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn desktop_entry_icon() {
        let root = std::env::temp_dir().join(format!("cryptonaute-icones-{}", std::process::id()));
        let apps = root.join("applications");
        let icons = root.join("icons/hicolor/128x128/apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(apps.join("exemple.desktop"), "[Desktop Entry]\nName=Exemple\nExec=/opt/exemple/bin/exemple-bin %U\nIcon=exemple-icone\n").unwrap();
        std::fs::write(icons.join("exemple-icone.png"), b"\x89PNG\r\n\x1a\nfactice").unwrap();
        // SAFETY: seul ce test lit ou écrit XDG_DATA_DIRS.
        unsafe { std::env::set_var("XDG_DATA_DIRS", &root) };
        let icon = super::load("/opt/exemple/bin/exemple-bin");
        let _ = std::fs::remove_dir_all(&root);
        let icon = icon.expect("icône du lanceur");
        assert!(!icon.svg && icon.bytes.starts_with(b"\x89PNG"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn icns_png_is_found() {
        let png = |w: u32| {
            let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            v.extend(w.to_be_bytes());
            v.extend(w.to_be_bytes());
            v
        };
        let mut data = b"icns\0\0\0\0".to_vec();
        for (kind, w) in [(b"ic07", 128u32), (b"ic08", 256)] {
            let chunk = png(w);
            data.extend(kind);
            data.extend(((chunk.len() + 8) as u32).to_be_bytes());
            data.extend(chunk);
        }
        let best = super::sys::png_from_icns(&data).unwrap();
        assert_eq!(u32::from_be_bytes(best[16..20].try_into().unwrap()), 256);
    }
}
