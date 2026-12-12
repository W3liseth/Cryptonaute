//! Onglet « Applications » : sorties réseau (proxys liés à un tunnel ou à une
//! interface), applications lancées à travers elles et extension de navigateur
//! pour les profils et la navigation privée. Logique et dessin.

use eframe::egui::{self, Align, Color32, CursorIcon, Id, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2};
use eframe::epaint::RectShape;

use super::app::{App, AppEditor, AppIcon, AppPicker, ExitEditor, Modal, Tab, ToastKind};
use super::icons::{self, Icon};
use super::paint::{self, cr, WithOpacity};
use super::theme::{self, Accent, Weight};
use super::view::{card_title, definition_list, ListOut, Row};
use super::widgets::{self, Button, ChipKind, Kind, Size};
use super::format;
use crate::backend;
use crate::events;
use crate::routing::{self, launch, AppRule, Exit, ExitState, Target};

/// État résumé d'une sortie.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExitMood {
    Ready,
    Waiting,
    Error,
}

/// Choix d'une liste déroulante de cibles.
pub(super) struct TargetChoice {
    pub target: Target,
    pub label: String,
    pub hint: String,
}

impl App {
    // ---------- Logique ----------

    /// Recalcule l'interface de chaque sortie d'après l'état du service.
    pub fn refresh_router(&mut self) {
        // Port automatique pris par un autre programme : la sortie en change.
        let busy: Vec<String> = self
            .routing
            .exits
            .iter()
            .filter(|e| !e.manual_port && self.router.state(&e.name).listen_error.is_some())
            .map(|e| e.name.clone())
            .collect();
        if !busy.is_empty() {
            for name in &busy {
                let port = self.routing.free_port();
                if let Some(e) = self.routing.exits.iter_mut().find(|e| &e.name == name) {
                    e.port = port;
                }
            }
            // Enregistre puis relance les sorties (`commit_routing` rappelle cette fonction).
            if self.backend.save_routing(&self.routing).is_ok() {
                self.router.sync(&self.routing);
            }
        }
        self.router.update(self.status.as_ref(), &self.tunnels);
        if backend::is_demo() {
            self.router.demo_traffic();
        }
    }

    pub fn set_tab(&mut self, tab: Tab) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.view_since = self.now;
        self.filter.clear();
        if tab == Tab::Applications {
            if self.interfaces.is_none() {
                self.refresh_interfaces();
            }
            self.detect_browsers();
        }
    }

    fn detect_browsers(&mut self) {
        if self.browsers.is_some() {
            return;
        }
        if backend::is_demo() {
            self.browsers = Some(vec![launch::Browser {
                name: "Brave".into(),
                program: r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe".into(),
                profiles: vec![("Default".into(), "Perso".into()), ("Profile 1".into(), "Travail".into())],
            }]);
            return;
        }
        self.browsers = Some(Vec::new());
        events::spawn(launch::detect_browsers, |app, found| app.browsers = Some(found));
    }

    /// Enregistre les sorties et applications, puis met les proxys à jour.
    fn commit_routing(&mut self) -> bool {
        match self.backend.save_routing(&self.routing) {
            Ok(()) => {
                self.router.sync(&self.routing);
                self.refresh_router();
                true
            }
            Err(e) => {
                self.routing = self.backend.routing();
                self.toast(e, ToastKind::Error);
                false
            }
        }
    }

    pub fn current_exit(&self) -> Option<&Exit> {
        self.routing.exit(self.selected_exit.as_deref()?)
    }

    pub fn select_exit(&mut self, name: &str) {
        if self.selected_exit.as_deref() != Some(name) {
            self.selected_exit = Some(name.to_string());
            self.view_since = self.now;
        }
    }

    pub fn select_exit_relative(&mut self, delta: i32) {
        let exits = &self.routing.exits;
        let i = exits.iter().position(|e| Some(&e.name) == self.selected_exit.as_ref());
        let next = match i {
            Some(i) => (i as i32 + delta).clamp(0, exits.len() as i32 - 1) as usize,
            None => 0,
        };
        if let Some(name) = exits.get(next).map(|e| e.name.clone()) {
            self.select_exit(&name);
        }
    }

    /// Cible proposée pour une nouvelle sortie : la première sans sortie parmi les
    /// tunnels réservés aux applications, les autres tunnels, puis les interfaces.
    fn default_target(&self) -> Option<Target> {
        let tunnels = |apps_only: bool| {
            self.tunnels.iter().filter(move |t| t.error.is_none() && t.apps_only == apps_only).map(|t| Target::Tunnel(t.name.clone()))
        };
        let interfaces: Vec<Target> = match &self.interfaces {
            Some(Ok(list)) => list.iter().map(|i| Target::Interface(i.name.clone())).collect(),
            _ => Vec::new(),
        };
        let candidates: Vec<Target> = tunnels(true).chain(tunnels(false)).chain(interfaces).collect();
        let used = |t: &Target| self.routing.exits.iter().any(|e| &e.target == t);
        candidates.iter().find(|t| !used(t)).or(candidates.first()).cloned()
    }

    pub fn new_exit(&mut self) {
        if self.interfaces.is_none() {
            self.refresh_interfaces();
        }
        let port = self.routing.free_port();
        let editor = ExitEditor {
            previous: None,
            target: self.default_target(),
            manual_port: false,
            port: port.to_string(),
            auto_port: port,
            error: None,
        };
        self.open_modal(Modal::Exit(Box::new(editor)));
    }

    pub fn edit_exit(&mut self) {
        let Some(exit) = self.current_exit().cloned() else { return };
        self.refresh_interfaces();
        // Un port automatique déjà ouvert par la sortie est conservé.
        let listening = self.router.state(&exit.name).listen_error.is_none();
        let auto_port = if !exit.manual_port && listening { exit.port } else { self.routing.free_port() };
        let editor = ExitEditor {
            previous: Some(exit.name),
            target: Some(exit.target),
            manual_port: exit.manual_port,
            port: exit.port.to_string(),
            auto_port,
            error: None,
        };
        self.open_modal(Modal::Exit(Box::new(editor)));
    }

    pub fn exit_editor_mut(&mut self) -> Option<&mut ExitEditor> {
        self.modals.iter_mut().rev().find_map(|m| match &mut m.modal {
            Modal::Exit(ed) if m.closing.is_none() => Some(ed.as_mut()),
            _ => None,
        })
    }

    pub fn save_exit_editor(&mut self) {
        let Some(ed) = self.exit_editor_mut() else { return };
        let (manual, port, auto_port, target, previous) = (ed.manual_port, ed.port.clone(), ed.auto_port, ed.target.clone(), ed.previous.clone());
        let check = (if manual { routing::validate_port(&port) } else { Ok(auto_port) }).and_then(|port| {
            let target = target.ok_or("choisissez par où passe la sortie")?;
            let name = self.routing.exit_name_for(&target, previous.as_deref());
            self.routing.check_exit(&name, port, previous.as_deref()).map(|()| (name, port, target))
        });
        let (name, port, target) = match check {
            Ok(v) => v,
            Err(e) => {
                if let Some(ed) = self.exit_editor_mut() {
                    ed.error = Some(format::capitalize(&e));
                }
                return;
            }
        };
        match &previous {
            Some(prev) => {
                self.routing.rename_exit(prev, &name);
                if let Some(e) = self.routing.exits.iter_mut().find(|e| e.name == name) {
                    e.port = port;
                    e.target = target;
                    e.manual_port = manual;
                }
            }
            None => self.routing.exits.push(Exit { name: name.clone(), target, port, manual_port: manual }),
        }
        if self.commit_routing() {
            self.close_modal_where(|m| matches!(m, Modal::Exit(_)));
            self.select_exit(&name);
            self.view_since = self.now;
            self.toast(
                if previous.is_some() { format!("Sortie « {name} » mise à jour") } else { format!("Sortie « {name} » créée") },
                ToastKind::Success,
            );
        }
    }

    pub fn ask_delete_exit(&mut self) {
        if let Some(name) = self.current_exit().map(|e| e.name.clone()) {
            self.open_modal(Modal::ConfirmExit { name });
        }
    }

    pub fn confirm_delete_exit(&mut self, name: String) {
        self.close_modal_where(|m| matches!(m, Modal::ConfirmExit { .. }));
        self.routing.remove_exit(&name);
        if self.commit_routing() {
            self.selected_exit = self.routing.exits.first().map(|e| e.name.clone());
            self.view_since = self.now;
            self.toast(format!("Sortie « {name} » supprimée"), ToastKind::Success);
        }
    }

    pub fn set_exit_target(&mut self, name: &str, target: Target) {
        // La sortie prend le nom de sa nouvelle cible ; ses applications la suivent.
        let label = target.label();
        let new_name = self.routing.exit_name_for(&target, Some(name));
        self.routing.rename_exit(name, &new_name);
        if let Some(e) = self.routing.exits.iter_mut().find(|e| e.name == new_name) {
            e.target = target;
        }
        if self.commit_routing() {
            self.selected_exit = Some(new_name.clone());
            self.toast(format!("La sortie « {new_name} » passe désormais par : {label}"), ToastKind::Success);
        }
    }

    /// Ajoute des applications à la sortie (sans doublon).
    pub fn add_apps(&mut self, rules: Vec<AppRule>) {
        let mut added = 0;
        for rule in rules {
            let exists = self
                .routing
                .apps
                .iter()
                .any(|a| a.exit == rule.exit && a.program == rule.program && a.args == rule.args);
            if !exists {
                self.routing.apps.push(rule);
                added += 1;
            }
        }
        if added > 0 && self.commit_routing() {
            let s = if added > 1 { "s" } else { "" };
            self.toast(format!("{added} application{s} ajoutée{s}"), ToastKind::Success);
        } else if added == 0 {
            self.toast("Déjà dans la liste", ToastKind::Info);
        }
    }

    pub fn pick_app_program(&mut self, exit: String) {
        events::spawn(
            || {
                let dialog = rfd::FileDialog::new().set_title("Choisir une application");
                #[cfg(windows)]
                let dialog = dialog.add_filter("Applications", &["exe"]);
                #[cfg(target_os = "macos")]
                let dialog = dialog.set_directory("/Applications");
                dialog.pick_files().unwrap_or_default()
            },
            move |app, files| {
                let rules = files
                    .into_iter()
                    .map(|path| {
                        let program = path.to_string_lossy().into_owned();
                        AppRule {
                            name: launch::display_name(&program),
                            proxy_flag: launch::is_chromium(&program),
                            program,
                            args: String::new(),
                            exit: exit.clone(),
                        }
                    })
                    .collect::<Vec<_>>();
                if !rules.is_empty() {
                    app.add_apps(rules);
                }
            },
        );
    }

    /// Fenêtre « Ajouter une application » : applications ouvertes, ou « Parcourir… ».
    pub fn open_app_picker(&mut self, exit: &str) {
        let running = backend::is_demo().then(demo_running_apps);
        if let Some(list) = &running {
            self.request_icons(list.iter().map(|a| a.program.clone()).collect());
        }
        let picker = AppPicker { exit: exit.to_string(), running, filter: String::new(), selected: Default::default() };
        self.open_modal(Modal::AddApp(Box::new(picker)));
        if !backend::is_demo() {
            events::spawn(routing::running::list, |app, found| {
                app.request_icons(found.iter().map(|a| a.program.clone()).collect());
                for m in app.modals.iter_mut() {
                    if let Modal::AddApp(p) = &mut m.modal {
                        p.running = Some(found.clone());
                    }
                }
            });
        }
    }

    /// Ajoute les applications ouvertes `chosen` à la sortie `exit`.
    pub fn add_running_apps(&mut self, exit: String, chosen: Vec<routing::running::RunningApp>) {
        self.close_modal_where(|m| matches!(m, Modal::AddApp(_)));
        let rules = chosen
            .into_iter()
            .map(|a| AppRule {
                proxy_flag: launch::is_chromium(&a.program),
                name: a.name,
                program: a.program,
                args: String::new(),
                exit: exit.clone(),
            })
            .collect();
        self.add_apps(rules);
    }

    /// Charge en arrière-plan les icônes des programmes qui n'en ont pas encore.
    pub fn request_icons(&mut self, programs: Vec<String>) {
        let mut missing: Vec<String> = programs.into_iter().filter(|p| !self.app_icons.contains_key(p)).collect();
        missing.sort();
        missing.dedup();
        if missing.is_empty() {
            return;
        }
        for p in &missing {
            self.app_icons.insert(p.clone(), None);
        }
        events::spawn(
            move || {
                missing
                    .into_iter()
                    .map(|program| {
                        let icon = routing::icon::load(&program).map(|icon| {
                            use std::hash::{Hash, Hasher};
                            let mut h = std::collections::hash_map::DefaultHasher::new();
                            program.hash(&mut h);
                            let ext = if icon.svg { "svg" } else { "png" };
                            AppIcon { uri: format!("bytes://app-icon/{:016x}.{ext}", h.finish()), bytes: icon.bytes.into() }
                        });
                        (program, icon)
                    })
                    .collect::<Vec<_>>()
            },
            |app, icons| {
                for (program, icon) in icons {
                    app.app_icons.insert(program, icon);
                }
            },
        );
    }

    /// « Parcourir… » depuis la fenêtre d'ajout.
    pub fn browse_app(&mut self, exit: String) {
        self.close_modal_where(|m| matches!(m, Modal::AddApp(_)));
        self.pick_app_program(exit);
    }

    pub fn launch_app(&mut self, index: usize) {
        let Some(rule) = self.routing.apps.get(index).cloned() else { return };
        let Some(exit) = self.routing.exit(&rule.exit).cloned() else { return };
        if backend::is_demo() {
            self.toast(format!("« {} » lancée par « {} » (démo)", rule.name, exit.name), ToastKind::Success);
            return;
        }
        let ready = self.router.state(&exit.name).ready.is_some_and(|r| r.is_ok());
        match launch::launch(&rule, exit.port) {
            Ok(()) if ready => self.toast(format!("« {} » lancée par « {} »", rule.name, exit.name), ToastKind::Success),
            Ok(()) => self.toast_for(
                format!("« {} » lancée, mais la sortie « {} » n’est pas prête : ses connexions échoueront", rule.name, exit.name),
                ToastKind::Info,
                6.5,
            ),
            Err(e) => self.toast_for(e, ToastKind::Error, 6.0),
        }
    }

    pub fn remove_app(&mut self, index: usize) {
        if index < self.routing.apps.len() {
            let rule = self.routing.apps.remove(index);
            if self.commit_routing() {
                self.toast(format!("« {} » retirée", rule.name), ToastKind::Success);
            }
        }
    }

    pub fn edit_app(&mut self, index: usize) {
        let Some(rule) = self.routing.apps.get(index) else { return };
        let editor = AppEditor { index, name: rule.name.clone(), args: rule.args.clone(), proxy_flag: rule.proxy_flag, error: None };
        self.open_modal(Modal::App(Box::new(editor)));
    }

    pub fn app_editor_mut(&mut self) -> Option<&mut AppEditor> {
        self.modals.iter_mut().rev().find_map(|m| match &mut m.modal {
            Modal::App(ed) if m.closing.is_none() => Some(ed.as_mut()),
            _ => None,
        })
    }

    pub fn save_app_editor(&mut self) {
        let Some(ed) = self.app_editor_mut() else { return };
        let (index, name, args, proxy_flag) = (ed.index, ed.name.trim().to_string(), ed.args.trim().to_string(), ed.proxy_flag);
        let error = if name.is_empty() {
            Some("Le nom est requis".to_string())
        } else {
            launch::split_args(&args).err().map(|e| format::capitalize(&e))
        };
        if let Some(e) = error {
            if let Some(ed) = self.app_editor_mut() {
                ed.error = Some(e);
            }
            return;
        }
        if let Some(rule) = self.routing.apps.get_mut(index) {
            rule.name = name;
            rule.args = args;
            rule.proxy_flag = proxy_flag;
        }
        if self.commit_routing() {
            self.close_modal_where(|m| matches!(m, Modal::App(_)));
            self.toast("Application mise à jour", ToastKind::Success);
        }
    }

    /// Copie l'extension dans le dossier de données, l'affiche et copie son chemin.
    pub fn install_extension(&mut self, ctx: &egui::Context) {
        match routing::extension::install() {
            Ok(dir) => {
                ctx.copy_text(dir.to_string_lossy().into_owned());
                let _ = routing::extension::reveal(&dir);
                self.toast_for(
                    "Extension prête : son dossier est ouvert et son chemin copié. Chargez-la dans le navigateur (mode développeur).",
                    ToastKind::Success,
                    7.0,
                );
            }
            Err(e) => self.toast(e, ToastKind::Error),
        }
    }

    /// Réserve (ou non) un tunnel aux applications ; un tunnel actif est reconnecté.
    pub fn set_tunnel_apps_only(&mut self, name: &str, on: bool) {
        if let Err(e) = self.backend.set_apps_only(name, on) {
            self.toast(e, ToastKind::Error);
            return;
        }
        self.load_tunnels(None);
        let done = if on {
            format!("« {name} » est réservé aux applications routées")
        } else {
            format!("« {name} » reçoit de nouveau le trafic du système")
        };
        if !self.is_active(name) {
            self.toast(done, ToastKind::Success);
        } else if self.pending.is_some() || self.service.available == Some(false) {
            self.toast_for("Choix enregistré : reconnectez le tunnel pour l’appliquer", ToastKind::Info, 5.5);
        } else {
            self.power(name.to_string(), false, Some(done));
        }
    }

    /// Cibles possibles d'une sortie.
    pub(super) fn target_choices(&self, current: Option<&Target>) -> Vec<TargetChoice> {
        let mut choices: Vec<TargetChoice> = self
            .tunnels
            .iter()
            .filter(|t| t.error.is_none())
            .map(|t| {
                let full = t.summary.as_ref().is_some_and(|s| s.full_tunnel);
                let hint = if t.apps_only {
                    "Tunnel réservé aux applications"
                } else if full {
                    "Tunnel complet : le système y passe aussi"
                } else {
                    "Tunnel partiel : seulement ses réseaux"
                };
                TargetChoice { target: Target::Tunnel(t.name.clone()), label: format!("Tunnel « {} »", t.name), hint: hint.into() }
            })
            .collect();
        if let Some(Ok(list)) = &self.interfaces {
            choices.extend(list.iter().map(|i| TargetChoice {
                target: Target::Interface(i.name.clone()),
                label: format!("Interface « {} »", i.name),
                hint: if i.description.is_empty() { "Interface réseau du système".into() } else { i.description.clone() },
            }));
        }
        if let Some(cur) = current.filter(|c| !choices.iter().any(|x| &x.target == *c)) {
            choices.push(TargetChoice { target: cur.clone(), label: format!("{} (indisponible)", cur.label()), hint: "Introuvable pour le moment".into() });
        }
        choices
    }

    /// Liste déroulante de la cible d'une sortie ; renvoie la cible choisie.
    pub fn target_dropdown(&mut self, ui: &mut Ui, id: Id, current: Option<&Target>, accent: Accent) -> Option<Target> {
        let choices = self.target_choices(current);
        let selected = current.and_then(|c| choices.iter().position(|x| &x.target == c));
        let items: Vec<widgets::DropOption> = choices
            .iter()
            .enumerate()
            .map(|(i, c)| widgets::DropOption { label: &c.label, hint: &c.hint, selected: Some(i) == selected })
            .collect();
        let note = match &self.interfaces {
            _ if self.loading_interfaces => Some("Recherche des interfaces…".to_string()),
            Some(Err(e)) => Some(format::capitalize(e)),
            _ if choices.is_empty() => Some("Aucun tunnel ni interface disponible".to_string()),
            _ => None,
        };
        let text = selected.map(|i| choices[i].label.clone()).unwrap_or_else(|| "Choisir…".into());
        let icon = if matches!(current, Some(Target::Interface(_))) { Icon::Network } else { Icon::Globe };
        let (resp, picked) = widgets::chip_dropdown(ui, id, icon, &text, &items, note.as_deref(), 300.0, accent);
        if resp.clicked() {
            self.refresh_interfaces();
        }
        picked.map(|i| choices[i].target.clone())
    }

    /// État affiché d'une sortie : humeur, titre et explication.
    pub fn exit_summary(&self, exit: &Exit, state: &ExitState) -> (ExitMood, String, String) {
        if let Some(e) = &state.listen_error {
            return (ExitMood::Error, "Port indisponible".into(), format!("{} : choisissez un autre port.", format::capitalize(e)));
        }
        match &state.ready {
            Some(Ok(device)) => {
                let via = match &exit.target {
                    Target::Tunnel(t) if self.tunnels.iter().any(|x| &x.name == t && !x.apps_only && x.summary.as_ref().is_some_and(|s| !s.full_tunnel)) => {
                        format!("Connexions liées au tunnel « {t} » ({device}) : seuls ses réseaux sont joignables.")
                    }
                    Target::Tunnel(t) => format!("Les applications de cette sortie passent par le tunnel « {t} » ({device})."),
                    Target::Interface(i) => format!("Les applications de cette sortie passent par « {i} », hors de tout tunnel."),
                };
                (ExitMood::Ready, "Prête".into(), via)
            }
            Some(Err(e)) => (
                ExitMood::Waiting,
                "En attente".into(),
                format!("{} : les connexions sont refusées, aucune ne part par une autre interface.", format::capitalize(e)),
            ),
            None => (ExitMood::Waiting, "Démarrage…".into(), String::new()),
        }
    }

    /// Puce de l'en-tête d'un tunnel : trafic du système ou applications seulement.
    pub fn apps_only_chip(&mut self, ui: &mut Ui, t: &crate::backend::TunnelEntry, accent: Accent) {
        let options = [
            ("Système et applications", "Le tunnel pose ses routes, comme d’habitude"),
            ("Applications uniquement", "Aucune route système : seules les sorties l’utilisent"),
        ];
        let selected = usize::from(t.apps_only);
        let items: Vec<widgets::DropOption> = options
            .iter()
            .enumerate()
            .map(|(i, (label, hint))| widgets::DropOption { label, hint, selected: i == selected })
            .collect();
        let id = Id::new(format!("apps-only-{}", t.name));
        let (resp, picked) = widgets::chip_dropdown(ui, id, Icon::Split, options[selected].0, &items, None, 300.0, accent);
        resp.on_hover_text("Trafic acheminé par ce tunnel");
        if let Some(i) = picked {
            if (i == 1) != t.apps_only {
                self.set_tunnel_apps_only(&t.name, i == 1);
            }
        }
    }

    // ---------- Onglets ----------

    /// Sélecteur d'onglet, centré dans la barre de titre.
    pub fn tab_switch(&mut self, ui: &mut Ui, bar: Rect, accent: Accent) {
        let tabs = [(Tab::Tunnels, "Tunnels"), (Tab::Applications, "Applications")];
        let item_w = 124.0;
        let rect = Rect::from_center_size(bar.center(), Vec2::new(item_w * 2.0 + 6.0, 30.0));
        ui.painter().add(RectShape::new(rect, cr(15.0), theme::SURFACE, Stroke::new(1.0, theme::BORDER), StrokeKind::Inside));
        let index = if self.tab == Tab::Tunnels { 0.0 } else { 1.0 };
        let pos = ui.ctx().animate_value_with_time(Id::new("tab-pill"), index, 0.25);
        let pill = Rect::from_min_size(Pos2::new(rect.left() + 3.0 + item_w * pos, rect.top() + 3.0), Vec2::new(item_w, rect.height() - 6.0));
        let brush = paint::linear(pill, 135.0, vec![(0.0, theme::fade(accent.a1, 0.55)), (1.0, theme::fade(accent.a2, 0.45))]);
        ui.painter().add(paint::gradient_rect(ui.ctx(), pill, 12.0, &brush));
        for (i, (tab, label)) in tabs.into_iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(rect.left() + 3.0 + item_w * i as f32, pill.top()), pill.size());
            let shortcut = if cfg!(target_os = "macos") { format!("⌘{}", i + 1) } else { format!("Ctrl+{}", i + 1) };
            let resp = ui
                .interact(r, Id::new(("tab", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(format!("{label} ({shortcut})"));
            let hover = widgets::hover_anim(ui, resp.id, resp.hovered());
            let active = self.tab == tab;
            let color = if active { Color32::WHITE } else { theme::lerp(theme::TEXT_2, theme::TEXT, hover) };
            let g = ui.painter().layout_job(theme::job(label, 13.0, if active { Weight::Semibold } else { Weight::Regular }, color));
            ui.painter().galley(r.center() - g.size() / 2.0, g, color);
            if resp.clicked() {
                self.set_tab(tab);
            }
        }
    }

    // ---------- Barre latérale : sorties ----------

    pub fn exit_list(&mut self, ui: &mut Ui, rect: Rect, accent: Accent) {
        let q = self.filter.to_lowercase();
        let items: Vec<String> = self
            .routing
            .exits
            .iter()
            .filter(|e| e.name.to_lowercase().contains(&q))
            .map(|e| e.name.clone())
            .collect();
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        if items.is_empty() {
            let text = if self.routing.exits.is_empty() { "Aucune sortie pour le moment" } else { "Aucun résultat" };
            let galley = child.painter().layout_job(theme::job(text, 13.0, Weight::Regular, theme::MUTED));
            child.painter().galley(Pos2::new(rect.center().x - galley.size().x / 2.0, rect.top() + 30.0), galley, theme::MUTED);
            return;
        }
        let now = self.now;
        for (i, name) in items.iter().enumerate() {
            self.list_appear.entry(format!("sortie:{name}")).or_insert(now + i as f64 * 0.035);
        }
        egui::ScrollArea::vertical().id_salt("exit-list").auto_shrink([false, false]).show(&mut child, |ui| {
            ui.add_space(2.0);
            for name in &items {
                self.exit_item(ui, name, accent);
                ui.add_space(6.0);
            }
        });
    }

    fn exit_item(&mut self, ui: &mut Ui, name: &str, accent: Accent) {
        let Some(exit) = self.routing.exit(name).cloned() else { return };
        let width = ui.available_width() - 4.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width + 2.0, 62.0), Sense::click());
        let rect = Rect::from_min_size(rect.min + Vec2::new(2.0, 0.0), Vec2::new(width, 62.0));
        let appear = self.list_appear.get(&format!("sortie:{name}")).copied().unwrap_or(0.0);
        let p = paint::ease_out(((self.now - appear) / 0.45).clamp(0.0, 1.0) as f32);
        let hover = widgets::hover_anim(ui, resp.id, resp.hovered());
        let rect = rect.translate(Vec2::new(-12.0 * (1.0 - p) + 2.0 * paint::spring(hover), 0.0));
        let painter = ui.painter().clone().with_opacity(p);

        if self.selected_exit.as_deref() == Some(name) {
            painter.add(RectShape::new(rect, cr(14.0), theme::SURFACE_2, Stroke::new(1.0, theme::BORDER_STRONG), StrokeKind::Inside));
            let bar = Rect::from_min_max(Pos2::new(rect.left() - 2.0, rect.top() + 14.0), Pos2::new(rect.left() + 1.0, rect.bottom() - 14.0));
            painter.add(paint::shadow(bar, 1.5, Vec2::ZERO, 12.0, 0.0, theme::fade(accent.a1, 0.9)));
            let brush = paint::linear(bar, 180.0, vec![(0.0, accent.a1), (1.0, accent.a2)]);
            painter.add(paint::gradient_rect(ui.ctx(), bar, 1.5, &brush));
        } else if hover > 0.0 {
            painter.rect_filled(rect, cr(14.0), theme::fade(theme::SURFACE, hover));
        }

        // Pastille : icône du type de cible.
        let avatar = Rect::from_min_size(rect.min + Vec2::new(12.0, 12.0), Vec2::splat(38.0));
        let h = format::hue(name);
        let brush = paint::linear(avatar, 135.0, vec![(0.0, theme::hsl(h, 0.7, 0.55, 0.9)), (1.0, theme::hsl(h + 50.0, 0.8, 0.5, 0.9))]);
        painter.add(paint::gradient_rect(ui.ctx(), avatar, 11.0, &brush));
        painter.add(paint::top_highlight(avatar, 6.0, theme::white_alpha(0.25)));
        let icon = if matches!(exit.target, Target::Interface(_)) { Icon::Network } else { Icon::Globe };
        icons::paint_centered(ui, icon, avatar.center(), 18.0, theme::fade(Color32::WHITE, p));

        let state = self.router.state(name);
        let (mood, _, _) = self.exit_summary(&exit, &state);
        let apps = self.routing.apps.iter().filter(|a| a.exit == name).count();
        let sub = match mood {
            ExitMood::Ready => format!("{} · {apps} app{}", exit.target.kind(), if apps > 1 { "s" } else { "" }),
            ExitMood::Waiting => format!("En attente · {}", exit.target.kind().to_lowercase()),
            ExitMood::Error => "Port indisponible".into(),
        };
        let sub_color = match mood {
            ExitMood::Ready => theme::TEAL,
            ExitMood::Waiting => theme::MUTED,
            ExitMood::Error => theme::ROSE,
        };
        let text_left = avatar.right() + 12.0;
        let text_w = rect.right() - 12.0 - 9.0 - 12.0 - text_left;
        let mut name_job = theme::job(name, 14.0, Weight::Semibold, theme::TEXT);
        name_job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
        let mut sub_job = theme::job(sub, 12.0, Weight::Regular, sub_color);
        sub_job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
        let ng = painter.layout_job(name_job);
        let sg = painter.layout_job(sub_job);
        let top = rect.center().y - (ng.size().y + 2.0 + sg.size().y) / 2.0;
        painter.galley(Pos2::new(text_left, top), ng.clone(), theme::TEXT);
        painter.galley(Pos2::new(text_left, top + ng.size().y + 2.0), sg, sub_color);

        let dot = Pos2::new(rect.right() - 12.0 - 4.5, rect.center().y);
        let color = match mood {
            ExitMood::Ready => theme::GREEN,
            ExitMood::Waiting => theme::AMBER,
            ExitMood::Error => theme::ROSE,
        };
        if mood == ExitMood::Ready {
            painter.add(paint::soft_disc(dot, 4.5, 10.0, theme::fade(color, 0.8), true));
        }
        painter.circle_filled(dot, 4.5, color);

        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.select_exit(name);
        }
    }

    // ---------- Zone principale ----------

    pub fn routing_view(&mut self, ui: &mut Ui, width: f32, height: f32, accent: Accent) {
        if self.routing.apps.iter().any(|a| !self.app_icons.contains_key(&a.program)) {
            self.request_icons(self.routing.apps.iter().map(|a| a.program.clone()).collect());
        }
        if self.current_exit().is_none() {
            if let Some(first) = self.routing.exits.first().map(|e| e.name.clone()) {
                self.selected_exit = Some(first);
            } else {
                self.routing_empty(ui, width, height, accent);
                return;
            }
        }
        let Some(exit) = self.current_exit().cloned() else { return };
        let p = paint::ease_out(((self.now - self.view_since) / 0.5).clamp(0.0, 1.0) as f32);
        ui.set_opacity(p);
        ui.add_space(10.0 * (1.0 - p));
        let state = self.router.state(&exit.name);
        let (mood, label, sub) = self.exit_summary(&exit, &state);

        // En-tête : nom, puces (cible, port, état) et actions.
        let hero_h = 18.0 + 4.0 + 40.0 + 10.0 + 26.0;
        let (hero, _) = ui.allocate_exact_size(Vec2::new(width, hero_h), Sense::hover());
        let eyebrow = ui.painter().layout_job(theme::caps("Sortie réseau", 12.0, 1.8, theme::MUTED));
        ui.painter().galley(hero.min, eyebrow.clone(), theme::MUTED);
        let mut name_job = theme::job(exit.name.clone(), 32.0, Weight::Bold, theme::TEXT);
        name_job.sections[0].format.extra_letter_spacing = -0.6;
        let name = ui.painter().layout_job(name_job);
        let name_y = hero.top() + eyebrow.size().y + 4.0;
        ui.painter().galley(Pos2::new(hero.left(), name_y), name.clone(), theme::TEXT);
        let chips_rect = Rect::from_min_size(Pos2::new(hero.left(), name_y + name.size().y + 10.0), Vec2::new(width - 120.0, 26.0));
        let mut chips = ui.new_child(UiBuilder::new().max_rect(chips_rect).layout(Layout::left_to_right(Align::Center)));
        chips.spacing_mut().item_spacing.x = 8.0;
        let id = Id::new(format!("exit-target-{}", exit.name));
        if let Some(target) = self.target_dropdown(&mut chips, id, Some(&exit.target), accent) {
            if target != exit.target {
                self.set_exit_target(&exit.name, target);
            }
        }
        widgets::chip(&mut chips, Icon::Server, &format!("127.0.0.1:{}", exit.port), ChipKind::Normal, accent)
            .on_hover_text("Adresse du proxy local de la sortie (SOCKS5 et HTTP)");
        match mood {
            ExitMood::Ready => widgets::chip(&mut chips, Icon::Check, "Prête", ChipKind::Accent, accent),
            ExitMood::Waiting => widgets::chip(&mut chips, Icon::Info, "En attente", ChipKind::Warn, accent),
            ExitMood::Error => widgets::chip(&mut chips, Icon::Warn, "Port indisponible", ChipKind::Warn, accent),
        };
        let actions_rect = Rect::from_min_max(Pos2::new(hero.right() - 88.0, hero.bottom() - 40.0), hero.max);
        let mut actions = ui.new_child(UiBuilder::new().max_rect(actions_rect).layout(Layout::left_to_right(Align::Center)));
        actions.spacing_mut().item_spacing.x = 8.0;
        if widgets::icon_button(&mut actions, Icon::Edit, false, false, "Modifier").clicked() {
            self.edit_exit();
        }
        if widgets::icon_button(&mut actions, Icon::Trash, false, true, "Supprimer").clicked() {
            self.ask_delete_exit();
        }
        ui.add_space(18.0);

        self.exit_state_card(ui, width, &exit, &state, (mood, &label, &sub), accent);
        ui.add_space(16.0);
        self.apps_card(ui, width, &exit, accent);
        ui.add_space(16.0);
        self.browser_card(ui, width, &exit, accent);
        ui.add_space(16.0);
        self.manual_card(ui, width, &exit);
    }

    fn exit_state_card(&mut self, ui: &mut Ui, width: f32, exit: &Exit, state: &ExitState, summary: (ExitMood, &str, &str), accent: Accent) {
        let (mood, label, sub) = summary;
        // Tunnel cible déconnecté : bouton pour le connecter.
        let connect = match &exit.target {
            Target::Tunnel(t) if mood == ExitMood::Waiting && self.tunnels.iter().any(|x| &x.name == t) && !self.is_active(t) => Some(t.clone()),
            _ => None,
        };
        let quick_w = 200.0;
        let text_w = width - 30.0 - 64.0 - 20.0 - quick_w - 56.0;
        let mut sub_job = theme::job(sub, 14.0, Weight::Regular, if mood == ExitMood::Ready { theme::TEXT_2 } else { theme::WARN_TEXT });
        sub_job.sections[0].format.line_height = Some(21.0);
        sub_job.wrap.max_width = text_w.max(160.0);
        let sg = ui.painter().layout_job(sub_job);
        let lg = ui.painter().layout_job(theme::job(label, 24.0, Weight::Bold, theme::TEXT));
        let failure = state.last_failure.clone().filter(|_| mood == ExitMood::Ready);
        let fg = failure.map(|f| {
            let mut j = theme::job(format!("Dernier échec : {f}"), 12.0, Weight::Regular, theme::MUTED);
            j.wrap = egui::text::TextWrapping::truncate_at_width(text_w.max(160.0));
            ui.painter().layout_job(j)
        });
        let block = lg.size().y + 4.0 + sg.size().y + fg.as_ref().map_or(0.0, |g| 6.0 + g.size().y) + if connect.is_some() { 12.0 + 32.0 } else { 0.0 };
        let height = (block + 52.0).max(140.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let ctx = ui.ctx().clone();
        ui.painter().extend(paint::glass(&ctx, rect, 18.0));
        let glow = paint::radial(Pos2::new(rect.left(), rect.center().y), Vec2::new(500.0, 200.0), vec![(0.0, theme::fade(accent.a1, 0.2)), (0.7, Color32::TRANSPARENT)]);
        ui.painter().add(paint::gradient_rect(&ctx, rect.shrink(1.0), 17.0, &glow));

        let (bg, fg_color, icon) = match mood {
            ExitMood::Ready => (theme::rgba(16, 185, 129, 0.16), theme::GREEN, Icon::Check),
            ExitMood::Waiting => (theme::rgba(245, 158, 11, 0.14), theme::AMBER, Icon::Info),
            ExitMood::Error => (theme::rgba(244, 63, 94, 0.14), theme::ROSE, Icon::Warn),
        };
        let disc = Rect::from_center_size(Pos2::new(rect.left() + 30.0 + 32.0, rect.center().y), Vec2::splat(64.0));
        ui.painter().rect_filled(disc, cr(20.0), bg);
        if mood == ExitMood::Ready {
            ui.painter().add(paint::soft_disc(disc.center(), 14.0, 22.0, theme::fade(fg_color, 0.35), true));
        }
        icons::paint_centered(ui, icon, disc.center(), 28.0, fg_color);

        let x = disc.right() + 20.0;
        let mut y = rect.center().y - block / 2.0;
        ui.painter().galley(Pos2::new(x, y), lg.clone(), theme::TEXT);
        y += lg.size().y + 4.0;
        ui.painter().galley(Pos2::new(x, y), sg.clone(), theme::TEXT_2);
        y += sg.size().y;
        if let Some(g) = fg {
            y += 6.0;
            let h = g.size().y;
            ui.painter().galley(Pos2::new(x, y), g, theme::MUTED);
            y += h;
        }
        if let Some(tunnel) = connect {
            let r = Rect::from_min_size(Pos2::new(x, y + 12.0), Vec2::new(220.0, 32.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(r));
            let enabled = self.pending.is_none() && self.service.available != Some(false);
            if Button::new(&format!("Connecter « {tunnel} »")).icon(Icon::Power).kind(Kind::Primary).size(Size::Small).enabled(enabled).show(&mut child, accent).clicked() {
                self.select(&tunnel);
                self.toggle_power();
            }
        }

        // Compteurs
        let left = rect.right() - 30.0 - quick_w;
        ui.painter().vline(left, (rect.top() + 24.0)..=(rect.bottom() - 24.0), Stroke::new(1.0, theme::BORDER));
        let rows = [
            ("Connexions", state.active.to_string()),
            ("Reçu", format::bytes(state.rx as f64)),
            ("Envoyé", format::bytes(state.tx as f64)),
        ];
        let mut y = rect.center().y - (3.0 * 34.0 + 2.0 * 6.0) / 2.0;
        for (k, v) in rows {
            super::view::quick_item(ui, Pos2::new(left + 24.0, y), quick_w - 24.0, k, &v, false);
            y += 34.0 + 6.0;
        }
    }

    fn apps_card(&mut self, ui: &mut Ui, width: f32, exit: &Exit, accent: Accent) {
        let start = ui.cursor().min;
        let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(start, Vec2::new(width, 10_000.0))));
        let indices: Vec<usize> = self.routing.apps.iter().enumerate().filter(|(_, a)| a.exit == exit.name).map(|(i, _)| i).collect();
        let mut launch = None;
        let mut edit = None;
        let mut remove = None;
        let mut pick = false;
        let mut quick: Option<Vec<AppRule>> = None;
        let browsers = self.browsers.clone().unwrap_or_default();
        let (rect, _) = widgets::glass_card(&mut child, Vec2::new(20.0, 18.0), 18.0, |ui| {
            card_title(ui, "Applications");
            if indices.is_empty() {
                let mut job = theme::job(
                    "Aucune application. Ajoutez un programme, ou un profil de navigateur détecté : Cryptonaute le lancera à travers cette sortie.",
                    13.0,
                    Weight::Regular,
                    theme::TEXT_2,
                );
                job.wrap.max_width = ui.available_width();
                widgets::text(ui, job);
                ui.add_space(14.0);
            }
            for &i in &indices {
                let rule = &self.routing.apps[i];
                let row_w = ui.available_width();
                let (r, _) = ui.allocate_exact_size(Vec2::new(row_w, 52.0), Sense::hover());
                ui.painter().add(RectShape::new(r, cr(12.0), theme::SURFACE, Stroke::new(1.0, theme::BORDER), StrokeKind::Inside));
                let avatar = Rect::from_min_size(r.min + Vec2::new(10.0, 9.0), Vec2::splat(34.0));
                app_avatar(ui, self.app_icons.get(&rule.program).cloned().flatten(), avatar, &rule.name, &rule.program);
                let buttons_w = 96.0 + 8.0 + 32.0 + 6.0 + 32.0 + 10.0;
                let text_w = r.width() - 10.0 - 34.0 - 12.0 - buttons_w - 8.0;
                let mut nj = theme::job(rule.name.clone(), 14.0, Weight::Semibold, theme::TEXT);
                nj.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
                let file = std::path::Path::new(&rule.program).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let detail = if rule.args.is_empty() { file } else { format!("{file} {}", rule.args) };
                let mut dj = egui::text::LayoutJob::single_section(detail, theme::mono(11.5, theme::MUTED));
                let program = rule.program.clone();
                dj.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
                let ng = ui.painter().layout_job(nj);
                let dg = ui.painter().layout_job(dj);
                let top = r.center().y - (ng.size().y + 2.0 + dg.size().y) / 2.0;
                ui.painter().galley(Pos2::new(avatar.right() + 12.0, top), ng.clone(), theme::TEXT);
                ui.painter().galley(Pos2::new(avatar.right() + 12.0, top + ng.size().y + 2.0), dg, theme::MUTED);
                ui.interact(Rect::from_min_size(Pos2::new(avatar.right() + 12.0, r.top()), Vec2::new(text_w, r.height())), Id::new(("app-row", i)), Sense::hover())
                    .on_hover_text(program);
                let br = Rect::from_min_max(Pos2::new(r.right() - buttons_w, r.top()), Pos2::new(r.right() - 10.0, r.bottom()));
                let mut row = ui.new_child(UiBuilder::new().max_rect(br).layout(Layout::left_to_right(Align::Center)));
                row.spacing_mut().item_spacing.x = 6.0;
                let tip = if rule.proxy_flag {
                    "Lancer à travers la sortie (proxy du navigateur ou de l’application)"
                } else {
                    "Lancer à travers la sortie (variables HTTP_PROXY, ALL_PROXY…)"
                };
                if Button::new("Lancer").icon(Icon::Power).kind(Kind::Primary).size(Size::Small).width(96.0).show(&mut row, accent).on_hover_text(tip).clicked() {
                    launch = Some(i);
                }
                row.add_space(2.0);
                if widgets::icon_button(&mut row, Icon::Edit, true, false, "Modifier").clicked() {
                    edit = Some(i);
                }
                if widgets::icon_button(&mut row, Icon::Trash, true, true, "Retirer").clicked() {
                    remove = Some(i);
                }
                ui.add_space(8.0);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if Button::new("Ajouter une application…").icon(Icon::Plus).kind(Kind::Ghost).size(Size::Small).show(ui, accent).clicked() {
                    pick = true;
                }
                let rules: Vec<AppRule> = browsers.iter().flat_map(|b| launch::browser_rules(b, &exit.name)).collect();
                let items: Vec<widgets::DropOption> = rules.iter().map(|r| widgets::DropOption { label: &r.name, hint: &r.args, selected: false }).collect();
                let note = match &self.browsers {
                    None => Some("Recherche des navigateurs…"),
                    Some(b) if b.is_empty() => Some("Aucun navigateur Chromium détecté (Brave, Chrome, Edge, Vivaldi)"),
                    _ => None,
                };
                let (_, picked) = widgets::chip_dropdown(ui, Id::new("browser-rules"), Icon::Globe, "Navigateurs détectés", &items, note, 320.0, accent);
                if let Some(p) = picked {
                    quick = Some(vec![rules[p].clone()]);
                }
            });
            ui.add_space(12.0);
            let mut job = theme::job(
                "Fermez l’application avant de la lancer ici : une application déjà ouverte garde ses connexions. Un navigateur déjà lancé ouvre la nouvelle fenêtre dans son processus existant, sans changer de sortie : pour séparer les profils ou la navigation privée d’un même navigateur, utilisez l’extension ci-dessous.",
                12.0,
                Weight::Regular,
                theme::MUTED,
            );
            job.sections[0].format.line_height = Some(18.0);
            job.wrap.max_width = ui.available_width();
            widgets::text(ui, job);
        });
        ui.allocate_rect(Rect::from_min_max(start, Pos2::new(start.x + width, rect.bottom())), Sense::hover());
        if let Some(i) = launch {
            self.launch_app(i);
        }
        if let Some(i) = edit {
            self.edit_app(i);
        }
        if let Some(i) = remove {
            self.remove_app(i);
        }
        if pick {
            self.open_app_picker(&exit.name);
        }
        if let Some(rules) = quick {
            self.add_apps(rules);
        }
    }

    fn browser_card(&mut self, ui: &mut Ui, width: f32, exit: &Exit, accent: Accent) {
        let start = ui.cursor().min;
        let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(start, Vec2::new(width, 10_000.0))));
        let mut install = false;
        let (rect, _) = widgets::glass_card(&mut child, Vec2::new(20.0, 18.0), 18.0, |ui| {
            card_title(ui, "Profils et navigation privée");
            let steps = [
                "Installez l’extension : son dossier s’ouvre et son chemin est copié.".to_string(),
                "Dans le navigateur, ouvrez la page des extensions (brave://extensions, chrome://extensions…), activez le mode développeur, puis « Charger l’extension non empaquetée » et choisissez ce dossier.".into(),
                "Dans les détails de l’extension, autorisez-la en navigation privée.".into(),
                format!(
                    "Dans chaque profil, cliquez sur l’icône Cryptonaute et choisissez la sortie des fenêtres normales et celle de la navigation privée (« {} » : port {}).",
                    exit.name, exit.port
                ),
            ];
            let w = ui.available_width();
            for (i, step) in steps.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 11.0, theme::fade(accent.a1, 0.25));
                    let g = ui.painter().layout_job(theme::job((i + 1).to_string(), 12.0, Weight::Bold, theme::TEXT));
                    ui.painter().galley(r.center() - g.size() / 2.0, g, theme::TEXT);
                    ui.add_space(6.0);
                    let mut job = theme::job(step.as_str(), 13.0, Weight::Regular, theme::TEXT_2);
                    job.sections[0].format.line_height = Some(20.0);
                    job.wrap.max_width = w - 40.0;
                    widgets::text(ui, job);
                });
                ui.add_space(8.0);
            }
            ui.add_space(4.0);
            if Button::new("Installer l’extension").icon(Icon::Import).kind(Kind::Default).size(Size::Small).show(ui, accent).clicked() {
                install = true;
            }
            ui.add_space(10.0);
            let mut job = theme::job(
                "L’extension règle le proxy du profil (SOCKS5, noms résolus par la sortie) et bloque le trafic WebRTC hors du proxy. Firefox n’est pas pris en charge.",
                12.0,
                Weight::Regular,
                theme::MUTED,
            );
            job.wrap.max_width = w;
            widgets::text(ui, job);
        });
        ui.allocate_rect(Rect::from_min_max(start, Pos2::new(start.x + width, rect.bottom())), Sense::hover());
        if install {
            let ctx = ui.ctx().clone();
            self.install_extension(&ctx);
        }
    }

    fn manual_card(&mut self, ui: &mut Ui, width: f32, exit: &Exit) {
        let start = ui.cursor().min;
        let mut child = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(start, Vec2::new(width, 10_000.0))));
        let mut out = ListOut::default();
        let (rect, _) = widgets::glass_card(&mut child, Vec2::new(20.0, 18.0), 18.0, |ui| {
            card_title(ui, "Autres applications");
            let rows = [
                ("SOCKS5", Row::Copy(format!("127.0.0.1:{}", exit.port))),
                ("HTTP", Row::Copy(format!("http://127.0.0.1:{}", exit.port))),
            ];
            definition_list(ui, &rows, &mut out);
            ui.add_space(12.0);
            let mut job = theme::job(
                "Toute application qui accepte un proxy peut utiliser cette sortie : indiquez-lui l’une de ces adresses. Seul le trafic TCP est relayé.",
                12.0,
                Weight::Regular,
                theme::MUTED,
            );
            job.wrap.max_width = ui.available_width();
            widgets::text(ui, job);
        });
        ui.allocate_rect(Rect::from_min_max(start, Pos2::new(start.x + width, rect.bottom())), Sense::hover());
        if let Some(text) = out.copied {
            ui.ctx().copy_text(text);
            self.toast_for("Copié dans le presse-papiers", ToastKind::Success, 1.8);
        }
    }

    /// Aucune sortie : présentation du routage par application.
    fn routing_empty(&mut self, ui: &mut Ui, width: f32, height: f32, accent: Accent) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let time = ui.input(|i| i.time);
        let block_h = 120.0 + 22.0 + 40.0 + 8.0 + 70.0 + 22.0 + 46.0;
        let top = rect.center().y - block_h / 2.0;
        let c = Pos2::new(rect.center().x, top + 60.0);
        let bob = -5.0 * paint::ping_pong(time, 4.0);
        let tile = Rect::from_center_size(c + Vec2::new(0.0, bob), Vec2::splat(84.0));
        ui.painter().add(paint::soft_disc(tile.center(), 26.0, 30.0, theme::fade(accent.a1, 0.6), true));
        let brush = paint::linear(tile, 135.0, vec![(0.0, theme::fade(accent.a1, 0.6)), (1.0, theme::fade(accent.a2, 0.5))]);
        ui.painter().add(paint::gradient_rect(ui.ctx(), tile, 26.0, &brush));
        icons::paint_centered(ui, Icon::Network, tile.center(), 40.0, Color32::WHITE);

        let mut y = top + 120.0 + 22.0;
        let mut title = theme::job("Routage par application", 30.0, Weight::Bold, Color32::WHITE);
        title.sections[0].format.extra_letter_spacing = -0.5;
        let g = ui.painter().layout_job(title);
        let pos = Pos2::new(rect.center().x - g.size().x / 2.0, y);
        let brush = paint::linear(Rect::from_min_size(pos, g.size()), 120.0, vec![(0.0, Color32::WHITE), (0.3, Color32::WHITE), (1.0, accent.a2)]);
        paint::gradient_text(ui.painter(), pos, g.clone(), &brush);
        y += g.size().y + 8.0;

        let mut job = theme::job(
            "Une sortie fait passer les applications de votre choix par un tunnel ou une interface réseau.\nUn navigateur, un de ses profils, sa navigation privée : chacun peut avoir la sienne.",
            14.0,
            Weight::Regular,
            theme::TEXT_2,
        );
        job.sections[0].format.line_height = Some(22.0);
        job.halign = Align::Center;
        job.wrap.max_width = width.min(680.0);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(Pos2::new(rect.center().x, y), g.clone(), theme::TEXT_2);
        y += g.size().y + 22.0;

        let w = 220.0;
        let r = Rect::from_min_size(Pos2::new(rect.center().x - w / 2.0, y), Vec2::new(w, 46.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(r));
        if Button::new("Créer une sortie").icon(Icon::Plus).kind(Kind::Primary).size(Size::Large).width(w).show(&mut child, accent).clicked() {
            self.new_exit();
        }
    }
}

/// Applications ouvertes simulées (mode démo).
/// Icône d'une application, ou son initiale sur une pastille colorée.
pub(super) fn app_avatar(ui: &Ui, icon: Option<AppIcon>, rect: Rect, name: &str, program: &str) {
    if let Some(icon) = icon {
        let inner = rect.shrink(1.0);
        egui::Image::new(egui::ImageSource::Bytes { uri: icon.uri.into(), bytes: egui::load::Bytes::Shared(icon.bytes) })
            .fit_to_exact_size(inner.size())
            .paint_at(ui, inner);
        return;
    }
    let h = format::hue(program);
    ui.painter().rect_filled(rect, cr(10.0), theme::hsl(h, 0.55, 0.45, 0.55));
    let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let g = ui.painter().layout_job(theme::job(initial, 14.0, Weight::Bold, Color32::WHITE));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, Color32::WHITE);
}

fn demo_running_apps() -> Vec<routing::running::RunningApp> {
    let app = |name: &str, program: &str| routing::running::RunningApp { name: name.into(), program: program.into() };
    vec![
        app("Bloc-notes", r"C:\Windows\System32\notepad.exe"),
        app("Brave Browser", r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"),
        app("Discord", r"C:\Users\demo\AppData\Local\Discord\app-1.0.9273\Discord.exe"),
        app("Firefox", r"C:\Program Files\Mozilla Firefox\firefox.exe"),
        app("Spotify", r"C:\Users\demo\AppData\Roaming\Spotify\Spotify.exe"),
        app("Visual Studio Code", r"C:\Users\demo\AppData\Local\Programs\Microsoft VS Code\Code.exe"),
    ]
}
