//! Développement uniquement : scènes prédéfinies et capture d'écran
//! automatique, pour vérifier le rendu sans manipulation.
//!
//! `CRYPTONAUTE_DEMO=1 CRYPTONAUTE_SCENE=connected CRYPTONAUTE_SCREENSHOT=capture.png`
//! ouvre la scène, attend qu'elle soit stable, enregistre la fenêtre puis quitte.

use eframe::egui::{self, UserData, ViewportCommand};

use super::app::{App, ToastKind};

pub struct Scene {
    name: String,
    output: Option<String>,
    step: u32,
    started: f64,
    requested: bool,
}

impl Scene {
    pub fn from_env() -> Option<Self> {
        if !cfg!(debug_assertions) {
            return None;
        }
        let name = std::env::var("CRYPTONAUTE_SCENE").ok();
        let output = std::env::var("CRYPTONAUTE_SCREENSHOT").ok();
        if name.is_none() && output.is_none() {
            return None;
        }
        Some(Scene {
            name: name.unwrap_or_else(|| "main".into()),
            output,
            step: 0,
            started: 0.0,
            requested: false,
        })
    }

    /// Fait avancer la scène ; renvoie vrai quand la capture est enregistrée.
    pub fn tick(app: &mut App, ctx: &egui::Context) {
        let Some(mut scene) = app.scene.take() else { return };
        if scene.step == 0 {
            scene.started = app.now;
            scene.setup(app);
        }
        scene.step += 1;
        let elapsed = app.now - scene.started;
        let delay = match scene.name.as_str() {
            "connected" | "multi" | "scrolled" | "network" | "network-menu" | "hide-show" => 6.0,
            "update-auto" => 4.0,
            "apps" | "apps-only" | "apps-browsers" => 5.0,
            "network-switch" => 5.0,
            _ => 2.5,
        };
        if scene.name == "multi" && scene.step > 1 && elapsed > 2.2 && !app.is_active("homelab") && app.pending.is_none() {
            app.select("homelab");
            app.toggle_power();
        }
        // Changement d'interface d'un tunnel connecté : reconnexion automatique.
        if scene.name == "network-switch"
            && elapsed > 2.0
            && app.pending.is_none()
            && app.is_active("bureau-paris")
            && app.current().is_some_and(|t| t.interface.is_none())
        {
            app.set_tunnel_interface("bureau-paris", Some("Wi-Fi".into()));
        }
        // Menu de l'interface réseau ouvert, une fois la connexion établie.
        if scene.name == "network-menu" && elapsed > 4.0 {
            if let Some(name) = app.selected.clone() {
                egui::Popup::open_id(ctx, egui::Id::new(format!("network-{name}")).with("menu"));
            }
        }
        // Menu des navigateurs détectés ouvert.
        if scene.name == "apps-browsers" && elapsed > 3.0 {
            egui::Popup::open_id(ctx, egui::Id::new("browser-rules").with("menu"));
        }
        if let Some(path) = &scene.output {
            if elapsed > delay && !scene.requested {
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
                scene.requested = true;
            }
            let shot = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(image) = shot {
                let [w, h] = image.size;
                let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                    let _ = img.save(path);
                }
                crate::request_quit();
            }
        }
        ctx.request_repaint();
        app.scene = Some(scene);
    }

    fn setup(&self, app: &mut App) {
        match self.name.as_str() {
            "connected" => {
                app.select("bureau-paris");
                app.toggle_power();
            }
            "multi" => {
                app.select("bureau-paris");
                app.toggle_power();
            }
            "scrolled" => {
                app.select("bureau-paris");
                app.toggle_power();
                app.scroll_to_bottom = true;
            }
            "network" | "network-menu" => {
                app.select("bureau-paris");
                app.set_tunnel_interface("bureau-paris", Some("Wi-Fi".into()));
                app.toggle_power();
            }
            "network-switch" => {
                app.select("bureau-paris");
                app.set_tunnel_interface("bureau-paris", None);
                app.toggle_power();
            }
            "editor" => {
                app.select("bureau-paris");
                app.edit_tunnel();
            }
            "new" => app.new_tunnel(),
            "confirm" => app.ask_delete(),
            "options" => app.open_options(),
            "notes" => {
                app.open_options();
                app.open_patch_notes();
            }
            "update" => {
                let info = crate::updater::UpdateInfo::demo();
                crate::updater::store(Some(info.clone()));
                app.on_update_found(Some(info), false);
                app.open_update();
            }
            "update-auto" => {
                // Recherche automatique : la proposition attend la fermeture de l'éditeur.
                app.select("bureau-paris");
                app.edit_tunnel();
                let info = crate::updater::UpdateInfo::demo();
                crate::updater::store(Some(info.clone()));
                app.on_update_found(Some(info), true);
                crate::events::spawn(
                    || std::thread::sleep(std::time::Duration::from_secs(2)),
                    |app, ()| app.close_modal_where(|m| matches!(m, super::app::Modal::Editor(_))),
                );
            }
            "hide-show" => {
                // Masque la fenêtre puis la réaffiche depuis un autre thread,
                // comme le fait l'icône de notification.
                if let Some(ctx) = crate::events::context() {
                    crate::hide_window(&ctx);
                }
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    crate::show_window();
                    crate::events::post(|app| app.toast("Fenêtre réaffichée", ToastKind::Info));
                });
            }
            "apps" | "apps-browsers" => {
                // Tunnel réservé aux applications, connecté, et sa sortie.
                let _ = app.backend.set_apps_only("bureau-paris", true);
                app.load_tunnels(Some(Some("bureau-paris".into())));
                app.toggle_power();
                app.set_tab(super::app::Tab::Applications);
                app.select_exit("bureau-paris");
            }
            "apps-waiting" | "apps-bottom" => {
                app.set_tab(super::app::Tab::Applications);
                app.select_exit("bureau-paris");
                app.scroll_to_bottom = self.name == "apps-bottom";
            }
            "apps-empty" => {
                app.routing = Default::default();
                app.router.sync(&app.routing);
                app.set_tab(super::app::Tab::Applications);
            }
            "apps-add" => {
                app.set_tab(super::app::Tab::Applications);
                app.select_exit("bureau-paris");
                app.open_app_picker("bureau-paris");
                // Deux applications cochées, pour montrer la sélection multiple.
                for m in app.modals.iter_mut() {
                    if let super::app::Modal::AddApp(p) = &mut m.modal {
                        p.selected.insert(r"C:\Windows\System32\notepad.exe".into());
                        p.selected.insert(r"C:\Users\demo\AppData\Roaming\Spotify\Spotify.exe".into());
                    }
                }
            }
            "apps-exit" => {
                app.set_tab(super::app::Tab::Applications);
                app.new_exit();
            }
            "apps-only" => {
                let _ = app.backend.set_apps_only("bureau-paris", true);
                app.load_tunnels(Some(Some("bureau-paris".into())));
                app.toggle_power();
            }
            "toasts" => {
                app.toast("Connecté à « bureau-paris »", ToastKind::Success);
                app.toast("Le service Cryptonaute n'est pas démarré. Réinstallez l'application.", ToastKind::Error);
                app.toast("Tunnel « homelab » déconnecté", ToastKind::Info);
            }
            _ => {}
        }
    }
}
