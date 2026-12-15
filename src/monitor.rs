//! HMP-Monitor über den Unix-Socket (monitor.sock).
//!
//! QEMU bedient immer nur einen Client gleichzeitig. Verbindungen werden deshalb nur kurz
//! gehalten und haben Zeitlimits, damit ein belegter Monitor die App nicht blockiert.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Hmp {
    s: UnixStream,
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                for n in it.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c != '\r' {
            out.push(c);
        }
    }
    out
}

impl Hmp {
    pub fn connect(path: &Path, timeout: Duration) -> Result<Hmp, String> {
        let s = UnixStream::connect(path).map_err(|e| format!("Monitor nicht erreichbar: {e}"))?;
        s.set_read_timeout(Some(timeout)).ok();
        s.set_write_timeout(Some(timeout)).ok();
        let mut h = Hmp { s };
        h.read_prompt().map_err(|e| {
            if e.contains("Zeit") { "Monitor belegt (anderer Client verbunden)".to_string() } else { e }
        })?;
        Ok(h)
    }

    fn read_prompt(&mut self) -> Result<String, String> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if buf.ends_with(b"(qemu) ") {
                break;
            }
            match self.s.read(&mut chunk) {
                Ok(0) => return Err("Monitor hat die Verbindung geschlossen".into()),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    return Err("Zeitüberschreitung am Monitor".into());
                }
                Err(e) => return Err(e.to_string()),
            }
            if buf.len() > 4 << 20 {
                return Err("Antwort zu groß".into());
            }
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    /// Einen Befehl senden und die bereinigte Antwort liefern.
    pub fn cmd(&mut self, cmd: &str) -> Result<String, String> {
        self.s.write_all(cmd.as_bytes()).map_err(|e| e.to_string())?;
        self.s.write_all(b"\n").map_err(|e| e.to_string())?;
        let raw = self.read_prompt()?;
        let clean = strip_ansi(&raw);
        let body = match clean.split_once('\n') {
            Some((_, rest)) => rest,
            None => "",
        };
        Ok(body.trim_end().trim_end_matches("(qemu)").trim().to_string())
    }
}

/// Einzelner Befehl (öffnet und schließt die Verbindung).
pub fn command(path: &Path, cmd: &str) -> Result<String, String> {
    let mut h = Hmp::connect(path, Duration::from_secs(5))?;
    h.cmd(cmd)
}

/// "VM status: running" → "running"
pub fn parse_status(s: &str) -> String {
    s.lines()
        .find_map(|l| l.trim().strip_prefix("VM status:"))
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|| s.trim().to_string())
}

/// Verzeichnis für Bildschirmfotos: $XDG_RUNTIME_DIR/qemu-manager (tmpfs, nur für uns lesbar).
pub fn shot_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| std::env::temp_dir().join(format!("qemu-manager-{}", crate::cmdline::uid())));
    let dir = base.join("qemu-manager");
    if !dir.is_dir() {
        let _ = std::fs::create_dir_all(&dir);
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    dir
}
