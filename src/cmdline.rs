//! QEMU-Befehlszeilen und start.sh-Skripte auswerten.

use crate::model::{DiskRef, Firmware, PortFwd, QemuArgs};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DISK_EXTS: &[&str] = &["qcow2", "img", "raw", "vmdk", "vdi", "vhd", "vhdx", "qed"];

fn resolve(base: &Path, p: &str) -> PathBuf {
    let pb = PathBuf::from(p);
    if pb.is_absolute() { pb } else { base.join(pb) }
}

/// "a=1,b=2,flag" → Liste von (Schlüssel, Wert). ",," ist ein escaptes Komma.
pub fn split_opts(s: &str) -> Vec<(String, String)> {
    let protected = s.replace(",,", "\u{1}");
    protected
        .split(',')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let p = p.replace('\u{1}', ",");
            match p.split_once('=') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => (String::new(), p),
            }
        })
        .collect()
}

/// Wert zu `key`; der letzte gewinnt. `key == ""` liefert den impliziten Wert,
/// also den ersten Eintrag ohne `=` (z. B. den Pfad in `unix:PFAD,server,nowait`).
fn opt<'a>(opts: &'a [(String, String)], key: &str) -> Option<&'a str> {
    if key.is_empty() {
        return opts.first().filter(|(k, _)| k.is_empty()).map(|(_, v)| v.as_str());
    }
    opts.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// Speichergröße in MiB; QEMU nimmt ohne Einheit MiB an.
pub fn parse_mem_mb(s: &str) -> Option<u64> {
    let s = s.trim();
    let (num, unit) = match s.find(|c: char| !(c.is_ascii_digit() || c == '.')) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    };
    let n: f64 = num.parse().ok()?;
    let mb = match unit.to_ascii_lowercase().trim_end_matches(['b', 'i']) {
        "" | "m" => n,
        "g" => n * 1024.0,
        "t" => n * 1024.0 * 1024.0,
        "k" => n / 1024.0,
        _ => return None,
    };
    Some(mb.round() as u64)
}

fn parse_hostfwd(v: &str) -> Option<PortFwd> {
    // [tcp|udp]:[hostaddr]:hostport-[guestaddr]:guestport
    let (host, guest) = v.split_once('-')?;
    let hp: Vec<&str> = host.split(':').collect();
    let (proto, addr, port) = match hp.len() {
        3 => (hp[0], hp[1], hp[2]),
        2 => ("tcp", hp[0], hp[1]),
        1 => ("tcp", "", hp[0]),
        _ => return None,
    };
    let guest_port = guest.rsplit(':').next()?.parse().ok()?;
    Some(PortFwd {
        proto: if proto.is_empty() { "tcp".into() } else { proto.to_string() },
        host_addr: addr.to_string(),
        host_port: port.parse().ok()?,
        guest_port,
    })
}

fn is_firmware_path(p: &str) -> bool {
    let l = p.to_lowercase();
    l.contains("ovmf") || l.contains("edk2") || l.contains("aavmf") || l.ends_with(".fd")
}

fn firmware_from_code(p: &str) -> Firmware {
    let l = p.to_lowercase();
    Firmware::Uefi { secure_boot: l.contains("secboot") || l.contains(".ms.") || l.contains("secure") }
}

/// Wertet eine QEMU-Befehlszeile aus. `base` ist das Arbeitsverzeichnis für relative Pfade.
pub fn parse_qemu_args(args: &[String], base: &Path) -> QemuArgs {
    let mut a = QemuArgs::default();
    let mut chardevs: HashMap<String, PathBuf> = HashMap::new();
    let mut pending_mon: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    let get = |i: usize| args.get(i).map(|s| s.as_str()).unwrap_or("");

    while i < args.len() {
        let raw = args[i].as_str();
        let o = if raw.starts_with("--") { &raw[1..] } else { raw };
        let v = get(i + 1);
        let mut consumed = true;
        match o {
            "-name" => {
                for (k, val) in split_opts(v) {
                    match k.as_str() {
                        "" | "guest" => a.name = Some(val),
                        "process" => a.proc_name = Some(val),
                        _ => {}
                    }
                }
            }
            "-m" => {
                let opts = split_opts(v);
                let size = opt(&opts, "size").or_else(|| opt(&opts, ""));
                a.mem_mb = size.and_then(parse_mem_mb);
            }
            "-smp" => {
                let opts = split_opts(v);
                let cpus = opt(&opts, "")
                    .or_else(|| opt(&opts, "cpus"))
                    .and_then(|s| s.parse::<u32>().ok());
                a.cpus = cpus.or_else(|| {
                    let f = |k| opt(&opts, k).and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
                    let p = f("sockets") * f("dies") * f("clusters") * f("cores") * f("threads");
                    (p > 1).then_some(p)
                });
            }
            "-machine" | "-M" => {
                let opts = split_opts(v);
                a.machine = opt(&opts, "").or_else(|| opt(&opts, "type")).map(str::to_string);
                if let Some(acc) = opt(&opts, "accel") {
                    a.accel = Some(acc.to_string());
                }
            }
            "-accel" => {
                let opts = split_opts(v);
                if let Some(acc) = opt(&opts, "").or_else(|| opt(&opts, "accel")) {
                    a.accel = Some(acc.to_string());
                }
            }
            "-enable-kvm" => {
                a.accel = Some("kvm".into());
                consumed = false;
            }
            "-cpu" => a.cpu_model = v.split(',').next().map(str::to_string),
            "-display" => a.display = v.split(',').next().map(str::to_string),
            "-nographic" => {
                a.display = Some("keine (-nographic)".into());
                consumed = false;
            }
            "-vnc" => a.vnc = Some(v.to_string()),
            "-spice" => a.vnc = Some(format!("SPICE {v}")),
            "-vga" => a.vga = Some(v.to_string()),
            "-pidfile" => a.pidfile = Some(resolve(base, v)),
            "-bios" => {
                a.firmware = if is_firmware_path(v) { firmware_from_code(v) } else { Firmware::Bios };
            }
            "-drive" => {
                let opts = split_opts(v);
                let file = opt(&opts, "file").unwrap_or("");
                let iface = opt(&opts, "if");
                if iface == Some("pflash") {
                    let unit = opt(&opts, "unit").unwrap_or("0");
                    let ro = matches!(opt(&opts, "readonly"), Some("on" | "true" | "yes"));
                    if unit == "0" || ro || file.to_lowercase().contains("code") {
                        a.firmware = firmware_from_code(file);
                    } else if !file.is_empty() {
                        a.ovmf_vars = Some(resolve(base, file));
                        if a.firmware == Firmware::Unknown {
                            a.firmware = Firmware::Uefi { secure_boot: false };
                        }
                    }
                } else if !file.is_empty() {
                    let cdrom = opt(&opts, "media") == Some("cdrom")
                        || file.to_lowercase().ends_with(".iso");
                    a.disks.push(DiskRef {
                        path: resolve(base, file),
                        format: opt(&opts, "format").map(str::to_string),
                        interface: iface.map(str::to_string),
                        cdrom,
                    });
                }
            }
            "-blockdev" => {
                let file = if v.trim_start().starts_with('{') {
                    json_str(v, "filename")
                } else {
                    opt(&split_opts(v), "filename").map(str::to_string)
                };
                if let Some(file) = file {
                    let l = file.to_lowercase();
                    if is_firmware_path(&file) {
                        if l.contains("vars") {
                            a.ovmf_vars = Some(resolve(base, &file));
                        } else {
                            a.firmware = firmware_from_code(&file);
                        }
                    } else {
                        a.disks.push(DiskRef {
                            path: resolve(base, &file),
                            format: None,
                            interface: Some("blockdev".into()),
                            cdrom: l.ends_with(".iso"),
                        });
                    }
                }
            }
            "-hda" | "-hdb" | "-hdc" | "-hdd" | "-cdrom" | "-fda" => {
                a.disks.push(DiskRef {
                    path: resolve(base, v),
                    format: None,
                    interface: Some(o.trim_start_matches('-').into()),
                    cdrom: o == "-cdrom" || v.to_lowercase().ends_with(".iso"),
                });
            }
            "-netdev" | "-nic" | "-net" => {
                let opts = split_opts(v);
                for (k, val) in &opts {
                    if k == "hostfwd" {
                        if let Some(p) = parse_hostfwd(val) {
                            a.ports.push(p);
                        }
                    }
                }
                if o == "-nic" {
                    if let Some(m) = opt(&opts, "model") {
                        a.devices.push(m.to_string());
                    }
                }
            }
            "-device" => {
                let opts = split_opts(v);
                if let Some(d) = opt(&opts, "").or_else(|| opt(&opts, "driver")) {
                    if d.starts_with("tpm") {
                        a.tpm = true;
                    }
                    a.devices.push(d.to_string());
                }
            }
            "-tpmdev" => a.tpm = true,
            "-monitor" | "-qmp" | "-qmp-pretty" => {
                if let Some(rest) = v.strip_prefix("unix:") {
                    let opts = split_opts(rest);
                    let path = opt(&opts, "path").or_else(|| opt(&opts, ""));
                    if let Some(p) = path {
                        let p = resolve(base, p);
                        if o == "-monitor" {
                            a.monitor = Some(p);
                        } else {
                            a.qmp = Some(p);
                        }
                    }
                } else if let Some(id) = v.strip_prefix("chardev:") {
                    let mode = if o == "-monitor" { "readline" } else { "control" };
                    pending_mon.push((id.to_string(), mode.into()));
                }
            }
            "-chardev" => {
                let opts = split_opts(v);
                if opt(&opts, "") == Some("socket") {
                    if let (Some(id), Some(path)) = (opt(&opts, "id"), opt(&opts, "path")) {
                        chardevs.insert(id.to_string(), resolve(base, path));
                    }
                }
            }
            "-mon" => {
                let opts = split_opts(v);
                if let Some(id) = opt(&opts, "chardev") {
                    pending_mon.push((id.to_string(), opt(&opts, "mode").unwrap_or("readline").into()));
                }
            }
            _ => consumed = false,
        }
        i += if consumed { 2 } else { 1 };
    }

    for (id, mode) in pending_mon {
        if let Some(p) = chardevs.get(&id) {
            if mode == "control" {
                a.qmp.get_or_insert(p.clone());
            } else {
                a.monitor.get_or_insert(p.clone());
            }
        }
    }
    if a.firmware == Firmware::Unknown && !args.is_empty() {
        a.firmware = Firmware::Bios;
    }
    a
}

/// Sehr einfacher JSON-String-Leser für -blockdev '{"filename":"…"}'.
fn json_str(s: &str, key: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(s).ok()?;
    fn find(v: &serde_json::Value, key: &str) -> Option<String> {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(serde_json::Value::String(s)) = m.get(key) {
                    return Some(s.clone());
                }
                m.values().find_map(|x| find(x, key))
            }
            _ => None,
        }
    }
    find(&v, key)
}

pub fn is_disk_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| DISK_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// start.sh: Variablen auflösen und Argumente einsammeln

/// Liest ein Bash-Startskript und baut daraus die QEMU-Argumente, so gut es ohne Ausführen geht.
pub fn parse_start_script(path: &Path, folder: &Path) -> Option<QemuArgs> {
    let text = std::fs::read_to_string(path).ok()?;
    if !text.contains("qemu-system") && !text.contains("qemu-kvm") {
        return None;
    }
    let mut vars: HashMap<String, String> = HashMap::new();
    vars.insert("PWD".into(), folder.display().to_string());
    if let Some(h) = dirs::home_dir() {
        vars.insert("HOME".into(), h.display().to_string());
    }
    let mut body = String::new();
    // Fortsetzungszeilen zusammenfügen, Kommentare entfernen
    let joined = text.replace("\\\n", " ");
    for line in joined.lines() {
        let t = line.trim();
        if t.starts_with('#') || t.is_empty() {
            continue;
        }
        let t = strip_trailing_comment(t);
        // Zuweisung?
        let t2 = t
            .strip_prefix("export ")
            .or_else(|| t.strip_prefix("local "))
            .or_else(|| t.strip_prefix("readonly "))
            .or_else(|| t.strip_prefix("declare "))
            .unwrap_or(t);
        if let Some(eq) = t2.find('=') {
            let name = &t2[..eq];
            let rhs = &t2[eq + 1..];
            if !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.chars().next().unwrap().is_ascii_digit()
                && !rhs.starts_with('(')
            {
                let toks = tokenize(rhs, &vars, folder);
                vars.insert(name.to_string(), toks.into_iter().next().unwrap_or_default());
                continue;
            }
        }
        body.push_str(t);
        body.push('\n');
    }
    let tokens = tokenize(&body, &vars, folder);
    Some(parse_qemu_args(&tokens, folder))
}

fn strip_trailing_comment(line: &str) -> &str {
    // " # Kommentar" außerhalb von Anführungszeichen abschneiden
    let mut in_s = false;
    let mut in_d = false;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_d => in_s = !in_s,
            b'"' if !in_s => in_d = !in_d,
            b'#' if !in_s && !in_d && i > 0 && bytes[i - 1].is_ascii_whitespace() => {
                return line[..i].trim_end();
            }
            _ => {}
        }
    }
    line
}

/// Shell-ähnliche Zerlegung mit Variablenersetzung.
fn tokenize(s: &str, vars: &HashMap<String, String>, folder: &Path) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' => {
                has = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    cur.push(chars[i]);
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                has = true;
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        cur.push(chars[i + 1]);
                        i += 2;
                    } else if chars[i] == '$' {
                        i = expand_at(&chars, i, vars, folder, &mut cur);
                    } else {
                        cur.push(chars[i]);
                        i += 1;
                    }
                }
                i += 1;
            }
            '\\' => {
                if i + 1 < chars.len() {
                    cur.push(chars[i + 1]);
                }
                has = true;
                i += 2;
            }
            '$' => {
                has = true;
                i = expand_at(&chars, i, vars, folder, &mut cur);
            }
            c if c.is_whitespace() || c == ';' || c == '(' || c == ')' => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
                i += 1;
            }
            _ => {
                cur.push(c);
                has = true;
                i += 1;
            }
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Ersetzt $NAME, ${NAME}, ${NAME:-default}, $(…) ab Position i. Gibt die neue Position zurück.
fn expand_at(chars: &[char], mut i: usize, vars: &HashMap<String, String>, folder: &Path, out: &mut String) -> usize {
    i += 1; // '$'
    if i >= chars.len() {
        out.push('$');
        return i;
    }
    match chars[i] {
        '{' => {
            let mut depth = 1;
            let start = i + 1;
            i += 1;
            while i < chars.len() && depth > 0 {
                match chars[i] {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            let inner: String = chars[start..i.saturating_sub(1)].iter().collect();
            let (name, default) = if let Some((n, d)) = inner.split_once(":-") {
                (n.to_string(), Some(d.to_string()))
            } else if let Some((n, d)) = inner.split_once('-') {
                (n.to_string(), Some(d.to_string()))
            } else {
                (inner.clone(), None)
            };
            match vars.get(&name) {
                Some(v) if !v.is_empty() => out.push_str(v),
                _ => {
                    if let Some(d) = default {
                        let t = tokenize(&d, vars, folder);
                        out.push_str(&t.join(" "));
                    }
                }
            }
            i
        }
        '(' => {
            let mut depth = 1;
            let start = i + 1;
            i += 1;
            while i < chars.len() && depth > 0 {
                match chars[i] {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            let inner: String = chars[start..i.saturating_sub(1)].iter().collect();
            if inner.contains("dirname") || inner.contains("pwd") {
                out.push_str(&folder.display().to_string());
            } else if inner.contains("id -u") {
                out.push_str(&uid().to_string());
            }
            i
        }
        c if c.is_ascii_alphabetic() || c == '_' => {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            if let Some(v) = vars.get(&name) {
                out.push_str(v);
            }
            i
        }
        _ => {
            // $0, $1, $@ …: ignorieren
            i + 1
        }
    }
}

pub fn uid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(1000)
}

/// Lesbare Befehlszeile; Geheimnisse (password=, data= von secret-Objekten) werden ausgeblendet.
pub fn display_cmdline(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            let masked = mask_secrets(a);
            if masked.is_empty() || masked.contains(|c: char| c.is_whitespace() || c == '"' || c == '$') {
                format!("'{}'", masked.replace('\'', "'\\''"))
            } else {
                masked
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn mask_secrets(arg: &str) -> String {
    let lower = arg.to_lowercase();
    if !(lower.contains("password") || lower.contains("passwd") || lower.contains("secret") || lower.contains("data=")) {
        return arg.to_string();
    }
    arg.split(',')
        .map(|part| match part.split_once('=') {
            Some((k, _)) if matches!(k.to_lowercase().as_str(), "password" | "passwd" | "data" | "password-secret") => {
                format!("{k}=***")
            }
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostfwd() {
        let p = parse_hostfwd("tcp:127.0.0.1:33891-:3389").unwrap();
        assert_eq!((p.host_port, p.guest_port, p.host_addr.as_str()), (33891, 3389, "127.0.0.1"));
        let p = parse_hostfwd("tcp::2222-:22").unwrap();
        assert_eq!((p.host_port, p.guest_port), (2222, 22));
    }

    #[test]
    fn mem() {
        assert_eq!(parse_mem_mb("4G"), Some(4096));
        assert_eq!(parse_mem_mb("2048"), Some(2048));
        assert_eq!(parse_mem_mb("512M"), Some(512));
        assert_eq!(parse_mem_mb("1.5G"), Some(1536));
    }

    #[test]
    fn args() {
        let v: Vec<String> = "qemu-system-x86_64 -name WS,process=ws -m 4G -smp 4,sockets=1,cores=4 \
            -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/edk2-ovmf/OVMF_CODE.fd \
            -drive if=pflash,format=raw,unit=1,file=OVMF_VARS.fd \
            -drive if=none,id=hd0,file=/vm/disk.qcow2,format=qcow2 \
            -netdev user,id=n,hostfwd=tcp:127.0.0.1:2223-:22,hostfwd=tcp:127.0.0.1:33891-:3389 \
            -monitor unix:monitor.sock,server,nowait"
            .split_whitespace()
            .map(String::from)
            .collect();
        let a = parse_qemu_args(&v, Path::new("/vm"));
        assert_eq!(a.name.as_deref(), Some("WS"));
        assert_eq!(a.proc_name.as_deref(), Some("ws"));
        assert_eq!(a.mem_mb, Some(4096));
        assert_eq!(a.cpus, Some(4));
        assert_eq!(a.disks.len(), 1);
        assert_eq!(a.ports.len(), 2);
        assert_eq!(a.monitor.as_deref(), Some(Path::new("/vm/monitor.sock")));
        assert_eq!(a.ovmf_vars.as_deref(), Some(Path::new("/vm/OVMF_VARS.fd")));
        assert!(matches!(a.firmware, Firmware::Uefi { .. }));
    }

    #[test]
    fn script() {
        let dir = std::env::temp_dir().join(format!("qm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sh = dir.join("start.sh");
        std::fs::write(
            &sh,
            r#"#!/usr/bin/env bash
DISK="${DISK:-$PWD/disk.qcow2}"
RAM="${RAM:-6G}"
CPUS="${CPUS:-6}"
SSH_PORT="${SSH_PORT:-2222}"   # Kommentar
args=(
  -name WS2025-HV,process=ws2025-hv
  -smp "$CPUS",sockets=1,cores="$CPUS",threads=1
  -m "$RAM"
  -drive if=none,id=hd0,file="$DISK",format=qcow2
  -netdev user,id=net0,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22
  -monitor unix:monitor.sock,server,nowait
)
exec qemu-system-x86_64 "${args[@]}"
"#,
        )
        .unwrap();
        let a = parse_start_script(&sh, &dir).unwrap();
        assert_eq!(a.name.as_deref(), Some("WS2025-HV"));
        assert_eq!(a.cpus, Some(6));
        assert_eq!(a.mem_mb, Some(6144));
        assert_eq!(a.disks[0].path, dir.join("disk.qcow2"));
        assert_eq!(a.ports[0].host_port, 2222);
        std::fs::remove_dir_all(&dir).ok();
    }
}
