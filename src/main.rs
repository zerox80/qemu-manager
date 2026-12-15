//! QEMU-Manager – findet alle QEMU-VMs auf diesem Rechner und macht sie bedienbar.

mod actions;
mod app;
mod cmdline;
mod config;
mod discovery;
mod model;
mod monitor;
mod preview;
mod qemuimg;
mod scanner;
mod theme;

use config::{Config, ViewMode};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const HELP: &str = "\
QEMU-Manager – alle QEMU-VMs auf einen Blick

Aufruf:
  qemu-manager                 Oberfläche starten
  qemu-manager --list          gefundene VMs als Text ausgeben (ohne Oberfläche)
  qemu-manager --dir PFAD      zusätzlichen Suchordner nur für diesen Start verwenden

Zum Testen:
  --screenshot DATEI.png       nach --delay Sekunden ein Bild des Fensters speichern
  --delay SEK                  Wartezeit vor dem Bildschirmfoto (Standard 4)
  --quit                       nach dem Bildschirmfoto beenden
  --select TEXT                VM auswählen, deren Name TEXT enthält
  --view liste|uebersicht      Ansicht wählen
  --tab details|snapshots|protokoll  Reiter der Detailansicht wählen
  --einstellungen              Einstellungsdialog öffnen
  --scroll PIXEL               Detailbereich vor dem Bild nach unten rollen
  --size BREITExHÖHE           Fenstergröße (Standard 1440x900)
";

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = Config::load();
    let mut shot: Option<app::ShotPlan> = None;
    let mut list = false;
    let mut size = [1440.0f32, 900.0];
    let mut i = 0;
    let mut delay = 4.0f32;
    let mut quit = false;
    let mut select = None;
    let mut view = None;
    let mut scroll = 0.0f32;
    let mut tab = None;
    let mut settings = false;
    while i < args.len() {
        let next = args.get(i + 1).cloned();
        match args[i].as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(());
            }
            "--list" => list = true,
            "--dir" => {
                if let Some(d) = next {
                    cfg.search_dirs.push(d);
                    i += 1;
                }
            }
            "--screenshot" => {
                if let Some(p) = next {
                    shot = Some(app::ShotPlan {
                        path: PathBuf::from(p),
                        delay: 4.0,
                        quit: false,
                        select: None,
                        view: None,
                        scroll: 0.0,
                        tab: None,
                        settings: false,
                        requested: false,
                        done: Arc::new(AtomicBool::new(false)),
                    });
                    i += 1;
                }
            }
            "--delay" => {
                delay = next.and_then(|s| s.parse().ok()).unwrap_or(4.0);
                i += 1;
            }
            "--quit" => quit = true,
            "--select" => {
                select = next;
                i += 1;
            }
            "--view" => {
                view = match next.as_deref() {
                    Some("uebersicht" | "übersicht" | "kacheln" | "cards") => Some(ViewMode::Cards),
                    _ => Some(ViewMode::List),
                };
                i += 1;
            }
            "--einstellungen" => settings = true,
            "--tab" => {
                tab = match next.as_deref() {
                    Some("snapshots") => Some(app::Tab::Snapshots),
                    Some("protokoll" | "log") => Some(app::Tab::Log),
                    _ => Some(app::Tab::Details),
                };
                i += 1;
            }
            "--scroll" => {
                scroll = next.and_then(|s| s.parse().ok()).unwrap_or(0.0);
                i += 1;
            }
            "--size" => {
                if let Some((w, h)) = next.as_deref().and_then(|s| s.split_once('x')) {
                    size = [w.parse().unwrap_or(size[0]), h.parse().unwrap_or(size[1])];
                }
                i += 1;
            }
            other => {
                eprintln!("Unbekannte Option: {other}\n\n{HELP}");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    if let Some(s) = &mut shot {
        s.delay = delay;
        s.quit = quit;
        s.select = select.clone();
        s.view = view;
        s.scroll = scroll;
        s.tab = tab;
        s.settings = settings;
    } else if let Some(v) = view {
        cfg.view = v;
    }

    if list {
        print_list(&cfg);
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QEMU-Manager")
            .with_app_id("qemu-manager")
            .with_inner_size(size)
            .with_min_inner_size([960.0, 620.0])
            // Testfenster sollen niemandem den Fokus wegnehmen
            .with_active(shot.is_none()),
        ..Default::default()
    };
    eframe::run_native("QEMU-Manager", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, cfg, shot)))))
}

/// Textausgabe für --list (keine Kennwörter, nur lesende Abfragen).
fn print_list(cfg: &Config) {
    let folders = discovery::scan_folders(cfg);
    let mut ps = discovery::ProcScanner::default();
    let procs = ps.scan();
    let vms = discovery::assemble(&folders, &procs);
    if vms.is_empty() {
        println!("Keine VMs gefunden (Suchordner: {}).", cfg.search_dirs.join(", "));
        return;
    }
    for vm in &vms {
        let status = if vm.proc.is_some() {
            "läuft"
        } else {
            "aus"
        };
        println!("■ {}  [{}]  {}", vm.name, vm.kind.label(), status);
        if let Some(d) = &vm.description {
            println!("    {d}");
        }
        if let Some(f) = &vm.folder {
            println!("    Ordner    {}", config::pretty_path(f));
        }
        let mut res = Vec::new();
        if let Some(c) = vm.cpus() {
            res.push(format!("{c} vCPU"));
        }
        if let Some(m) = vm.mem_mb() {
            res.push(theme::fmt_mem_mb(m));
        }
        res.push(vm.firmware().label());
        println!("    System    {}", res.join(" · "));
        if let Some(p) = &vm.proc {
            println!(
                "    Prozess   PID {} ({}) · seit {} · RSS {}",
                p.pid,
                p.comm,
                theme::fmt_dur(p.uptime_secs),
                theme::fmt_mem_mb(p.rss_kb / 1024)
            );
            if let Some(m) = &p.args.monitor {
                println!("    Monitor   {}", config::pretty_path(m));
            }
        }
        for d in &vm.disks {
            let info = qemuimg::info(&d.path, vm.snapshots_dir.as_deref());
            match &info.error {
                Some(e) => println!("    Platte    {}  ({e})", config::pretty_path(&d.path)),
                None => {
                    println!(
                        "    Platte    {}  {} · {} belegt von {}",
                        config::pretty_path(&d.path),
                        info.format,
                        theme::fmt_bytes(info.actual_size),
                        theme::fmt_bytes(info.virtual_size)
                    );
                    for s in &info.snapshots {
                        println!("      Snapshot {}  {}", s.name, theme::fmt_date(s.date_sec));
                    }
                }
            }
        }
        if !vm.ports().is_empty() {
            let ports: Vec<String> = vm.ports().iter().map(|p| format!("{} {}", p.service(), p.host())).collect();
            println!("    Zugänge   {}", ports.join(", "));
        }
        let ctl: Vec<&str> = [vm.vmctl.as_ref().map(|_| "vmctl"), vm.start_sh.as_ref().map(|_| "start.sh")]
            .into_iter()
            .flatten()
            .collect();
        if !ctl.is_empty() {
            println!("    Steuerung {}", ctl.join(", "));
        }
        println!();
    }
}
