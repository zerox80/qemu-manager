//! Die Oberfläche. Aufbau wie der VirtualBox-Manager: Werkzeugleiste oben, Maschinenliste links,
//! rechts die gewählte Maschine mit den Reitern Details, Snapshots und Protokoll.

use crate::actions::{self, Action, Tools};
use crate::cmdline;
use crate::config::{self, Config, ViewMode, pretty_path};
use crate::discovery;
use crate::model::*;
use crate::preview;
use crate::scanner::{self, Shared};
use crate::theme::*;
use egui::{Align, Align2, Color32, CornerRadius, Key, Layout, Margin, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, pos2, vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

struct Preview {
    thumb: Option<TextureHandle>,
    full: Option<TextureHandle>,
    size: [usize; 2],
    blank: bool,
    at: Instant,
    status: Option<String>,
    error: Option<String>,
}

struct LogEntry {
    at: chrono::DateTime<chrono::Local>,
    vm: String,
    label: String,
    ok: bool,
    output: String,
    done: bool,
}

/// Kurze Meldung in der Statusleiste (statt aufpoppender Hinweise).
struct Note {
    text: String,
    error: bool,
    at: Instant,
}

struct Confirm {
    vm: Vm,
    action: Action,
    title: String,
    body: String,
    danger: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Details,
    Snapshots,
    Log,
}

pub struct ShotPlan {
    pub path: PathBuf,
    pub delay: f32,
    pub quit: bool,
    pub select: Option<String>,
    pub view: Option<ViewMode>,
    /// Inhalt des Reiters vor dem Bildschirmfoto so weit nach unten rollen
    pub scroll: f32,
    pub tab: Option<Tab>,
    /// Einstellungsdialog für das Bildschirmfoto öffnen
    pub settings: bool,
    pub requested: bool,
    pub done: Arc<AtomicBool>,
}

pub struct App {
    cfg: Config,
    shared: Arc<Shared>,
    preview_ctrl: Arc<Mutex<preview::Control>>,
    preview_rx: Receiver<preview::Frame>,
    action_tx: Sender<actions::Event>,
    action_rx: Receiver<actions::Event>,
    tools: Tools,

    vms: Vec<Vm>,
    disks: HashMap<PathBuf, DiskInfo>,
    loaded: bool,

    selected: Option<String>,
    tab: Tab,
    filter: String,
    previews: HashMap<String, Preview>,
    busy: HashMap<String, (String, Instant)>,
    log: Vec<LogEntry>,
    note: Option<Note>,
    confirm: Option<Confirm>,
    snap_name: String,
    snap_sel: Option<String>,
    settings: Option<Config>,
    new_dir: String,
    log_cache: HashMap<String, (Instant, Vec<String>)>,
    big_view: bool,
    focus_search: bool,
    started: Instant,
    shot: Option<ShotPlan>,
    ctx: egui::Context,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, mut cfg: Config, shot: Option<ShotPlan>) -> App {
        crate::theme::setup(&cc.egui_ctx);
        if let Some(v) = shot.as_ref().and_then(|s| s.view) {
            cfg.view = v;
        }
        let shared = Arc::new(Shared {
            result: Mutex::new(None),
            force: AtomicBool::new(false),
            cfg: RwLock::new(cfg.clone()),
        });
        scanner::spawn(shared.clone(), cc.egui_ctx.clone());
        let preview_ctrl = Arc::new(Mutex::new(preview::Control::default()));
        let (ptx, prx) = channel();
        preview::spawn(preview_ctrl.clone(), ptx, cc.egui_ctx.clone());
        let (atx, arx) = channel();
        let settings = shot.as_ref().filter(|s| s.settings).map(|_| cfg.clone());
        App {
            tools: Tools::detect(&cfg),
            cfg,
            shared,
            preview_ctrl,
            preview_rx: prx,
            action_tx: atx,
            action_rx: arx,
            vms: Vec::new(),
            disks: HashMap::new(),
            loaded: false,
            selected: None,
            tab: shot.as_ref().and_then(|s| s.tab).unwrap_or(Tab::Details),
            filter: String::new(),
            previews: HashMap::new(),
            busy: HashMap::new(),
            log: Vec::new(),
            note: None,
            confirm: None,
            snap_name: String::new(),
            snap_sel: None,
            settings,
            new_dir: String::new(),
            log_cache: HashMap::new(),
            big_view: false,
            focus_search: false,
            started: Instant::now(),
            shot,
            ctx: cc.egui_ctx.clone(),
        }
    }

    // -----------------------------------------------------------------------
    // Daten aus den Hintergrund-Threads holen

    fn pump(&mut self, ctx: &egui::Context) {
        if let Some(res) = self.shared.result.lock().unwrap().take() {
            self.vms = res.vms;
            self.disks = res.disks;
            if !self.loaded {
                self.loaded = true;
                if let Some(sel) = self.shot.as_ref().and_then(|s| s.select.clone()) {
                    let sel = sel.to_lowercase();
                    self.selected = self
                        .vms
                        .iter()
                        .find(|v| v.name.to_lowercase().contains(&sel) || v.id.to_lowercase().contains(&sel))
                        .map(|v| v.id.clone());
                }
            }
            if self.selected.as_ref().map(|s| !self.vms.iter().any(|v| &v.id == s)).unwrap_or(true) {
                self.selected = self
                    .vms
                    .iter()
                    .find(|v| v.is_running())
                    .or_else(|| self.vms.first())
                    .map(|v| v.id.clone());
            }
            // nicht mehr laufende VMs: Vorschau verwerfen
            let running: Vec<String> = self.vms.iter().filter(|v| v.proc.is_some()).map(|v| v.id.clone()).collect();
            self.previews.retain(|id, _| running.contains(id));
        }

        // Vorschauziele
        {
            let mut c = self.preview_ctrl.lock().unwrap();
            c.targets = self
                .vms
                .iter()
                .filter_map(|v| {
                    let m = v.monitor()?.clone();
                    let sel = self.selected.as_deref() == Some(v.id.as_str());
                    let (full, every_ms) = match self.cfg.view {
                        ViewMode::List if sel => (true, self.cfg.preview_ms),
                        ViewMode::Cards => (false, self.cfg.preview_ms.max(1000).min(self.cfg.thumb_ms)),
                        _ => (false, self.cfg.thumb_ms),
                    };
                    Some(preview::Target { id: v.id.clone(), monitor: m, full: full || (sel && self.big_view), every_ms })
                })
                .collect();
        }

        while let Ok(f) = self.preview_rx.try_recv() {
            let p = self.previews.entry(f.id.clone()).or_insert_with(|| Preview {
                thumb: None,
                full: None,
                size: [0, 0],
                blank: false,
                at: Instant::now(),
                status: None,
                error: None,
            });
            p.status = f.status.or(p.status.take());
            p.error = f.error;
            if let Some(img) = f.thumb {
                p.size = f.size;
                p.blank = f.blank;
                p.at = Instant::now();
                match &mut p.thumb {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => p.thumb = Some(ctx.load_texture(format!("thumb-{}", f.id), img, TextureOptions::LINEAR)),
                }
            }
            if let Some(img) = f.full {
                match &mut p.full {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => p.full = Some(ctx.load_texture(format!("full-{}", f.id), img, TextureOptions::LINEAR)),
                }
            }
        }

        while let Ok(ev) = self.action_rx.try_recv() {
            if !ev.done {
                self.busy.insert(ev.vm_id.clone(), (ev.label.clone(), Instant::now()));
                self.log.push(LogEntry {
                    at: chrono::Local::now(),
                    vm: ev.vm_name,
                    label: ev.label,
                    ok: true,
                    output: String::new(),
                    done: false,
                });
                continue;
            }
            self.busy.remove(&ev.vm_id);
            if let Some(e) = self.log.iter_mut().rev().find(|e| !e.done && e.vm == ev.vm_name && e.label == ev.label) {
                e.done = true;
                e.ok = ev.ok;
                e.output = ev.output.clone();
                e.at = chrono::Local::now();
            } else {
                self.log.push(LogEntry {
                    at: chrono::Local::now(),
                    vm: ev.vm_name.clone(),
                    label: ev.label.clone(),
                    ok: ev.ok,
                    output: ev.output.clone(),
                    done: true,
                });
            }
            let first = ev.output.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
            self.note(
                format!(
                    "{}: {} {}{}",
                    ev.vm_name,
                    ev.label,
                    if ev.ok { "erledigt" } else { "fehlgeschlagen" },
                    if first.is_empty() { String::new() } else { format!(" – {first}") }
                ),
                !ev.ok,
            );
            if ev.refresh {
                self.shared.force.store(true, Ordering::SeqCst);
                self.preview_ctrl.lock().unwrap().kick = Some(ev.vm_id.clone());
            }
            if self.log.len() > 200 {
                self.log.drain(..50);
            }
        }
    }

    fn note(&mut self, text: String, error: bool) {
        self.note = Some(Note { text, error, at: Instant::now() });
    }

    fn power(&self, vm: &Vm) -> Power {
        if vm.proc.is_none() {
            return Power::Off;
        }
        match self.previews.get(&vm.id).and_then(|p| p.status.as_deref()) {
            Some(s) if s.starts_with("paused") || s.contains("suspended") => Power::Paused,
            _ => Power::Running,
        }
    }

    fn status_style(&self, vm: &Vm) -> (&'static str, Color32) {
        match self.power(vm) {
            Power::Running => ("Läuft", RUNNING),
            Power::Paused => ("Pausiert", PAUSED),
            Power::Off => ("Ausgeschaltet", OFF),
        }
    }

    /// Statuszeile für Liste und Übersicht: „Läuft · 2 Std 5 Min“, bei laufender Aktion deren Name.
    fn status_line(&self, vm: &Vm) -> (String, Color32) {
        if let Some((label, _)) = self.busy.get(&vm.id) {
            return (format!("{label} …"), ACCENT_FG);
        }
        let (status, color) = self.status_style(vm);
        let text = match (&vm.proc, vm.kind) {
            (Some(pr), _) if self.power(vm) == Power::Running => format!("{status} · {}", fmt_dur(pr.uptime_secs)),
            (_, VmKind::LooseDisk) => "Plattenabbild".into(),
            _ => status.into(),
        };
        (text, color)
    }

    fn request(&mut self, vm: &Vm, action: Action) {
        // Rückfragen für alles, was die VM stört oder Daten verwirft
        let (title, body, danger) = match &action {
            Action::Stop => (
                "VM herunterfahren?".to_string(),
                format!(
                    "„{}“ wird sauber heruntergefahren ({}).",
                    vm.name,
                    if vm.vmctl.is_some() { "vmctl stop: per SSH, sonst ACPI" } else { "ACPI über den Monitor" }
                ),
                false,
            ),
            Action::Kill => (
                "VM ausschalten?".to_string(),
                format!(
                    "„{}“ wird sofort beendet, als würde man den Netzstecker ziehen. Nicht gespeicherte Daten im Gast gehen verloren.",
                    vm.name
                ),
                true,
            ),
            Action::SnapRestore(n) => (
                "Snapshot wiederherstellen?".to_string(),
                format!("„{}“ wird auf den Snapshot „{n}“ zurückgesetzt. Alle Änderungen seitdem gehen verloren.", vm.name),
                true,
            ),
            Action::SnapDelete(n) => (
                "Snapshot löschen?".to_string(),
                format!("Der Snapshot „{n}“ von „{}“ wird endgültig gelöscht.", vm.name),
                true,
            ),
            _ => {
                self.dispatch(vm.clone(), action);
                return;
            }
        };
        self.confirm = Some(Confirm { vm: vm.clone(), action, title, body, danger });
    }

    fn dispatch(&mut self, vm: Vm, action: Action) {
        actions::run(vm, action, self.cfg.clone(), self.tools.clone(), self.action_tx.clone(), self.ctx.clone());
    }

    fn selected_vm(&self) -> Option<Vm> {
        self.selected.as_ref().and_then(|id| self.vms.iter().find(|v| &v.id == id)).cloned()
    }

    fn select(&mut self, id: &str) {
        if self.selected.as_deref() != Some(id) {
            self.selected = Some(id.to_string());
            self.snap_sel = None;
            self.preview_ctrl.lock().unwrap().kick = Some(id.to_string());
        }
    }

    fn filtered(&self) -> Vec<Vm> {
        let f = self.filter.trim().to_lowercase();
        self.vms
            .iter()
            .filter(|v| {
                f.is_empty()
                    || v.name.to_lowercase().contains(&f)
                    || v.description.as_deref().unwrap_or("").to_lowercase().contains(&f)
                    || v.folder.as_ref().map(|p| p.display().to_string().to_lowercase().contains(&f)).unwrap_or(false)
            })
            .cloned()
            .collect()
    }

    // -----------------------------------------------------------------------
    // Werkzeugleiste

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let r = icon_button(ui, icon_menu, "Menü");
            egui::Popup::menu(&r).show(|ui| {
                ui.set_min_width(220.0);
                if ui.add(egui::Button::new("Neu einlesen").shortcut_text("F5")).clicked() {
                    self.shared.force.store(true, Ordering::SeqCst);
                }
                if ui.checkbox(&mut self.cfg.show_activity, "Aktionsprotokoll anzeigen").clicked() {
                    ui.close();
                }
                if ui.button("Einstellungen …").clicked() {
                    self.settings = Some(self.cfg.clone());
                }
                ui.separator();
                if ui.add(egui::Button::new("Beenden").shortcut_text("Strg+Q")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });

            view_switch(ui, &mut self.cfg.view);

            let search = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Suchen").desired_width(160.0));
            if self.focus_search {
                search.request_focus();
                self.focus_search = false;
            }

            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(vm) = self.selected_vm() {
                    self.vm_actions(ui, &vm);
                }
            });
        });
    }

    fn vm_actions(&mut self, ui: &mut Ui, vm: &Vm) {
        let busy = self.busy.contains_key(&vm.id);
        let power = self.power(vm);
        let off = power == Power::Off;
        let has_mon = vm.monitor().is_some();
        let running = vm.is_running();

        let can = off && vm.can_start() && !busy;
        let tip = if !off {
            "Läuft bereits"
        } else if !vm.can_start() {
            "Kein vmctl, start.sh oder quickemu – diese VM lässt sich hier nicht starten"
        } else if vm.vmctl.is_some() {
            "vmctl start"
        } else if vm.start_sh.is_some() {
            "start.sh im Hintergrund"
        } else {
            "quickemu --vm"
        };
        let b = if can { suggested_button("Starten", ACCENT) } else { egui::Button::new("Starten") };
        if with_tip(ui.add_enabled(can, b), tip).clicked() {
            self.request(vm, Action::Start);
        }
        let tip = if vm.vmctl.is_some() { "vmctl stop: per SSH, sonst ACPI" } else { "ACPI-Signal über den Monitor" };
        if with_tip(ui.add_enabled(!off && !busy && (vm.vmctl.is_some() || has_mon), egui::Button::new("Herunterfahren")), tip).clicked() {
            self.request(vm, Action::Stop);
        }
        let tip = if vm.vmctl.is_some() { "vmctl kill: sofort, ohne Herunterfahren" } else { "Monitor quit: sofort, ohne Herunterfahren" };
        if with_tip(ui.add_enabled(!off && !busy, egui::Button::new("Ausschalten")), tip).clicked() {
            self.request(vm, Action::Kill);
        }
        if power == Power::Paused {
            if ui.add_enabled(has_mon && !busy, egui::Button::new("Fortsetzen")).clicked() {
                self.request(vm, Action::Resume);
            }
        } else if with_tip(ui.add_enabled(!off && has_mon && !busy, egui::Button::new("Pause")), "VM anhalten (Monitor: stop)").clicked() {
            self.request(vm, Action::Pause);
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        if let Some(p) = vm.port_for(3389) {
            let tip = if self.tools.xfreerdp.is_none() {
                "xfreerdp ist nicht installiert".to_string()
            } else if !running {
                "VM ist ausgeschaltet".into()
            } else {
                format!("xfreerdp mit {}", p.host())
            };
            if with_tip(ui.add_enabled(running && self.tools.xfreerdp.is_some(), egui::Button::new("RDP")), &tip).clicked() {
                self.request(vm, Action::Rdp);
            }
        }
        if vm.port_for(22).is_some() || vm.vmctl.is_some() {
            let tip = match &self.tools.terminal {
                None => "Kein Terminal gefunden".to_string(),
                Some(_) if !running => "VM ist ausgeschaltet".into(),
                Some(t) => format!("{} mit {}", t[0], if vm.vmctl.is_some() { "vmctl ssh" } else { "ssh" }),
            };
            if with_tip(ui.add_enabled(running && self.tools.terminal.is_some(), egui::Button::new("SSH")), &tip).clicked() {
                self.request(vm, Action::Ssh);
            }
        }
        let r = icon_button(ui, icon_more, "Weitere Aktionen");
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(220.0);
            if ui.add_enabled(running && has_mon, egui::Button::new("Strg+Alt+Entf senden")).clicked() {
                self.request(vm, Action::CtrlAltDel);
            }
            if ui.add_enabled(vm.folder.is_some(), egui::Button::new("Ordner öffnen")).clicked() {
                self.dispatch(vm.clone(), Action::OpenFolder);
            }
            if ui.add_enabled(running && self.previews.contains_key(&vm.id), egui::Button::new("Vorschau groß anzeigen")).clicked() {
                self.big_view = true;
            }
        });
        if let Some((label, since)) = self.busy.get(&vm.id) {
            ui.add_space(6.0);
            ui.add(egui::Spinner::new().size(14.0).color(DIM));
            ui.label(rich(format!("{label} … {} s", since.elapsed().as_secs()), 13.0, DIM, 400.0));
        }
    }

    // -----------------------------------------------------------------------
    // Liste links

    fn vm_list(&mut self, ui: &mut Ui) {
        let vms = self.filtered();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(6.0);
            let mut last_group = 255;
            for vm in &vms {
                let g = discovery::group(vm);
                if g != last_group {
                    if last_group != 255 {
                        ui.add_space(10.0);
                    }
                    last_group = g;
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.label(rich(group_title(g), 12.5, DIM, 600.0));
                    });
                    ui.add_space(2.0);
                }
                if self.vm_row(ui, vm).clicked() {
                    self.select(&vm.id);
                }
            }
            if vms.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    if !self.loaded {
                        ui.add(egui::Spinner::new().size(18.0).color(DIM));
                        ui.label(rich("Suche Maschinen …", 13.5, DIM, 400.0));
                    } else if !self.filter.is_empty() {
                        ui.label(rich("Keine Treffer", 13.5, DIM, 400.0));
                    } else {
                        ui.label(rich("Keine Maschinen gefunden", 13.5, DIM, 400.0));
                        ui.label(rich("Suchordner in den Einstellungen prüfen", 12.5, FAINT, 400.0));
                    }
                });
            }
            ui.add_space(6.0);
        });
    }

    fn vm_row(&self, ui: &mut Ui, vm: &Vm) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
        let sel = self.selected.as_deref() == Some(vm.id.as_str());
        let row = rect.shrink2(vec2(6.0, 0.0));
        let p = ui.painter();
        if sel {
            p.rect_filled(row, CornerRadius::same(6), row_selected());
        } else if resp.hovered() {
            p.rect_filled(row, CornerRadius::same(6), row_hover());
        }
        let th = Rect::from_min_size(pos2(row.left() + 8.0, row.center().y - 18.0), vec2(58.0, 36.0));
        self.paint_thumb(ui, th, vm, false);
        let x = th.right() + 10.0;
        let clip = Rect::from_min_max(pos2(x, row.top()), pos2(row.right() - 6.0, row.bottom()));
        let pc = p.with_clip_rect(clip);
        pc.galley(pos2(x, row.top() + 7.0), galley(ui, &vm.name, 14.0, TEXT, 500.0), TEXT);
        let (text, color) = self.status_line(vm);
        dot(&pc, pos2(x + 4.0, row.top() + 35.0), color);
        pc.galley(pos2(x + 13.0, row.top() + 27.0), galley(ui, &text, 12.5, DIM, 400.0), DIM);
        resp
    }

    /// Vorschaubild oder leere Fläche in `r` malen.
    fn paint_thumb(&self, ui: &Ui, r: Rect, vm: &Vm, caption: bool) {
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same(3), VIEW);
        let prev = self.previews.get(&vm.id).filter(|_| vm.is_running());
        if let Some((t, pv)) = prev.and_then(|pv| pv.thumb.as_ref().map(|t| (t, pv))) {
            let img = fit_rect(r, pv.size);
            egui::Image::new((t.id(), img.size())).paint_at(ui, img);
            if self.power(vm) == Power::Paused {
                p.rect_filled(r, CornerRadius::same(3), Color32::from_black_alpha(150));
                if caption {
                    centered_text(ui, r, "Pausiert", 13.0, DIM);
                }
            } else if pv.blank && caption {
                centered_text(ui, r, "Bildschirm aus", 13.0, FAINT);
            }
        } else if caption {
            let msg = match vm.kind {
                VmKind::LooseDisk => "Plattenabbild",
                _ if vm.is_running() && vm.monitor().is_none() => "Keine Vorschau",
                _ if vm.is_running() => "",
                _ => "Ausgeschaltet",
            };
            centered_text(ui, r, msg, 13.0, FAINT);
        }
        p.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, SEP), StrokeKind::Inside);
    }

    // -----------------------------------------------------------------------
    // Rechte Seite: Kopf, Reiter, Inhalt

    fn details(&mut self, ui: &mut Ui) {
        let Some(vm) = self.selected_vm() else {
            ui.centered_and_justified(|ui| {
                if self.loaded {
                    ui.label(rich("Keine Maschine ausgewählt", 15.0, FAINT, 400.0));
                } else {
                    ui.add(egui::Spinner::new().size(22.0).color(DIM));
                }
            });
            return;
        };

        ui.horizontal(|ui| {
            ui.label(rich(&vm.name, 19.0, TEXT, 700.0));
            ui.add_space(8.0);
            let (text, color) = self.status_line(&vm);
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
            dot(ui.painter(), r.center(), color);
            ui.label(rich(text, 13.5, DIM, 400.0));
        });
        if let Some(d) = &vm.description {
            ui.add(egui::Label::new(rich(d, 13.5, DIM, 400.0)).truncate());
        }
        ui.add_space(6.0);
        self.tab_bar(ui, &vm);
        ui.add_space(12.0);

        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("tab", self.tab as u8));
        if let Some(s) = self.shot.as_ref().filter(|s| s.scroll > 0.0) {
            sa = sa.vertical_scroll_offset(s.scroll);
        }
        sa.show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 8.0);
            match self.tab {
                Tab::Details => self.tab_details(ui, &vm),
                Tab::Snapshots => self.tab_snapshots(ui, &vm),
                Tab::Log => self.tab_log(ui, &vm),
            }
            ui.add_space(12.0);
        });
    }

    fn tab_bar(&mut self, ui: &mut Ui, vm: &Vm) {
        let snaps = vm.disks.first().and_then(|d| self.disks.get(&d.path)).map(|i| i.snapshots.len()).unwrap_or(0);
        let snap_label = if snaps > 0 { format!("Snapshots ({snaps})") } else { "Snapshots".into() };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (t, label) in [(Tab::Details, "Details".to_string()), (Tab::Snapshots, snap_label), (Tab::Log, "Protokoll".to_string())] {
                let on = self.tab == t;
                let w = galley(ui, &label, 14.0, DIM, 600.0).size().x;
                let (r, resp) = ui.allocate_exact_size(vec2(w + 22.0, 30.0), Sense::click());
                let color = if on || resp.hovered() { TEXT } else { DIM };
                let g = galley(ui, &label, 14.0, color, if on { 600.0 } else { 400.0 });
                ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0 - 1.0), g, color);
                if on {
                    let line = Rect::from_min_max(pos2(r.left() + 6.0, r.bottom() - 2.0), pos2(r.right() - 6.0, r.bottom()));
                    ui.painter().rect_filled(line, CornerRadius::same(1), ACCENT_FG);
                }
                if resp.clicked() {
                    self.tab = t;
                }
            }
        });
        ui.add_space(-ui.spacing().item_spacing.y);
        hline(ui, SEP);
    }

    // --- Reiter „Details“ ----------------------------------------------------

    fn tab_details(&mut self, ui: &mut Ui, vm: &Vm) {
        let w = ui.available_width();
        if w >= 600.0 {
            let pw = (w * 0.45).clamp(260.0, 520.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - pw - 24.0);
                    self.sec_general(ui, vm);
                    self.sec_system(ui, vm);
                });
                ui.add_space(24.0 - ui.spacing().item_spacing.x);
                ui.vertical(|ui| {
                    ui.set_width(pw);
                    section(ui, "Vorschau", |ui| self.preview_box(ui, vm, pw - 12.0, 330.0));
                    self.sec_storage(ui, vm);
                });
            });
        } else {
            section(ui, "Vorschau", |ui| self.preview_box(ui, vm, w - 12.0, 260.0));
            self.sec_general(ui, vm);
            self.sec_system(ui, vm);
            self.sec_storage(ui, vm);
        }
        self.sec_network(ui, vm);
        self.sec_facts(ui, vm);
        self.sec_files(ui, vm);
    }

    fn sec_general(&mut self, ui: &mut Ui, vm: &Vm) {
        section(ui, "Allgemein", |ui| {
            kv_grid(ui, ("gen", &vm.id), |ui| {
                kv(ui, "Art", val(vm.kind.label()));
                let os = vm.os_hint();
                if !os.is_empty() {
                    kv(ui, "Betriebssystem", val(os));
                }
                if let Some(f) = &vm.folder {
                    ui.label(rich("Ordner", 13.5, DIM, 400.0));
                    let full = pretty_path(f);
                    let r = ui.add(egui::Label::new(mono(&full, TEXT)).truncate().sense(Sense::click()));
                    if r.on_hover_text(format!("{full}\nKlicken öffnet den Ordner")).clicked() {
                        self.dispatch(vm.clone(), Action::OpenFolder);
                    }
                    ui.end_row();
                }
            });
        });
    }

    fn sec_system(&self, ui: &mut Ui, vm: &Vm) {
        section(ui, "System", |ui| {
            let gw = (ui.available_width() - 136.0).clamp(100.0, 260.0);
            kv_grid(ui, ("sys", &vm.id), |ui| {
                let a = vm.args();
                kv(ui, "Arbeitsspeicher", val(vm.mem_mb().map(fmt_mem_mb).unwrap_or("–".into())));
                let cpus = match (vm.cpus(), a.cpu_model.as_ref()) {
                    (Some(c), Some(m)) => format!("{c} (Modell {m})"),
                    (Some(c), None) => c.to_string(),
                    (None, _) => "–".into(),
                };
                kv(ui, "Prozessoren", val(cpus));
                let mach = [a.machine.clone(), a.accel.clone().map(|x| x.to_uppercase())].into_iter().flatten().collect::<Vec<_>>().join(", ");
                if !mach.is_empty() {
                    kv(ui, "Maschine", val(mach));
                }
                kv(ui, "Firmware", val(vm.firmware().label() + if a.tpm { ", TPM" } else { "" }));
                let disp = [a.display.clone(), a.vga.clone().map(|v| format!("VGA {v}")), a.vnc.clone().map(|v| format!("VNC {v}"))]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(", ");
                if !disp.is_empty() {
                    kv(ui, "Anzeige", val(disp));
                }
                if let Some(pr) = &vm.proc {
                    kv(ui, "Prozess", val(format!("PID {}, {} Threads", pr.pid, pr.threads)));
                    kv(ui, "Laufzeit", val(fmt_dur(pr.uptime_secs)));
                    ui.label(rich("CPU-Last", 13.5, DIM, 400.0));
                    ui.vertical(|ui| {
                        let text = match vm.cpus() {
                            Some(c) if c > 0 => format!("{} % von {c} Prozessoren", de_num(pr.cpu_percent as f64 / c as f64, 0)),
                            _ => format!("{} %", de_num(pr.cpu_percent as f64, 0)),
                        };
                        ui.label(val(text));
                        line_graph(ui, &vm.cpu_hist, 90, 100.0, vec2(gw, 36.0));
                    });
                    ui.end_row();
                    ui.label(rich("Belegt", 13.5, DIM, 400.0));
                    ui.vertical(|ui| {
                        let used = pr.rss_kb / 1024;
                        let text = match vm.mem_mb() {
                            Some(m) => format!("{} von {}", fmt_mem_mb(used), fmt_mem_mb(m)),
                            None => fmt_mem_mb(used),
                        };
                        ui.label(val(text)).on_hover_text("Speicher des QEMU-Prozesses (RSS)");
                        let frac = vm.mem_mb().map(|m| (pr.rss_kb as f32 / 1024.0) / m as f32).unwrap_or(0.0);
                        usage_bar(ui, frac, gw);
                    });
                    ui.end_row();
                }
            });
        });
    }

    fn preview_box(&mut self, ui: &mut Ui, vm: &Vm, w: f32, max_h: f32) {
        let prev = self.previews.get(&vm.id).filter(|_| vm.is_running());
        let size = prev.map(|p| p.size).filter(|s| s[0] > 0).unwrap_or([16, 10]);
        let aspect = (size[1] as f32 / size[0] as f32).clamp(0.4, 1.0);
        let h = (w * aspect).min(max_h);
        let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same(4), VIEW);
        let tex = prev.and_then(|pv| pv.full.as_ref().or(pv.thumb.as_ref()));
        let mut clickable = false;
        match (tex, prev) {
            (Some(t), Some(pv)) => {
                clickable = true;
                let img = fit_rect(r.shrink(1.0), pv.size);
                egui::Image::new((t.id(), img.size())).paint_at(ui, img);
                if self.power(vm) == Power::Paused {
                    p.rect_filled(r, CornerRadius::same(4), Color32::from_black_alpha(150));
                    centered_text(ui, r, "Pausiert", 15.0, DIM);
                } else if pv.blank {
                    centered_text(ui, r.translate(vec2(0.0, -9.0)), "Bildschirm des Gasts ist aus", 14.0, DIM);
                    centered_text(ui, r.translate(vec2(0.0, 11.0)), "Energiesparmodus", 12.5, FAINT);
                }
            }
            _ => {
                let msg = if !vm.is_running() {
                    "Ausgeschaltet"
                } else if vm.monitor().is_none() {
                    "Keine Vorschau: kein Monitor-Socket"
                } else if prev.and_then(|p| p.error.as_ref()).is_some() {
                    "Vorschau nicht verfügbar"
                } else {
                    "Vorschau wird geladen …"
                };
                centered_text(ui, r, msg, 13.5, FAINT);
            }
        }
        p.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, SEP), StrokeKind::Inside);
        if let Some(pv) = prev {
            ui.add_space(2.0);
            if let Some(e) = &pv.error {
                ui.add(egui::Label::new(rich(e, 12.5, ERROR, 400.0)).truncate());
            } else if pv.thumb.is_some() {
                let age = pv.at.elapsed().as_secs_f32();
                ui.label(rich(format!("{} × {} · vor {} s aktualisiert", pv.size[0], pv.size[1], de_num(age as f64, 1)), 12.5, FAINT, 400.0));
            }
        }
        if clickable {
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Klicken für große Ansicht").clicked() {
                self.big_view = true;
                self.preview_ctrl.lock().unwrap().kick = Some(vm.id.clone());
            }
        }
    }

    fn sec_storage(&self, ui: &mut Ui, vm: &Vm) {
        section(ui, "Massenspeicher", |ui| {
            if vm.disks.is_empty() && vm.isos.is_empty() {
                ui.label(rich("Keine Platte bekannt", 13.5, FAINT, 400.0));
            }
            for (i, d) in vm.disks.iter().enumerate() {
                if i > 0 {
                    ui.add_space(8.0);
                }
                let info = self.disks.get(&d.path);
                let name = d.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let mut kind = Vec::new();
                if let Some(inf) = info.filter(|i| i.error.is_none()) {
                    kind.push(inf.format.clone());
                }
                if let Some(ifc) = d.interface.as_ref().filter(|i| i.as_str() != "none") {
                    kind.push(ifc.clone());
                }
                ui.add(egui::Label::new(rich(name, 13.5, TEXT, 600.0)).truncate());
                let kind = if kind.is_empty() { String::new() } else { format!("{}, ", kind.join(", ")) };
                match info {
                    None => {
                        ui.label(rich("wird gelesen …", 13.0, FAINT, 400.0));
                    }
                    Some(inf) if inf.error.is_some() => {
                        ui.add(egui::Label::new(rich(inf.error.as_deref().unwrap_or(""), 13.0, ERROR, 400.0)).wrap());
                    }
                    Some(inf) => {
                        let frac = if inf.virtual_size > 0 { inf.actual_size as f32 / inf.virtual_size as f32 } else { 0.0 };
                        let mut text = format!("{kind}{} belegt von {}", fmt_bytes(inf.actual_size), fmt_bytes(inf.virtual_size));
                        if !inf.snapshots.is_empty() {
                            text.push_str(&format!(", {} Snapshot{}", inf.snapshots.len(), if inf.snapshots.len() == 1 { "" } else { "s" }));
                        }
                        if let Some(b) = &inf.backing_file {
                            text.push_str(&format!(", Basis {b}"));
                        }
                        ui.label(rich(text, 13.0, DIM, 400.0));
                        usage_bar(ui, frac, ui.available_width().min(320.0));
                    }
                }
                path_label(ui, &d.path);
            }
            for iso in &vm.isos {
                ui.add_space(8.0);
                let name = iso.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                ui.add(egui::Label::new(rich(name, 13.5, TEXT, 600.0)).truncate());
                ui.label(rich("Optisches Laufwerk (ISO)", 13.0, DIM, 400.0));
                path_label(ui, iso);
            }
        });
    }

    fn sec_network(&mut self, ui: &mut Ui, vm: &Vm) {
        section(ui, "Netzwerk", |ui| {
            let ports = vm.ports().to_vec();
            if ports.is_empty() {
                ui.label(rich("Keine Portweiterleitungen (hostfwd)", 13.5, FAINT, 400.0));
            }
            let running = vm.is_running();
            egui::Grid::new(("net", &vm.id)).num_columns(4).min_col_width(50.0).min_row_height(22.0).spacing([16.0, 6.0]).show(ui, |ui| {
                for p in &ports {
                    let svc = p.service();
                    ui.label(rich(svc, 13.5, DIM, 400.0));
                    ui.label(mono(p.host(), TEXT));
                    ui.label(rich(format!("Gast-Port {}", p.guest_port), 13.0, DIM, 400.0));
                    ui.horizontal(|ui| {
                        match svc {
                            "SSH" => {
                                if ui.add_enabled(running && self.tools.terminal.is_some(), egui::Button::new("Terminal").small()).clicked() {
                                    self.request(vm, Action::Ssh);
                                }
                            }
                            "RDP" => {
                                if ui.add_enabled(running && self.tools.xfreerdp.is_some(), egui::Button::new("Verbinden").small()).clicked() {
                                    self.request(vm, Action::Rdp);
                                }
                            }
                            "HTTP" | "HTTPS" => {
                                let url = format!("{}://{}/", svc.to_lowercase(), p.host());
                                if ui.add_enabled(running, egui::Button::new("Öffnen").small()).on_hover_text(&url).clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                            _ => {}
                        }
                        if ui.add(egui::Button::new("Kopieren").small()).on_hover_text("Adresse kopieren").clicked() {
                            ui.ctx().copy_text(p.host());
                            self.note(format!("{} kopiert", p.host()), false);
                        }
                    });
                    ui.end_row();
                }
            });
            if let Some(u) = actions::login_user(vm) {
                ui.add_space(4.0);
                ui.label(rich(format!("Benutzer {u}. Das Kennwort steht in CREDENTIALS.txt und wird nie angezeigt."), 13.0, DIM, 400.0));
            }
            if let Some(m) = vm.monitor().or(vm.cfg.monitor.as_ref()) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(rich("Monitor", 13.0, DIM, 400.0));
                    path_label(ui, m);
                });
            }
        });
    }

    fn sec_facts(&self, ui: &mut Ui, vm: &Vm) {
        if vm.facts.is_empty() {
            return;
        }
        section(ui, "Eckdaten aus AGENTS.md", |ui| {
            kv_grid(ui, ("facts", &vm.id), |ui| {
                for (k, v) in &vm.facts {
                    kv(ui, k, val(v));
                }
            });
        });
    }

    fn sec_files(&mut self, ui: &mut Ui, vm: &Vm) {
        let Some(folder) = vm.folder.clone() else { return };
        section(ui, "Dateien", |ui| {
            let mut entries: Vec<(&str, Option<PathBuf>, &str)> = vec![
                ("vmctl", vm.vmctl.clone(), "Steuerung"),
                ("start.sh", vm.start_sh.clone(), "Startskript"),
                ("AGENTS.md", vm.agents_md.clone(), "Anleitung"),
                ("CREDENTIALS.txt", vm.credentials.clone(), "Zugangsdaten (Inhalt wird nie angezeigt)"),
                ("OVMF_VARS", vm.cfg.ovmf_vars.clone(), "UEFI-Variablen"),
                ("qemu.log", vm.log.clone(), "Protokoll"),
                ("monitor.sock", vm.monitor().cloned().or(vm.cfg.monitor.clone()).filter(|p| p.exists()), "HMP-Monitor"),
                ("snapshots/", vm.snapshots_dir.clone(), "Snapshot-Sicherungen"),
                ("ssh/", vm.ssh_key.clone(), "SSH-Schlüssel"),
            ];
            if let Some(c) = &vm.conf {
                entries.insert(0, ("Konfiguration", Some(c.clone()), ""));
            }
            egui::Grid::new(("files", &vm.id)).num_columns(3).min_col_width(118.0).min_row_height(18.0).spacing([14.0, 5.0]).show(ui, |ui| {
                for (name, path, what) in entries {
                    let ok = path.is_some();
                    ui.label(mono(name, if ok { TEXT } else { FAINT }));
                    ui.label(rich(what, 13.0, if ok { DIM } else { FAINT }, 400.0));
                    ui.label(rich(if ok { "" } else { "fehlt" }, 13.0, FAINT, 400.0));
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new("Ordner öffnen").small()).clicked() {
                    self.dispatch(vm.clone(), Action::OpenFolder);
                }
                path_label(ui, &folder);
            });
        });
    }

    // --- Reiter „Snapshots“ --------------------------------------------------

    fn tab_snapshots(&mut self, ui: &mut Ui, vm: &Vm) {
        let Some(disk) = vm.disks.first() else {
            ui.label(rich("Keine Platte bekannt, daher keine Snapshots.", 13.5, DIM, 400.0));
            return;
        };
        let info = self.disks.get(&disk.path).cloned();
        let is_qcow = info.as_ref().map(|i| i.format == "qcow2").unwrap_or(false);
        let running = vm.is_running();
        let busy = self.busy.contains_key(&vm.id);
        let snaps = info.as_ref().map(|i| i.snapshots.clone()).unwrap_or_default();
        let sel = self.snap_sel.clone().filter(|s| snaps.iter().any(|x| &x.name == s));
        let can_change = !running && !busy;
        let off_tip = "Nur bei ausgeschalteter VM";

        // Werkzeugzeile
        if is_qcow || info.is_none() {
            ui.horizontal(|ui| {
                ui.add_enabled(
                    !running,
                    egui::TextEdit::singleline(&mut self.snap_name).hint_text("Name des neuen Snapshots").desired_width(210.0),
                );
                let valid = !self.snap_name.is_empty() && self.snap_name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
                let tip = if running {
                    off_tip
                } else if !valid {
                    "Erlaubt sind Buchstaben, Ziffern und . _ -"
                } else if vm.vmctl.is_some() {
                    "vmctl snapshot create: sichert Platte und UEFI-Variablen"
                } else {
                    "qemu-img snapshot -c"
                };
                if with_tip(ui.add_enabled(can_change && valid, egui::Button::new("Erstellen")), tip).clicked() {
                    let n = std::mem::take(&mut self.snap_name);
                    self.request(vm, Action::SnapCreate(n));
                }
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                let tip = if running { off_tip } else if sel.is_none() { "Erst einen Snapshot in der Liste wählen" } else { "" };
                if with_tip(ui.add_enabled(can_change && sel.is_some(), egui::Button::new("Wiederherstellen")), tip).clicked() {
                    self.request(vm, Action::SnapRestore(sel.clone().unwrap()));
                }
                if with_tip(ui.add_enabled(can_change && sel.is_some(), egui::Button::new("Löschen")), tip).clicked() {
                    self.request(vm, Action::SnapDelete(sel.clone().unwrap()));
                }
            });
            if running {
                ui.label(rich("Snapshots lassen sich nur bei ausgeschalteter VM erstellen, wiederherstellen oder löschen.", 13.0, DIM, 400.0));
            }
            ui.add_space(8.0);
        }

        // Tabelle
        let w = ui.available_width();
        let cols = [0.0, (w * 0.42).max(160.0), (w * 0.68).max(300.0)];
        egui::Frame::new()
            .fill(VIEW)
            .stroke(Stroke::new(1.0, SEP))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                ui.set_width(w - 10.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                for (x, h) in cols.iter().zip(["Name", "Erstellt", "Inhalt"]) {
                    ui.painter().galley(pos2(hr.left() + 10.0 + x, hr.top() + 6.0), galley(ui, h, 12.5, DIM, 600.0), DIM);
                }
                ui.painter().hline(hr.x_range(), hr.bottom(), Stroke::new(1.0, SEP));
                if snaps.is_empty() {
                    let msg = match &info {
                        None => "wird gelesen …",
                        Some(_) if is_qcow => "Noch keine Snapshots",
                        Some(_) => "Snapshots gibt es nur bei qcow2-Abbildern",
                    };
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(rich(msg, 13.5, FAINT, 400.0));
                    });
                    ui.add_space(10.0);
                }
                for s in &snaps {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                    let on = sel.as_deref() == Some(s.name.as_str());
                    if on {
                        ui.painter().rect_filled(r, CornerRadius::same(4), row_selected());
                    } else if resp.hovered() {
                        ui.painter().rect_filled(r, CornerRadius::same(4), row_hover());
                    }
                    let mut what = if s.vm_state_size > 0 { format!("Platte und RAM ({})", fmt_bytes(s.vm_state_size)) } else { "Platte".into() };
                    if s.has_vars_backup {
                        what.push_str(", UEFI-Variablen");
                    }
                    let date = fmt_date(s.date_sec);
                    let texts = [(s.name.as_str(), TEXT), (date.as_str(), DIM), (what.as_str(), DIM)];
                    for (i, (x, (t, c))) in cols.iter().zip(texts).enumerate() {
                        let right = cols.get(i + 1).map(|n| r.left() + n).unwrap_or(r.right());
                        let clip = Rect::from_min_max(pos2(r.left() + x, r.top()), pos2(right - 8.0, r.bottom()));
                        ui.painter().with_clip_rect(clip).galley(pos2(r.left() + 10.0 + x, r.top() + 7.0), galley(ui, t, 13.5, c, 400.0), c);
                    }
                    if resp.clicked() {
                        self.snap_sel = if on { None } else { Some(s.name.clone()) };
                    }
                }
            });
        ui.add_space(8.0);
        let how = if vm.vmctl.is_some() {
            "Snapshots laufen über vmctl. Es sichert neben der Platte auch die UEFI-Variablen (snapshots/)."
        } else {
            "Snapshots laufen über qemu-img snapshot direkt im qcow2-Abbild."
        };
        ui.label(rich(how, 13.0, FAINT, 400.0));
        path_label(ui, &disk.path);
    }

    // --- Reiter „Protokoll“ --------------------------------------------------

    fn tab_log(&mut self, ui: &mut Ui, vm: &Vm) {
        section(ui, "Aktionen", |ui| {
            let mut any = false;
            for (i, e) in self.log.iter().enumerate().filter(|(_, e)| e.vm == vm.name) {
                any = true;
                log_entry(ui, e, i, false);
            }
            if !any {
                ui.label(rich("In dieser Sitzung noch keine Aktionen.", 13.5, FAINT, 400.0));
            }
        });

        if let Some(path) = vm.log.clone() {
            let fresh = self.log_cache.get(&vm.id).map(|(t, _)| t.elapsed() < Duration::from_secs(3)).unwrap_or(false);
            if !fresh {
                let lines: Vec<String> = std::fs::read(&path)
                    .map(|b| {
                        let s = String::from_utf8_lossy(&b[b.len().saturating_sub(64 * 1024)..]).into_owned();
                        let all: Vec<String> = s.lines().map(str::to_string).collect();
                        all[all.len().saturating_sub(60)..].to_vec()
                    })
                    .unwrap_or_default();
                self.log_cache.insert(vm.id.clone(), (Instant::now(), lines));
            }
            let lines = self.log_cache.get(&vm.id).map(|(_, l)| l.clone()).unwrap_or_default();
            section(ui, "qemu.log", |ui| {
                if lines.is_empty() {
                    ui.label(rich("leer", 13.5, FAINT, 400.0));
                    return;
                }
                view_box(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(240.0).stick_to_bottom(true).id_salt(("qlog", &vm.id)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 1.0;
                        for l in &lines {
                            let c = if l.contains("rror") || l.contains("failed") || l.contains("fehl") { ERROR } else { DIM };
                            ui.add(egui::Label::new(mono(l, c).size(11.5)).wrap());
                        }
                    });
                });
                path_label(ui, &path);
            });
        }

        if let Some(pr) = &vm.proc {
            let text = cmdline::display_cmdline(&pr.cmdline);
            section(ui, "Befehlszeile", |ui| {
                ui.horizontal(|ui| {
                    ui.label(rich(format!("{} Argumente, {}", pr.cmdline.len(), pr.exe), 13.0, DIM, 400.0));
                    if ui.add(egui::Button::new("Kopieren").small()).clicked() {
                        ui.ctx().copy_text(text.clone());
                        self.note("Befehlszeile kopiert".into(), false);
                    }
                });
                view_box(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(mono(&text, DIM).size(11.5)).wrap());
                });
            });
        }
    }

    // -----------------------------------------------------------------------
    // Übersicht

    fn overview(&mut self, ui: &mut Ui) {
        let vms = self.filtered();
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("overview").show(ui, |ui| {
            let gap = 12.0;
            let avail = ui.available_width() - 8.0;
            let cols = ((avail + gap) / (250.0 + gap)).floor().max(1.0) as usize;
            let w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();
            for g in [0u8, 1, 2] {
                let list: Vec<&Vm> = vms.iter().filter(|v| discovery::group(v) == g).collect();
                if list.is_empty() {
                    continue;
                }
                ui.label(rich(group_title(g), 13.5, DIM, 600.0));
                ui.add_space(4.0);
                for row in list.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for vm in row {
                            let r = self.tile(ui, vm, w);
                            if r.clicked() {
                                self.select(&vm.id);
                            }
                            if r.double_clicked() {
                                self.select(&vm.id);
                                self.cfg.view = ViewMode::List;
                            }
                        }
                    });
                    ui.add_space(gap - ui.spacing().item_spacing.y);
                }
                ui.add_space(12.0);
            }
            if vms.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    let msg = if !self.loaded { "Suche Maschinen …" } else if !self.filter.is_empty() { "Keine Treffer" } else { "Keine Maschinen gefunden" };
                    ui.label(rich(msg, 14.0, DIM, 400.0));
                });
            }
        });
    }

    fn tile(&self, ui: &mut Ui, vm: &Vm, w: f32) -> egui::Response {
        let th = ((w - 16.0) * 10.0 / 16.0).floor();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, th + 64.0), Sense::click());
        let sel = self.selected.as_deref() == Some(vm.id.as_str());
        let p = ui.painter();
        let fill = if sel {
            row_selected()
        } else if resp.hovered() {
            row_hover()
        } else {
            Color32::from_white_alpha(5)
        };
        p.rect_filled(rect, CornerRadius::same(8), fill);
        if sel {
            p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
        let tr = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(w - 16.0, th));
        self.paint_thumb(ui, tr, vm, true);
        let clip = Rect::from_min_max(pos2(tr.left(), tr.bottom()), pos2(tr.right(), rect.bottom()));
        let pc = p.with_clip_rect(clip);
        pc.galley(pos2(tr.left() + 2.0, tr.bottom() + 9.0), galley(ui, &vm.name, 14.0, TEXT, 500.0), TEXT);
        let (text, color) = self.status_line(vm);
        dot(&pc, pos2(tr.left() + 6.0, tr.bottom() + 40.0), color);
        pc.galley(pos2(tr.left() + 15.0, tr.bottom() + 32.0), galley(ui, &text, 12.5, DIM, 400.0), DIM);
        resp
    }

    // -----------------------------------------------------------------------
    // Statusleiste und Aktionsprotokoll

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            let n = self.vms.len();
            let running = self.vms.iter().filter(|v| v.is_running()).count();
            let count = format!(
                "{n} {}, {}",
                if n == 1 { "Maschine" } else { "Maschinen" },
                match running {
                    0 => "keine läuft".to_string(),
                    1 => "1 läuft".to_string(),
                    r => format!("{r} laufen"),
                }
            );
            ui.label(rich(count, 12.5, DIM, 400.0));
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            let fresh = self.note.as_ref().filter(|n| n.at.elapsed() < Duration::from_secs(12));
            if let Some((label, since)) = self.busy.values().next() {
                ui.label(rich(format!("{label} … {} s", since.elapsed().as_secs()), 12.5, ACCENT_FG, 400.0));
            } else if let Some(n) = fresh {
                ui.add(egui::Label::new(rich(&n.text, 12.5, if n.error { ERROR } else { DIM }, 400.0)).truncate());
            } else {
                ui.label(rich("Bereit", 12.5, FAINT, 400.0));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let on = self.cfg.show_activity;
                let text = if self.log.is_empty() { "Aktionsprotokoll".to_string() } else { format!("Aktionsprotokoll ({})", self.log.len()) };
                if ui.add(egui::Button::new(rich(text, 12.5, if on { TEXT } else { DIM }, 400.0)).frame(false)).clicked() {
                    self.cfg.show_activity = !on;
                }
            });
        });
    }

    fn activity(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(rich("Aktionsprotokoll", 13.5, TEXT, 700.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new("Schließen").small()).clicked() {
                    self.cfg.show_activity = false;
                }
                if ui.add(egui::Button::new("Leeren").small()).clicked() {
                    self.log.retain(|e| !e.done);
                }
            });
        });
        ui.add_space(2.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            if self.log.is_empty() {
                ui.label(rich("Noch keine Aktionen.", 13.5, FAINT, 400.0));
            }
            for (i, e) in self.log.iter().enumerate() {
                log_entry(ui, e, i, true);
            }
        });
    }

    // -----------------------------------------------------------------------
    // Dialoge

    fn dialogs(&mut self, ctx: &egui::Context) {
        // Rückfrage
        if let Some(c) = &self.confirm {
            let mut decision: Option<bool> = None;
            let resp = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(rich(&c.title, 16.0, TEXT, 700.0));
                ui.add_space(6.0);
                ui.add(egui::Label::new(rich(&c.body, 14.0, DIM, 400.0)).wrap());
                ui.add_space(16.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let b = suggested_button(&c.action.label(), if c.danger { DESTRUCTIVE } else { ACCENT });
                    if ui.add(b).clicked() {
                        decision = Some(true);
                    }
                    if ui.button("Abbrechen").clicked() {
                        decision = Some(false);
                    }
                });
            });
            if resp.should_close() && decision.is_none() {
                decision = Some(false);
            }
            match decision {
                Some(true) => {
                    let c = self.confirm.take().unwrap();
                    self.dispatch(c.vm, c.action);
                }
                Some(false) => self.confirm = None,
                None => {}
            }
        }

        // Große Vorschau
        if self.big_view {
            let sel = self.selected.clone().unwrap_or_default();
            let tex = self.previews.get(&sel).and_then(|p| p.full.clone().or(p.thumb.clone()).map(|t| (t, p.size)));
            let name = self.vms.iter().find(|v| v.id == sel).map(|v| v.name.clone()).unwrap_or_default();
            let screen = ctx.content_rect();
            let frame = egui::Frame::new().fill(VIEW).stroke(Stroke::new(1.0, SEP)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10));
            let resp = egui::Modal::new(egui::Id::unique("big")).frame(frame).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(rich(&name, 15.0, TEXT, 600.0));
                    ui.label(rich("Esc oder Klick ins Bild schließt", 12.5, FAINT, 400.0));
                });
                ui.add_space(6.0);
                if let Some((t, size)) = &tex {
                    let maxw = screen.width() * 0.9;
                    let maxh = screen.height() * 0.82;
                    let a = size[1] as f32 / size[0].max(1) as f32;
                    let mut w = maxw;
                    let mut h = w * a;
                    if h > maxh {
                        h = maxh;
                        w = h / a;
                    }
                    if ui.add(egui::Image::new((t.id(), vec2(w, h))).sense(Sense::click())).clicked() {
                        self.big_view = false;
                    }
                } else {
                    ui.label(rich("Keine Vorschau", 14.0, FAINT, 400.0));
                }
            });
            if resp.should_close() {
                self.big_view = false;
            }
        }

        // Einstellungen
        if self.settings.is_some() {
            let mut open = true;
            let mut save = false;
            let mut cancel = false;
            let mut reset = false;
            let tools = self.tools.clone();
            // Inhalt scrollt, Titel und Knöpfe bleiben auch in kleinen Fenstern sichtbar
            let body_h = (ctx.content_rect().height() - 210.0).max(160.0);
            let draft = self.settings.as_mut().unwrap();
            egui::Window::new(rich("Einstellungen", 15.0, TEXT, 700.0))
                .collapsible(false)
                .resizable(false)
                .default_width(540.0)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.set_width(540.0);
                    egui::ScrollArea::vertical().max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
                        ui.set_width(ui.available_width() - 10.0);
                        section(ui, "Suchordner", |ui| {
                            ui.add(
                                egui::Label::new(rich(
                                    "Unterordner mit start.sh, vmctl oder disk.qcow2 werden zu VMs. Lose Abbilder (*.qcow2, *.img, *.raw, *.vmdk) und quickemu-*.conf werden mitgelistet. Laufende QEMU-Prozesse erscheinen immer.",
                                    13.0,
                                    DIM,
                                    400.0,
                                ))
                                .wrap(),
                            );
                            ui.add_space(4.0);
                            let mut remove = None;
                            for (i, d) in draft.search_dirs.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let exists = config::expand_tilde(d).is_dir();
                                    ui.label(mono(d, TEXT));
                                    if !exists {
                                        ui.label(rich("nicht gefunden", 13.0, ERROR, 400.0));
                                    }
                                    if ui.add(egui::Button::new("Entfernen").small()).clicked() {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                draft.search_dirs.remove(i);
                            }
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.new_dir).hint_text("~/Pfad/zu/VMs").desired_width(300.0));
                                if ui.add_enabled(!self.new_dir.trim().is_empty(), egui::Button::new("Hinzufügen")).clicked() {
                                    draft.search_dirs.push(self.new_dir.trim().to_string());
                                    self.new_dir.clear();
                                }
                            });
                            ui.add_space(4.0);
                            ui.add(egui::Slider::new(&mut draft.scan_depth, 1..=6).text("Suchtiefe"));
                        });
                        section(ui, "Vorschau", |ui| {
                            ui.add(egui::Slider::new(&mut draft.preview_ms, 200..=5000).logarithmic(true).text("ms, gewählte VM"));
                            ui.add(egui::Slider::new(&mut draft.thumb_ms, 500..=15000).logarithmic(true).text("ms, übrige VMs"));
                            ui.label(rich("Jedes Bild ist ein kurzer screendump über den Monitor-Socket.", 13.0, DIM, 400.0));
                        });
                        section(ui, "Programme", |ui| {
                            kv_grid(ui, "prog", |ui| {
                                ui.label(rich("Terminal", 13.5, DIM, 400.0));
                                ui.add(egui::TextEdit::singleline(&mut draft.terminal).hint_text("automatisch").desired_width(260.0));
                                ui.end_row();
                                kv(
                                    ui,
                                    "Gefunden",
                                    val(match &tools.terminal {
                                        Some(t) => t.join(" "),
                                        None => "kein Terminal".into(),
                                    }),
                                );
                                ui.label(rich("xfreerdp-Optionen", 13.5, DIM, 400.0));
                                ui.add(egui::TextEdit::singleline(&mut draft.rdp_extra_args).hint_text("z. B. /f /scale:140").desired_width(260.0));
                                ui.end_row();
                                kv(
                                    ui,
                                    "xfreerdp",
                                    val(tools.xfreerdp.as_ref().map(|p| p.display().to_string()).unwrap_or("nicht installiert".into())),
                                );
                            });
                            ui.add_space(4.0);
                            ui.checkbox(&mut draft.rdp_pass_password, "RDP: Kennwort aus CREDENTIALS.txt über stdin an xfreerdp geben");
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(rich(format!("Gespeichert in {}", pretty_path(&config::config_path())), 12.5, FAINT, 400.0));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Standardwerte").clicked() {
                            reset = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(suggested_button("Speichern", ACCENT)).clicked() {
                                save = true;
                            }
                            if ui.button("Abbrechen").clicked() {
                                cancel = true;
                            }
                        });
                    });
                });
            if reset {
                let view = self.cfg.view;
                *self.settings.as_mut().unwrap() = Config { view, ..Config::default() };
            }
            if save {
                let mut c = self.settings.take().unwrap();
                c.view = self.cfg.view;
                c.show_activity = self.cfg.show_activity;
                self.cfg = c;
                self.tools = Tools::detect(&self.cfg);
                *self.shared.cfg.write().unwrap() = self.cfg.clone();
                self.shared.force.store(true, Ordering::SeqCst);
                match self.cfg.save() {
                    Ok(()) => self.note("Einstellungen gespeichert".into(), false),
                    Err(e) => self.note(format!("Speichern fehlgeschlagen: {e}"), true),
                }
            } else if cancel || !open {
                self.settings = None;
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.memory(|m| m.focused().is_some());
        let (f5, ctrl_f, ctrl_q, up, down, esc) = ctx.input(|i| {
            (
                i.key_pressed(Key::F5),
                i.modifiers.command && i.key_pressed(Key::F),
                i.modifiers.command && i.key_pressed(Key::Q),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::Escape),
            )
        });
        if f5 {
            self.shared.force.store(true, Ordering::SeqCst);
        }
        if ctrl_f {
            self.focus_search = true;
        }
        if ctrl_q {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if esc && self.big_view {
            self.big_view = false;
        }
        if !typing && (up || down) && self.confirm.is_none() && self.settings.is_none() {
            let list = self.filtered();
            if let Some(pos) = list.iter().position(|v| Some(&v.id) == self.selected.as_ref()) {
                let np = if up { pos.saturating_sub(1) } else { (pos + 1).min(list.len() - 1) };
                let id = list[np].id.clone();
                self.select(&id);
            }
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(plan) = &mut self.shot else { return };
        if plan.done.load(Ordering::SeqCst) {
            if plan.quit {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let t = self.started.elapsed().as_secs_f32();
        if !plan.requested && self.loaded && t >= plan.delay {
            plan.requested = true;
            let path = plan.path.clone();
            let done = plan.done.clone();
            let c2 = ctx.clone();
            ctx.request_screenshot(move |img| {
                let raw: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_array()).collect();
                if let Some(buf) = image::RgbaImage::from_raw(img.resolution()[0] as u32, img.resolution()[1] as u32, raw) {
                    match buf.save(&path) {
                        Ok(()) => eprintln!("Bildschirmfoto gespeichert: {}", path.display()),
                        Err(e) => eprintln!("Bildschirmfoto fehlgeschlagen: {e}"),
                    }
                }
                done.store(true, Ordering::SeqCst);
                c2.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

impl eframe::App for App {
    /// Beim Bildschirmfoto-Test nimmt das Fenster keine Eingaben an: Tastendrücke oder Klicks,
    /// die versehentlich im kurz aufgehenden Testfenster landen, lösen so nichts aus.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.shot.is_some() {
            raw_input.events.clear();
            raw_input.focused = false;
            raw_input.hovered_files.clear();
            raw_input.dropped_files.clear();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        self.keys(&ctx);

        egui::Panel::top("toolbar")
            .exact_size(46.0)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(Margin::symmetric(10, 0)))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status")
            .exact_size(26.0)
            .frame(egui::Frame::new().fill(SIDEBAR).inner_margin(Margin::symmetric(12, 0)))
            .show(ui, |ui| self.status_bar(ui));
        if self.cfg.show_activity {
            egui::Panel::bottom("activity")
                .resizable(true)
                .default_size(170.0)
                .size_range(90.0..=480.0)
                .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(16, 8)))
                .show(ui, |ui| self.activity(ui));
        }
        match self.cfg.view {
            ViewMode::List => {
                egui::Panel::left("list")
                    .resizable(true)
                    .default_size(270.0)
                    .size_range(210.0..=420.0)
                    .frame(egui::Frame::new().fill(SIDEBAR))
                    .show(ui, |ui| self.vm_list(ui));
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG).inner_margin(Margin { left: 22, right: 12, top: 14, bottom: 0 }))
                    .show(ui, |ui| self.details(ui));
            }
            ViewMode::Cards => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG).inner_margin(Margin { left: 18, right: 10, top: 16, bottom: 0 }))
                    .show(ui, |ui| self.overview(ui));
            }
        }
        self.dialogs(&ctx);
        self.screenshot(&ctx);

        // Zeitangaben („vor 0,4 s“, Laufzeit) aktuell halten
        let any_live = self.vms.iter().any(|v| v.proc.is_some());
        ctx.request_repaint_after(if any_live { Duration::from_millis(500) } else { Duration::from_secs(1) });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Ansicht merken, wenn es schon eine Konfigurationsdatei gibt
        if config::config_path().exists() {
            let _ = self.cfg.save();
        }
    }
}

// ---------------------------------------------------------------------------
// Kleine Helfer

fn group_title(g: u8) -> &'static str {
    match g {
        0 => "Virtuelle Maschinen",
        _ => "Lose Plattenabbilder",
    }
}

/// Umschalter Liste/Übersicht.
fn view_switch(ui: &mut Ui, view: &mut ViewMode) {
    let items = [(ViewMode::List, "Liste"), (ViewMode::Cards, "Übersicht")];
    let widths: Vec<f32> = items.iter().map(|(_, l)| galley(ui, l, 13.5, DIM, 600.0).size().x + 22.0).collect();
    let (r, _) = ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 4.0, 28.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(6), Color32::from_white_alpha(14));
    let mut x = r.left() + 2.0;
    for ((m, label), w) in items.into_iter().zip(widths) {
        let br = Rect::from_min_size(pos2(x, r.top() + 2.0), vec2(w, r.height() - 4.0));
        let resp = ui.interact(br, ui.scope_id().with(("ansicht", label)), Sense::click());
        let on = *view == m;
        if on {
            ui.painter().rect_filled(br, CornerRadius::same(5), Color32::from_white_alpha(30));
        } else if resp.hovered() {
            ui.painter().rect_filled(br, CornerRadius::same(5), Color32::from_white_alpha(10));
        }
        centered_text(ui, br, label, 13.5, if on || resp.hovered() { TEXT } else { DIM });
        if resp.clicked() {
            *view = m;
        }
        x += w;
    }
}

fn with_tip(r: egui::Response, tip: &str) -> egui::Response {
    if tip.is_empty() {
        return r;
    }
    r.on_hover_text(tip).on_disabled_hover_text(tip)
}

fn centered_text(ui: &Ui, r: Rect, text: &str, size: f32, color: Color32) {
    if text.is_empty() {
        return;
    }
    let g = galley(ui, text, size, color, 400.0);
    ui.painter().with_clip_rect(r).galley(r.center() - g.size() / 2.0, g, color);
}

/// Vertiefter Kasten für Protokolle und Befehlszeilen.
fn view_box<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(VIEW)
        .stroke(Stroke::new(1.0, SEP))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
        .show(ui, add)
        .inner
}

fn log_entry(ui: &mut Ui, e: &LogEntry, idx: usize, show_vm: bool) {
    let (state, c) = if !e.done {
        ("läuft …", ACCENT_FG)
    } else if e.ok {
        ("erledigt", DIM)
    } else {
        ("fehlgeschlagen", ERROR)
    };
    let who = if show_vm { format!("{}: ", e.vm) } else { String::new() };
    let head = format!("{}   {who}{} – {state}", e.at.format("%H:%M:%S"), e.label);
    if !e.done || e.output.trim().is_empty() {
        ui.label(rich(head, 13.0, c, 400.0));
    } else {
        egui::CollapsingHeader::new(rich(head, 13.0, c, 400.0))
            .id_salt(("act", idx, show_vm))
            .default_open(!e.ok)
            .show(ui, |ui| {
                ui.add(egui::Label::new(mono(&e.output, DIM).size(11.5)).wrap());
            });
    }
}

fn fit_rect(r: Rect, size: [usize; 2]) -> Rect {
    if size[0] == 0 || size[1] == 0 {
        return r;
    }
    let a = size[0] as f32 / size[1] as f32;
    let (w, h) = if r.width() / r.height() > a { (r.height() * a, r.height()) } else { (r.width(), r.width() / a) };
    Rect::from_center_size(r.center(), vec2(w, h))
}

/// Pfad in Monoschrift; zu lange Pfade werden gekürzt, der volle Pfad steht im Tooltip.
fn path_label(ui: &mut Ui, path: &std::path::Path) {
    let full = pretty_path(path);
    ui.add(egui::Label::new(mono(&full, FAINT).size(12.0)).truncate()).on_hover_text(full);
}
