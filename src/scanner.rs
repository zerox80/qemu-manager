//! Hintergrund-Thread: Prozesse jede Sekunde, Ordner alle paar Sekunden, qemu-img bei Bedarf.

use crate::config::Config;
use crate::discovery::{self, FolderScan, ProcScanner};
use crate::model::{DiskInfo, Vm};
use crate::qemuimg;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

pub struct ScanResult {
    pub vms: Vec<Vm>,
    pub disks: HashMap<PathBuf, DiskInfo>,
}

pub struct Shared {
    pub result: Mutex<Option<ScanResult>>,
    /// Ordner neu einlesen und qemu-img-Daten verwerfen
    pub force: AtomicBool,
    pub cfg: RwLock<Config>,
}

struct DiskEntry {
    info: DiskInfo,
    mtime: Option<SystemTime>,
    len: u64,
    checked: Instant,
}

const HIST: usize = 90;

pub fn spawn(shared: Arc<Shared>, ctx: egui::Context) {
    std::thread::Builder::new()
        .name("scanner".into())
        .spawn(move || {
            let mut procs = ProcScanner::default();
            let mut folders = FolderScan::default();
            let mut last_folder_scan: Option<Instant> = None;
            let mut disk_cache: HashMap<PathBuf, DiskEntry> = HashMap::new();
            let mut hist: HashMap<String, VecDeque<f32>> = HashMap::new();
            loop {
                let t0 = Instant::now();
                let forced = shared.force.swap(false, Ordering::SeqCst);
                let cfg = shared.cfg.read().unwrap().clone();
                if forced || last_folder_scan.map(|t| t.elapsed() > Duration::from_secs(4)).unwrap_or(true) {
                    folders = discovery::scan_folders(&cfg);
                    last_folder_scan = Some(Instant::now());
                }
                let ps = procs.scan();
                let mut vms = discovery::assemble(&folders, &ps);

                // CPU-Verlauf
                for vm in vms.iter_mut() {
                    let h = hist.entry(vm.id.clone()).or_default();
                    match &vm.proc {
                        Some(p) => {
                            h.push_back(p.cpu_percent);
                            while h.len() > HIST {
                                h.pop_front();
                            }
                        }
                        None => h.clear(),
                    }
                    vm.cpu_hist = h.iter().copied().collect();
                }
                hist.retain(|id, _| vms.iter().any(|v| &v.id == id));

                // qemu-img info: neu, geändert (höchstens alle 20 s) oder erzwungen
                let mut budget = 6;
                let mut wanted: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
                for vm in &vms {
                    for d in vm.disks.iter().filter(|d| !d.cdrom) {
                        wanted.push((d.path.clone(), vm.snapshots_dir.clone()));
                    }
                }
                for (path, snapdir) in &wanted {
                    let meta = std::fs::metadata(path).ok();
                    let mtime = meta.as_ref().and_then(|m| m.modified().ok());
                    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                    let stale = match disk_cache.get(path) {
                        None => true,
                        Some(e) => {
                            forced
                                || ((e.mtime != mtime || e.len != len) && e.checked.elapsed() > Duration::from_secs(20))
                        }
                    };
                    if stale && budget > 0 {
                        budget -= 1;
                        let info = if meta.is_some() {
                            qemuimg::info(path, snapdir.as_deref())
                        } else {
                            DiskInfo { error: Some("Datei fehlt".into()), ..Default::default() }
                        };
                        disk_cache.insert(path.clone(), DiskEntry { info, mtime, len, checked: Instant::now() });
                    }
                }
                disk_cache.retain(|p, _| wanted.iter().any(|(w, _)| w == p));

                let disks = disk_cache.iter().map(|(p, e)| (p.clone(), e.info.clone())).collect();
                *shared.result.lock().unwrap() = Some(ScanResult {
                    vms,
                    disks,
                });
                ctx.request_repaint();

                // bis zur nächsten Sekunde warten, auf "force" reagieren
                let until = t0 + Duration::from_millis(1000);
                while Instant::now() < until {
                    if shared.force.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        })
        .expect("Thread starten");
}
