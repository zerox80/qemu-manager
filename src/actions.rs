//! Aktionen: Start/Stopp/Snapshots über vmctl (sonst Monitor/qemu-img), RDP, SSH, Ordner öffnen.
//!
//! Kennwörter aus CREDENTIALS.txt werden nur für xfreerdp gelesen und ausschließlich über
//! stdin (/args-from:stdin) übergeben – nie auf der Befehlszeile, nie in Logs.

use crate::config::Config;
use crate::model::{Vm, VmKind};
use crate::monitor;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Start,
    Stop,
    Kill,
    Pause,
    Resume,
    CtrlAltDel,
    SnapCreate(String),
    SnapRestore(String),
    SnapDelete(String),
    Rdp,
    Ssh,
    OpenFolder,
}

impl Action {
    pub fn label(&self) -> String {
        match self {
            Action::Start => "Starten".into(),
            Action::Stop => "Herunterfahren".into(),
            Action::Kill => "Ausschalten".into(),
            Action::Pause => "Pausieren".into(),
            Action::Resume => "Fortsetzen".into(),
            Action::CtrlAltDel => "Strg+Alt+Entf".into(),
            Action::SnapCreate(n) => format!("Snapshot erstellen „{n}“"),
            Action::SnapRestore(n) => format!("Snapshot wiederherstellen „{n}“"),
            Action::SnapDelete(n) => format!("Snapshot löschen „{n}“"),
            Action::Rdp => "RDP öffnen".into(),
            Action::Ssh => "SSH-Terminal".into(),
            Action::OpenFolder => "Ordner öffnen".into(),
        }
    }

    /// Ändert die Aktion den Zustand der VM (→ danach neu scannen)?
    pub fn changes_state(&self) -> bool {
        !matches!(self, Action::Rdp | Action::Ssh | Action::OpenFolder | Action::CtrlAltDel)
    }
}

pub struct Event {
    pub vm_id: String,
    pub vm_name: String,
    pub label: String,
    pub ok: bool,
    pub output: String,
    pub done: bool,
    pub refresh: bool,
}

// ---------------------------------------------------------------------------
// Werkzeuge

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

#[derive(Clone, Debug, Default)]
pub struct Tools {
    pub xfreerdp: Option<PathBuf>,
    pub terminal: Option<Vec<String>>,
    pub quickemu: Option<PathBuf>,
}

impl Tools {
    pub fn detect(cfg: &Config) -> Tools {
        let terminal = if !cfg.terminal.trim().is_empty() {
            Some(cfg.terminal.split_whitespace().map(str::to_string).collect())
        } else {
            const CANDIDATES: &[(&str, &[&str])] = &[
                ("kgx", &["--"]),
                ("ptyxis", &["--"]),
                ("gnome-terminal", &["--"]),
                ("konsole", &["-e"]),
                ("xfce4-terminal", &["-x"]),
                ("foot", &[]),
                ("kitty", &[]),
                ("alacritty", &["-e"]),
                ("wezterm", &["start", "--"]),
                ("xterm", &["-e"]),
            ];
            CANDIDATES.iter().find_map(|(bin, args)| {
                which(bin).map(|_| {
                    let mut v = vec![bin.to_string()];
                    v.extend(args.iter().map(|s| s.to_string()));
                    v
                })
            })
        };
        Tools {
            xfreerdp: which("xfreerdp3").or_else(|| which("xfreerdp")).or_else(|| which("sdl-freerdp")),
            terminal,
            quickemu: which("quickemu"),
        }
    }
}

// ---------------------------------------------------------------------------
// Zugangsdaten

pub struct Creds {
    pub user: Option<String>,
    password: Option<String>,
}

impl std::fmt::Debug for Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Creds").field("user", &self.user).field("password", &"***").finish()
    }
}

pub fn read_creds(path: &Path) -> Creds {
    let mut c = Creds { user: None, password: None };
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            let k = k.trim().to_lowercase();
            let v = v.trim();
            if matches!(k.as_str(), "benutzer" | "benutzername" | "user" | "username" | "login") {
                c.user = v.split_whitespace().next().map(str::to_string);
            } else if matches!(k.as_str(), "kennwort" | "passwort" | "password" | "pass") {
                c.password = Some(v.to_string());
            }
        }
    }
    c
}

/// Benutzername für SSH/RDP (nie das Kennwort).
pub fn login_user(vm: &Vm) -> Option<String> {
    vm.credentials.as_deref().and_then(|p| read_creds(p).user)
}

// ---------------------------------------------------------------------------

fn tail(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &s[start..])
}

fn run_capture(mut cmd: Command, timeout: Duration) -> (bool, String) {
    match crate::qemuimg::run_with_timeout(&mut cmd, timeout) {
        Ok((ok, out, err)) => {
            let mut s = out;
            if !err.trim().is_empty() {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&err);
            }
            (ok, tail(s.trim(), 6000))
        }
        Err(e) => (false, e),
    }
}

fn vmctl(vm: &Vm, args: &[&str], timeout: Duration) -> Option<(bool, String)> {
    let v = vm.vmctl.as_ref()?;
    let mut cmd = Command::new(v);
    cmd.args(args);
    if let Some(f) = &vm.folder {
        cmd.current_dir(f);
    }
    Some(run_capture(cmd, timeout))
}

fn mon(vm: &Vm, cmd: &str) -> (bool, String) {
    match vm.monitor().or(vm.cfg.monitor.as_ref()) {
        Some(m) => match monitor::command(m, cmd) {
            Ok(out) => (true, if out.is_empty() { format!("Monitor: {cmd}") } else { out }),
            Err(e) => (false, e),
        },
        None => (false, "Kein Monitor-Socket bekannt".into()),
    }
}

fn spawn_detached(mut cmd: Command) -> Result<u32, String> {
    cmd.stdin(Stdio::null()).process_group(0);
    cmd.spawn().map(|c| c.id()).map_err(|e| e.to_string())
}

fn valid_snap(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Startet die Aktion in einem eigenen Thread. Ergebnis kommt über `tx`.
pub fn run(vm: Vm, action: Action, cfg: Config, tools: Tools, tx: Sender<Event>, ctx: egui::Context) {
    let label = action.label();
    let _ = tx.send(Event {
        vm_id: vm.id.clone(),
        vm_name: vm.name.clone(),
        label: label.clone(),
        ok: true,
        output: String::new(),
        done: false,
        refresh: false,
    });
    std::thread::spawn(move || {
        let (ok, output) = execute(&vm, &action, &cfg, &tools);
        let _ = tx.send(Event {
            vm_id: vm.id.clone(),
            vm_name: vm.name.clone(),
            label,
            ok,
            output,
            done: true,
            refresh: action.changes_state(),
        });
        ctx.request_repaint();
    });
}

fn execute(vm: &Vm, action: &Action, cfg: &Config, tools: &Tools) -> (bool, String) {
    let long = Duration::from_secs(240);
    let short = Duration::from_secs(60);
    match action {
        Action::Start => {
            if let Some(r) = vmctl(vm, &["start"], short) {
                return r;
            }
            if let (Some(sh), Some(folder)) = (&vm.start_sh, &vm.folder) {
                let log = std::fs::File::create(folder.join("qemu.log"));
                let mut cmd = Command::new(sh);
                cmd.current_dir(folder);
                match log {
                    Ok(f) => {
                        let f2 = f.try_clone().ok();
                        cmd.stdout(f);
                        if let Some(f2) = f2 {
                            cmd.stderr(f2);
                        }
                    }
                    Err(_) => {
                        cmd.stdout(Stdio::null()).stderr(Stdio::null());
                    }
                }
                return match spawn_detached(cmd) {
                    Ok(pid) => (true, format!("start.sh gestartet (PID {pid}), Ausgabe in qemu.log")),
                    Err(e) => (false, format!("start.sh: {e}")),
                };
            }
            if vm.kind == VmKind::Quickemu {
                if let (Some(q), Some(conf)) = (&tools.quickemu, &vm.conf) {
                    let mut cmd = Command::new(q);
                    cmd.arg("--vm").arg(conf);
                    if let Some(d) = conf.parent() {
                        cmd.current_dir(d);
                    }
                    cmd.stdout(Stdio::null()).stderr(Stdio::null());
                    return match spawn_detached(cmd) {
                        Ok(pid) => (true, format!("quickemu gestartet (PID {pid})")),
                        Err(e) => (false, e),
                    };
                }
                return (false, "quickemu ist nicht installiert".into());
            }
            (false, "Keine Startmöglichkeit (kein vmctl, kein start.sh)".into())
        }
        Action::Stop => {
            if let Some(r) = vmctl(vm, &["stop"], long) {
                return r;
            }
            mon(vm, "system_powerdown")
        }
        Action::Kill => {
            if let Some(r) = vmctl(vm, &["kill"], short) {
                return r;
            }
            let (ok, out) = mon(vm, "quit");
            if ok {
                return (true, "VM hart beendet (Monitor: quit)".into());
            }
            if let Some(p) = &vm.proc {
                let mut cmd = Command::new("kill");
                cmd.arg("-TERM").arg(p.pid.to_string());
                let (ok2, out2) = run_capture(cmd, short);
                return (ok2, if ok2 { format!("SIGTERM an PID {}", p.pid) } else { out2 });
            }
            (false, out)
        }
        Action::Pause => mon(vm, "stop"),
        Action::Resume => mon(vm, "cont"),
        Action::CtrlAltDel => mon(vm, "sendkey ctrl-alt-delete"),
        Action::SnapCreate(n) | Action::SnapRestore(n) | Action::SnapDelete(n) => {
            if !valid_snap(n) {
                return (false, "Snapshot-Name: nur Buchstaben, Ziffern, . _ -".into());
            }
            let verb = match action {
                Action::SnapCreate(_) => "create",
                Action::SnapRestore(_) => "restore",
                _ => "delete",
            };
            if let Some(r) = vmctl(vm, &["snapshot", verb, n], long) {
                return r;
            }
            if vm.is_running() {
                return (false, "Die VM läuft. Snapshots nur bei ausgeschalteter VM.".into());
            }
            let Some(disk) = vm.disks.first() else {
                return (false, "Keine Platte".into());
            };
            let flag = match verb {
                "create" => "-c",
                "restore" => "-a",
                _ => "-d",
            };
            let mut cmd = Command::new("qemu-img");
            cmd.arg("snapshot").arg(flag).arg(n).arg(&disk.path);
            let (ok, out) = run_capture(cmd, long);
            (ok, if ok && out.is_empty() { format!("Snapshot {verb}: {n}") } else { out })
        }
        Action::Rdp => rdp(vm, cfg, tools),
        Action::Ssh => ssh(vm, tools),
        Action::OpenFolder => {
            let Some(f) = &vm.folder else { return (false, "Kein Ordner".into()) };
            let mut cmd = Command::new("xdg-open");
            cmd.arg(f).stdout(Stdio::null()).stderr(Stdio::null());
            match spawn_detached(cmd) {
                Ok(_) => (true, format!("{} geöffnet", f.display())),
                Err(e) => (false, e),
            }
        }
    }
}

fn rdp(vm: &Vm, cfg: &Config, tools: &Tools) -> (bool, String) {
    let Some(bin) = &tools.xfreerdp else {
        return (false, "xfreerdp ist nicht installiert".into());
    };
    let Some(port) = vm.port_for(3389) else {
        return (false, "Kein RDP-Port weitergeleitet".into());
    };
    let creds = vm.credentials.as_deref().map(read_creds);
    let user = creds.as_ref().and_then(|c| c.user.clone()).unwrap_or_else(|| "Administrator".into());
    let mut args: Vec<String> = vec![
        format!("/v:{}", port.host()),
        format!("/u:{user}"),
        "/cert:ignore".into(),
        "+dynamic-resolution".into(),
        "+clipboard".into(),
        "/size:1600x900".into(),
        format!("/t:{} (RDP)", vm.name),
    ];
    args.extend(cfg.rdp_extra_args.split_whitespace().map(str::to_string));
    let shown = format!("{} {}", bin.display(), args.join(" "));
    let pw = if cfg.rdp_pass_password { creds.and_then(|c| c.password) } else { None };

    let mut cmd = Command::new(bin);
    cmd.stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0);
    let child = if let Some(pw) = pw {
        // Alle Argumente über stdin, damit das Kennwort nicht in /proc/*/cmdline steht
        cmd.arg("/args-from:stdin").stdin(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return (false, format!("xfreerdp: {e}")),
        };
        if let Some(mut stdin) = child.stdin.take() {
            let mut payload = args.join("\n");
            payload.push_str("\n/p:");
            payload.push_str(&pw);
            payload.push('\n');
            let _ = stdin.write_all(payload.as_bytes());
        }
        child
    } else {
        cmd.args(&args).stdin(Stdio::null());
        match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return (false, format!("xfreerdp: {e}")),
        }
    };
    // Kurz warten: scheitert die Verbindung sofort, die letzten Fehlerzeilen zeigen
    let mut child = child;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(Some(st)) = child.try_wait() {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                use std::io::Read;
                let _ = e.read_to_string(&mut err);
            }
            let lines: Vec<&str> = err.lines().filter(|l| !l.to_lowercase().contains("/p:")).collect();
            let msg = lines[lines.len().saturating_sub(6)..].join("\n");
            return (st.success(), format!("{shown}\nxfreerdp beendet ({st})\n{msg}"));
        }
    }
    // stderr weiter leeren, damit xfreerdp nicht blockiert
    if let Some(mut e) = child.stderr.take() {
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut e, &mut std::io::sink());
        });
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    (
        true,
        format!(
            "{shown}{}",
            if cfg.rdp_pass_password && vm.credentials.is_some() { "  (Kennwort über stdin)" } else { "" }
        ),
    )
}

fn ssh(vm: &Vm, tools: &Tools) -> (bool, String) {
    let Some(term) = &tools.terminal else {
        return (false, "Kein Terminal gefunden (in den Einstellungen festlegen)".into());
    };
    let mut inner: Vec<String> = Vec::new();
    if let Some(v) = &vm.vmctl {
        inner.push(v.display().to_string());
        inner.push("ssh".into());
    }
    if inner.is_empty() {
        let Some(port) = vm.port_for(22) else {
            return (false, "Kein SSH-Port weitergeleitet".into());
        };
        inner.push("ssh".into());
        inner.push("-p".into());
        inner.push(port.host_port.to_string());
        if let Some(k) = &vm.ssh_key {
            inner.push("-i".into());
            inner.push(k.display().to_string());
            inner.push("-o".into());
            inner.push("IdentitiesOnly=yes".into());
        }
        if let Some(kh) = &vm.ssh_known_hosts {
            inner.push("-o".into());
            inner.push(format!("UserKnownHostsFile={}", kh.display()));
        }
        inner.push("-o".into());
        inner.push("StrictHostKeyChecking=accept-new".into());
        let host = if port.host_addr.is_empty() || port.host_addr == "0.0.0.0" { "127.0.0.1" } else { &port.host_addr };
        match login_user(vm) {
            Some(u) => inner.push(format!("{u}@{host}")),
            None => inner.push(host.to_string()),
        }
    }
    let mut cmd = Command::new(&term[0]);
    if term[0].ends_with("kgx") {
        cmd.arg("-T").arg(format!("SSH: {}", vm.name));
    }
    cmd.args(&term[1..]).args(&inner).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(f) = &vm.folder {
        cmd.current_dir(f);
    }
    let shown = format!("{} {}", term.join(" "), inner.join(" "));
    match spawn_detached(cmd) {
        Ok(_) => (true, shown),
        Err(e) => (false, format!("{shown}: {e}")),
    }
}
