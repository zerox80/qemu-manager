//! VMs finden: laufende QEMU-Prozesse, VM-Ordner, lose Abbilder, quickemu, libvirt.
//! Alles hier ist rein lesend.

use crate::cmdline::{self, is_disk_image, parse_qemu_args, parse_start_script};
use crate::config::Config;
use crate::model::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const CLK_TCK: f64 = 100.0;

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

// ---------------------------------------------------------------------------
// Prozesse

#[derive(Default)]
pub struct ProcScanner {
    prev_ticks: HashMap<u32, (u64, Instant)>,
}

pub struct ProcScan {
    pub qemu: Vec<ProcInfo>,
}

impl ProcScanner {
    pub fn scan(&mut self) -> ProcScan {
        let sys_uptime: f64 = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
            .unwrap_or(0.0);
        let mut qemu = Vec::new();
        let mut seen = HashSet::new();
        let Ok(rd) = fs::read_dir("/proc") else {
            return ProcScan { qemu };
        };
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let base = e.path();
            let Ok(raw) = fs::read(base.join("cmdline")) else { continue };
            if raw.is_empty() {
                continue;
            }
            let argv: Vec<String> = raw
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect();
            let Some(a0) = argv.first() else { continue };
            let exe_name = Path::new(a0).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if !(exe_name.starts_with("qemu-system-") || exe_name == "qemu-kvm") {
                continue;
            }
            seen.insert(pid);
            let cwd = fs::read_link(base.join("cwd")).unwrap_or_else(|_| PathBuf::from("/"));
            let comm = fs::read_to_string(base.join("comm")).unwrap_or_default().trim().to_string();
            let exe = fs::read_link(base.join("exe")).map(|p| p.display().to_string()).unwrap_or_else(|_| a0.clone());
            let (ticks, start_ticks) = read_stat(&base);
            let (rss_kb, threads) = read_status(&base);
            let now = Instant::now();
            let cpu_percent = match self.prev_ticks.get(&pid) {
                Some((pt, pi)) => {
                    let dt = now.duration_since(*pi).as_secs_f64();
                    if dt > 0.05 { ((ticks.saturating_sub(*pt)) as f64 / CLK_TCK / dt * 100.0) as f32 } else { 0.0 }
                }
                None => 0.0,
            };
            self.prev_ticks.insert(pid, (ticks, now));
            let uptime_secs = (sys_uptime - start_ticks as f64 / CLK_TCK).max(0.0) as u64;
            let args = parse_qemu_args(&argv, &cwd);
            qemu.push(ProcInfo {
                pid,
                comm,
                exe,
                cwd,
                cmdline: argv,
                args,
                uptime_secs,
                rss_kb,
                threads,
                cpu_percent,
            });
        }
        self.prev_ticks.retain(|pid, _| seen.contains(pid));
        qemu.sort_by_key(|p| p.pid);
        ProcScan { qemu }
    }
}

/// (utime+stime, starttime) in Ticks
fn read_stat(base: &Path) -> (u64, u64) {
    let Ok(s) = fs::read_to_string(base.join("stat")) else { return (0, 0) };
    let Some(close) = s.rfind(')') else { return (0, 0) };
    let rest: Vec<&str> = s[close + 1..].split_whitespace().collect();
    let f = |i: usize| rest.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (f(11) + f(12), f(19))
}

fn read_status(base: &Path) -> (u64, u32) {
    let Ok(s) = fs::read_to_string(base.join("status")) else { return (0, 0) };
    let mut rss = 0;
    let mut thr = 0;
    for l in s.lines() {
        if let Some(v) = l.strip_prefix("VmRSS:") {
            rss = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
        } else if let Some(v) = l.strip_prefix("Threads:") {
            thr = v.trim().parse().unwrap_or(0);
        }
    }
    (rss, thr)
}

// ---------------------------------------------------------------------------
// Ordner durchsuchen

#[derive(Clone, Default)]
pub struct FolderScan {
    pub vms: Vec<Vm>,
    pub loose_disks: Vec<PathBuf>,
}

pub fn scan_folders(cfg: &Config) -> FolderScan {
    let mut out = FolderScan::default();
    let mut seen_dirs = HashSet::new();
    for dir in cfg.search_paths() {
        if !dir.is_dir() {
            continue;
        }
        walk(&dir, 0, cfg.scan_depth.max(1), &mut out, &mut seen_dirs);
    }
    // libvirt-XML
    let mut xml_dirs = vec![];
    if let Some(c) = dirs::config_dir() {
        xml_dirs.push(c.join("libvirt/qemu"));
    }
    xml_dirs.push(PathBuf::from("/etc/libvirt/qemu"));
    for d in xml_dirs {
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("xml") {
                    if let Some(vm) = build_libvirt_vm(&p) {
                        out.vms.push(vm);
                    }
                }
            }
        }
    }
    out
}

fn walk(dir: &Path, depth: usize, max: usize, out: &mut FolderScan, seen: &mut HashSet<PathBuf>) {
    let c = canon(dir);
    if !seen.insert(c.clone()) {
        return;
    }
    if depth == 0 || depth <= max {
        // VirtualBox-VMs gehören nicht hierher: Ordner samt Inhalt überspringen
        if is_virtualbox_folder(dir) {
            return;
        }
        if is_qemu_vm_folder(dir) {
            out.vms.push(build_folder_vm(dir));
            return;
        }
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if depth < max && !matches!(name.as_str(), "snapshots" | "node_modules" | "target" | "proc") {
                walk(&p, depth + 1, max, out, seen);
            }
        } else if is_disk_image(&p) && !name.ends_with(".vdi") {
            out.loose_disks.push(p);
        } else if name.ends_with(".conf") {
            if let Some(vm) = build_quickemu_vm(&p) {
                out.vms.push(vm);
            }
        }
    }
}

/// Typische Kennzeichen eines QEMU-VM-Ordners.
pub fn is_qemu_vm_folder(dir: &Path) -> bool {
    if is_virtualbox_folder(dir) {
        return false;
    }
    let has = |n: &str| dir.join(n).exists();
    if has("start.sh") || has("monitor.sock") || has("qemu.pid") || has("qemu.log") || has("disk.qcow2") {
        return true;
    }
    if has("vmctl") {
        return true;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("OVMF_VARS") {
                return true;
            }
        }
    }
    false
}

/// Liegt hier eine VirtualBox-VM (.vbox-Datei bis zwei Ebenen tief oder ein vmctl, das VBoxManage
/// steuert)? Solche Ordner zeigt die App nicht an: Sonst sähe etwa ein vmctl für VirtualBox wie
/// eine QEMU-VM aus, und „Starten“ würde die VirtualBox-VM starten.
fn is_virtualbox_folder(dir: &Path) -> bool {
    let has_vbox = |d: &Path| {
        fs::read_dir(d)
            .map(|rd| rd.flatten().any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("vbox")))
            .unwrap_or(false)
    };
    if has_vbox(dir) {
        return true;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        if rd.flatten().map(|e| e.path()).any(|p| p.is_dir() && has_vbox(&p)) {
            return true;
        }
    }
    fs::read_to_string(dir.join("vmctl")).is_ok_and(|s| s.contains("VBoxManage") && !s.contains("qemu-system"))
}

fn file_if(p: PathBuf) -> Option<PathBuf> {
    p.is_file().then_some(p)
}

fn common_folder_bits(vm: &mut Vm, dir: &Path) {
    vm.folder = Some(dir.to_path_buf());
    vm.agents_md = file_if(dir.join("AGENTS.md")).or_else(|| file_if(dir.join("README.md")));
    vm.credentials = file_if(dir.join("CREDENTIALS.txt"));
    vm.ssh_key = file_if(dir.join("ssh/id_ed25519")).or_else(|| file_if(dir.join("ssh/id_rsa")));
    vm.ssh_known_hosts = file_if(dir.join("ssh/known_hosts"));
    vm.snapshots_dir = Some(dir.join("snapshots")).filter(|p| p.is_dir());
    if let Some(md) = &vm.agents_md {
        if let Ok(text) = fs::read_to_string(md) {
            let (title, facts) = parse_agents_md(&text);
            vm.description = title;
            vm.facts = facts;
        }
    }
}

pub fn build_folder_vm(dir: &Path) -> Vm {
    let dir = canon(dir);
    let folder_name = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut vm = Vm::new(format!("dir:{}", dir.display()), folder_name.clone(), VmKind::Folder);
    common_folder_bits(&mut vm, &dir);
    vm.vmctl = file_if(dir.join("vmctl"));
    vm.start_sh = file_if(dir.join("start.sh"));
    vm.log = file_if(dir.join("qemu.log"));
    if let Some(sh) = &vm.start_sh {
        if let Some(a) = parse_start_script(sh, &dir) {
            vm.cfg = a;
        }
    }
    // Monitor-Socket und pidfile auch ohne start.sh erwarten
    if vm.cfg.monitor.is_none() && dir.join("monitor.sock").exists() {
        vm.cfg.monitor = Some(dir.join("monitor.sock"));
    }
    if vm.cfg.pidfile.is_none() && dir.join("qemu.pid").exists() {
        vm.cfg.pidfile = Some(dir.join("qemu.pid"));
    }
    if vm.cfg.ovmf_vars.is_none() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("OVMF_VARS") {
                    vm.cfg.ovmf_vars = Some(e.path());
                    break;
                }
            }
        }
    }
    if vm.cfg.firmware == Firmware::Unknown && vm.cfg.ovmf_vars.is_some() {
        vm.cfg.firmware = Firmware::Uefi { secure_boot: false };
    }
    // Platten: aus start.sh + Abbilder direkt im Ordner
    let mut disks: Vec<DiskRef> = vm.cfg.disks.iter().filter(|d| !d.cdrom).cloned().collect();
    vm.isos = vm.cfg.disks.iter().filter(|d| d.cdrom).map(|d| d.path.clone()).collect();
    if let Ok(rd) = fs::read_dir(&dir) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_disk_image(p)).collect();
        files.sort();
        for f in files {
            if !disks.iter().any(|d| canon(&d.path) == canon(&f)) {
                disks.push(DiskRef { path: f, format: None, interface: None, cdrom: false });
            }
        }
    }
    vm.disks = disks;
    // Name: -name aus start.sh, sonst Name aus AGENTS.md-Titel "(NAME)", sonst Ordnername
    if let Some(n) = vm.cfg.name.clone() {
        vm.name = n;
    } else if let Some(n) = vm.description.as_ref().and_then(|d| paren_name(d)) {
        vm.name = n;
    }
    if let Some(d) = vm.description.take() {
        vm.description = Some(clean_title(&d, &vm.name));
    }
    fill_from_facts(&mut vm);
    vm
}

fn build_quickemu_vm(conf: &Path) -> Option<Vm> {
    let text = fs::read_to_string(conf).ok()?;
    if !text.contains("guest_os=") {
        return None;
    }
    let base = conf.parent()?.to_path_buf();
    let get = |k: &str| {
        text.lines().find_map(|l| {
            let l = l.trim();
            l.strip_prefix(&format!("{k}=")).map(|v| v.trim_matches('"').to_string())
        })
    };
    let name = conf.file_stem()?.to_string_lossy().into_owned();
    let mut vm = Vm::new(format!("conf:{}", canon(conf).display()), name.clone(), VmKind::Quickemu);
    vm.conf = Some(conf.to_path_buf());
    vm.description = get("guest_os").map(|g| format!("quickemu-Gast ({g})"));
    let vmdir = base.join(&name);
    if let Some(d) = get("disk_img") {
        vm.disks.push(DiskRef { path: base.join(d), format: None, interface: None, cdrom: false });
    } else if vmdir.join("disk.qcow2").exists() {
        vm.disks.push(DiskRef { path: vmdir.join("disk.qcow2"), format: None, interface: None, cdrom: false });
    }
    if let Some(iso) = get("iso") {
        vm.isos.push(base.join(iso));
    }
    vm.cfg.mem_mb = get("ram").and_then(|r| cmdline::parse_mem_mb(&r));
    vm.cfg.cpus = get("cpu_cores").and_then(|c| c.parse().ok());
    vm.cfg.firmware = match get("boot").as_deref() {
        Some("legacy") => Firmware::Bios,
        _ => Firmware::Uefi { secure_boot: get("secureboot").as_deref() == Some("on") },
    };
    if let Some(p) = get("ssh_port").and_then(|p| p.parse().ok()) {
        vm.cfg.ports.push(PortFwd { proto: "tcp".into(), host_addr: "127.0.0.1".into(), host_port: p, guest_port: 22 });
    }
    if vmdir.is_dir() {
        vm.folder = Some(vmdir.clone());
        vm.log = file_if(vmdir.join(format!("{name}.log")));
    }
    Some(vm)
}

fn build_libvirt_vm(xml: &Path) -> Option<Vm> {
    let x = fs::read_to_string(xml).ok()?;
    if !x.contains("<domain") {
        return None;
    }
    let name = tag_text(&x, "name").unwrap_or_else(|| xml.file_stem().unwrap().to_string_lossy().into_owned());
    let mut vm = Vm::new(format!("xml:{}", xml.display()), name, VmKind::Libvirt);
    vm.conf = Some(xml.to_path_buf());
    vm.description = tag_text(&x, "description").or(Some("libvirt-Domain (virsh nicht installiert)".into()));
    let mem = tag_text(&x, "memory").and_then(|v| v.parse::<u64>().ok());
    let unit = xml_attr(&x, "<memory", "unit").unwrap_or_else(|| "KiB".into());
    vm.cfg.mem_mb = mem.map(|m| match unit.as_str() {
        "MiB" | "M" => m,
        "GiB" | "G" => m * 1024,
        "bytes" | "b" => m / 1024 / 1024,
        _ => m / 1024,
    });
    vm.cfg.cpus = tag_text(&x, "vcpu").and_then(|v| v.parse().ok());
    vm.cfg.firmware = if x.contains("<loader") || x.contains("firmware='efi'") || x.contains("firmware=\"efi\"") {
        Firmware::Uefi { secure_boot: x.contains("secure='yes'") || x.contains("secure=\"yes\"") }
    } else {
        Firmware::Bios
    };
    let mut rest = x.as_str();
    while let Some(i) = rest.find("<disk ") {
        rest = &rest[i + 6..];
        let end = rest.find("</disk>").unwrap_or(rest.len());
        let block = &rest[..end];
        let is_cd = block.starts_with("type='file' device='cdrom'") || block.contains("device='cdrom'") || block.contains("device=\"cdrom\"");
        if let Some(f) = xml_attr(block, "<source", "file") {
            if is_cd {
                vm.isos.push(PathBuf::from(f));
            } else {
                vm.disks.push(DiskRef { path: PathBuf::from(f), format: xml_attr(block, "<driver", "type"), interface: None, cdrom: false });
            }
        }
    }
    Some(vm)
}

fn build_loose_vm(disk: &Path) -> Vm {
    let name = disk.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut vm = Vm::new(format!("disk:{}", canon(disk).display()), name, VmKind::LooseDisk);
    vm.description = Some("Loses Plattenabbild ohne Startskript".into());
    vm.disks.push(DiskRef { path: disk.to_path_buf(), format: None, interface: None, cdrom: false });
    vm.folder = disk.parent().map(Path::to_path_buf);
    vm
}

fn build_process_vm(p: &ProcInfo) -> Vm {
    let name = p
        .args
        .name
        .clone()
        .or_else(|| p.args.disks.iter().find(|d| !d.cdrom).and_then(|d| d.path.file_stem()).map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| format!("QEMU {}", p.pid));
    let mut vm = Vm::new(format!("pid:{}", p.pid), name, VmKind::Process);
    vm.description = Some("Laufender QEMU-Prozess ohne VM-Ordner".into());
    vm.disks = p.args.disks.iter().filter(|d| !d.cdrom).cloned().collect();
    vm.isos = p.args.disks.iter().filter(|d| d.cdrom).map(|d| d.path.clone()).collect();
    vm.cfg = p.args.clone();
    vm
}

// ---------------------------------------------------------------------------
// AGENTS.md

/// Titel (erste Überschrift) und Eckdaten-Tabelle. Zeilen mit Kennwort/Passwort werden ausgelassen.
pub fn parse_agents_md(text: &str) -> (Option<String>, Vec<(String, String)>) {
    let title = text
        .lines()
        .find(|l| l.starts_with("# "))
        .map(|l| l.trim_start_matches("# ").trim().to_string());
    let mut facts = Vec::new();
    let mut in_section = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with("## ") {
            let h = t.to_lowercase();
            in_section = h.contains("eckdaten") || h.contains("übersicht") || h.contains("daten");
            continue;
        }
        if !in_section || !t.starts_with('|') {
            continue;
        }
        let cells: Vec<String> = t.trim_matches('|').split('|').map(|c| c.trim().replace('`', "").replace("**", "")).collect();
        if cells.len() < 2 || cells[0].is_empty() || cells[0].chars().all(|c| c == '-' || c == ':') {
            continue;
        }
        let k = cells[0].to_lowercase();
        if k.contains("kennwort") || k.contains("passwort") || k.contains("password") {
            continue;
        }
        facts.push((cells[0].clone(), cells[1..].join(" | ")));
    }
    (title, facts)
}

fn paren_name(title: &str) -> Option<String> {
    let s = title.find('(')?;
    let e = title[s..].find(')')? + s;
    let inner = title[s + 1..e].trim();
    (!inner.is_empty() && !inner.contains(' ')).then(|| inner.to_string())
}

fn clean_title(title: &str, name: &str) -> String {
    let mut t = title.to_string();
    for sep in [" – ", " — ", " - "] {
        if let Some(i) = t.find(sep) {
            t.truncate(i);
        }
    }
    t = t.replace(&format!("({name})"), "");
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Ports, RAM und CPUs aus den Eckdaten ergänzen, wenn sonst nichts bekannt ist.
fn fill_from_facts(vm: &mut Vm) {
    for (k, v) in vm.facts.clone() {
        let kl = k.to_lowercase();
        if (kl.contains("zugäng") || kl.contains("ports") || kl.contains("zugriff")) && vm.cfg.ports.is_empty() {
            let toks: Vec<&str> = v.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()).collect();
            for w in toks.windows(2) {
                let guest = match w[0].to_uppercase().as_str() {
                    "SSH" => 22,
                    "RDP" => 3389,
                    "HTTP" => 80,
                    "HTTPS" => 443,
                    "VNC" => 5900,
                    _ => continue,
                };
                let addr = w[1].trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/');
                if let Some((h, p)) = addr.rsplit_once(':') {
                    if let Ok(port) = p.parse() {
                        vm.cfg.ports.push(PortFwd { proto: "tcp".into(), host_addr: h.into(), host_port: port, guest_port: guest });
                    }
                }
            }
        }
        if kl.contains("ressourcen") {
            let toks: Vec<&str> = v.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()).collect();
            for w in toks.windows(2) {
                let n: Option<f64> = w[0].replace(',', ".").parse().ok();
                let unit = w[1].to_lowercase();
                if let Some(n) = n {
                    if unit.starts_with("vcpu") || unit.starts_with("cpu") || unit.starts_with("kern") {
                        vm.cfg.cpus.get_or_insert(n as u32);
                    } else if unit == "gb" || unit == "gib" {
                        vm.cfg.mem_mb.get_or_insert((n * 1024.0) as u64);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Kleine XML-Helfer (ohne Parser-Abhängigkeit)

fn tag_text(x: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let i = x.find(&open)?;
    let rest = &x[i + open.len()..];
    let gt = rest.find('>')?;
    let body = &rest[gt + 1..];
    let end = body.find(&format!("</{tag}>"))?;
    Some(body[..end].trim().to_string())
}

fn xml_attr(x: &str, tag_start: &str, attr: &str) -> Option<String> {
    let i = x.find(tag_start)?;
    let rest = &x[i..];
    let end = rest.find('>')?;
    attr_in(&rest[..end], attr)
}

fn attr_in(s: &str, attr: &str) -> Option<String> {
    let end = s.find('>').unwrap_or(s.len());
    let s = &s[..end];
    for q in ['"', '\''] {
        let pat = format!("{attr}={q}");
        if let Some(i) = s.find(&pat) {
            let r = &s[i + pat.len()..];
            let e = r.find(q)?;
            return Some(r[..e].to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Zusammenführen

fn read_pidfile(p: &Path) -> Option<u32> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// Punkte, wie gut ein Prozess zu einer VM passt (0 = gar nicht).
fn match_score(vm: &Vm, p: &ProcInfo, disk_canon: &HashMap<PathBuf, PathBuf>) -> u32 {
    let c = |path: &Path| disk_canon.get(path).cloned().unwrap_or_else(|| canon(path));
    if let Some(folder) = &vm.folder {
        if vm.kind == VmKind::Folder {
            if let Some(m) = &p.args.monitor {
                if m.parent().map(canon).as_deref() == Some(folder.as_path()) {
                    return 100;
                }
            }
            if let Some(pf) = &vm.cfg.pidfile {
                if read_pidfile(pf) == Some(p.pid) {
                    return 95;
                }
            }
            if let Some(pf) = &p.args.pidfile {
                if pf.parent().map(canon).as_deref() == Some(folder.as_path()) {
                    return 90;
                }
            }
        }
    }
    let vm_disks: HashSet<PathBuf> = vm.disks.iter().map(|d| c(&d.path)).collect();
    if p.args.disks.iter().filter(|d| !d.cdrom).any(|d| vm_disks.contains(&c(&d.path))) {
        return 80;
    }
    if let (Some(want), Some(got)) = (&vm.cfg.proc_name, &p.args.proc_name) {
        if want == got {
            return 70;
        }
    }
    if vm.kind == VmKind::Libvirt && p.args.name.as_deref() == Some(vm.name.as_str()) {
        return 60;
    }
    if vm.kind == VmKind::Folder && vm.folder.as_deref() == Some(canon(&p.cwd).as_path()) {
        return 50;
    }
    0
}

pub fn assemble(scan: &FolderScan, procs: &ProcScan) -> Vec<Vm> {
    let mut vms = scan.vms.clone();
    // Gleiche Ordner (z. B. über zwei Suchpfade) nur einmal
    let mut ids = HashSet::new();
    vms.retain(|v| ids.insert(v.id.clone()));

    // Lose Abbilder: nicht, wenn sie schon zu einer VM gehören
    let mut owned: HashSet<PathBuf> = HashSet::new();
    for v in &vms {
        for d in &v.disks {
            owned.insert(canon(&d.path));
        }
    }
    let vm_folders: Vec<PathBuf> = vms.iter().filter(|v| v.kind != VmKind::LooseDisk).filter_map(|v| v.folder.clone()).collect();
    for d in &scan.loose_disks {
        let cd = canon(d);
        if owned.contains(&cd) || vm_folders.iter().any(|f| cd.starts_with(f)) {
            continue;
        }
        owned.insert(cd);
        vms.push(build_loose_vm(d));
    }

    // Prozesse zuordnen
    let mut disk_canon: HashMap<PathBuf, PathBuf> = HashMap::new();
    for v in &vms {
        for d in &v.disks {
            disk_canon.entry(d.path.clone()).or_insert_with(|| canon(&d.path));
        }
    }
    for p in &procs.qemu {
        let best = vms
            .iter()
            .enumerate()
            .filter(|(_, v)| v.proc.is_none())
            .map(|(i, v)| (i, match_score(v, p, &disk_canon)))
            .filter(|(_, s)| *s > 0)
            .max_by_key(|(_, s)| *s);
        match best {
            Some((i, _)) => {
                if vms[i].kind == VmKind::LooseDisk {
                    vms[i].description = Some("Plattenabbild, läuft in einem QEMU-Prozess".into());
                }
                vms[i].proc = Some(p.clone());
            }
            None => {
                // Ordner aus Monitor-Socket, pidfile oder Arbeitsverzeichnis ableiten
                let home = dirs::home_dir().unwrap_or_default();
                let candidates = [
                    p.args.monitor.as_ref().and_then(|m| m.parent()).map(Path::to_path_buf),
                    p.args.pidfile.as_ref().and_then(|m| m.parent()).map(Path::to_path_buf),
                    Some(p.cwd.clone()).filter(|c| *c != home && c != Path::new("/")),
                ];
                let folder = candidates.into_iter().flatten().find(|d| is_qemu_vm_folder(d));
                let mut vm = match folder {
                    Some(f) => build_folder_vm(&f),
                    None => build_process_vm(p),
                };
                if vms.iter().any(|v| v.id == vm.id) {
                    vm = build_process_vm(p);
                }
                vm.proc = Some(p.clone());
                vms.push(vm);
            }
        }
    }

    vms.sort_by(|a, b| {
        group(a).cmp(&group(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    vms
}

pub fn group(v: &Vm) -> u8 {
    match v.kind {
        VmKind::Folder | VmKind::Quickemu | VmKind::Libvirt | VmKind::Process => 0,
        VmKind::LooseDisk => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents() {
        let md = "# Windows Server 2025 VM mit IIS (WS2025-IIS) – Bedienung für Agents\n\n## Eckdaten\n\n| | |\n|---|---|\n| Rechnername | `WS2025-IIS` |\n| Ressourcen | 4 vCPUs, 4 GB RAM |\n| Zugänge vom Host | SSH `127.0.0.1:2223`, RDP `127.0.0.1:33891`, HTTP `127.0.0.1:8080` |\n| Kennwort | geheim |\n";
        let (t, f) = parse_agents_md(md);
        assert_eq!(paren_name(t.as_deref().unwrap()).as_deref(), Some("WS2025-IIS"));
        assert_eq!(clean_title(t.as_deref().unwrap(), "WS2025-IIS"), "Windows Server 2025 VM mit IIS");
        assert_eq!(f.len(), 3);
        let mut vm = Vm::new("x".into(), "x".into(), VmKind::Folder);
        vm.facts = f;
        fill_from_facts(&mut vm);
        assert_eq!(vm.cfg.ports.len(), 3);
        assert_eq!(vm.cfg.cpus, Some(4));
        assert_eq!(vm.cfg.mem_mb, Some(4096));
    }
}
