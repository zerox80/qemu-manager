//! `qemu-img info -U --output=json` – Plattengröße, Format und Snapshots (nur lesend).

use crate::model::{DiskInfo, Snapshot};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Führt ein Kommando mit Zeitlimit aus und liefert (Exit-OK, stdout, stderr).
pub fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<(bool, String, String), String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Zeitüberschreitung".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let so = t_out.join().unwrap_or_default();
    let se = t_err.join().unwrap_or_default();
    Ok((status.success(), so, se))
}

pub fn info(path: &Path, snapshots_dir: Option<&Path>) -> DiskInfo {
    let mut cmd = Command::new("qemu-img");
    cmd.arg("info").arg("-U").arg("--output=json").arg(path);
    match run_with_timeout(&mut cmd, Duration::from_secs(15)) {
        Ok((true, out, _)) => parse(&out, snapshots_dir),
        Ok((false, _, err)) => DiskInfo {
            error: Some(err.lines().last().unwrap_or("qemu-img meldet einen Fehler").trim().to_string()),
            ..Default::default()
        },
        Err(e) => DiskInfo { error: Some(format!("qemu-img: {e}")), ..Default::default() },
    }
}

fn parse(json: &str, snapshots_dir: Option<&Path>) -> DiskInfo {
    let v: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(e) => return DiskInfo { error: Some(format!("JSON: {e}")), ..Default::default() },
    };
    let u = |k: &str| v.get(k).and_then(|x| x.as_u64());
    let mut snaps = Vec::new();
    if let Some(arr) = v.get("snapshots").and_then(|s| s.as_array()) {
        for s in arr {
            let name = s.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let has_vars_backup = snapshots_dir
                .map(|d| d.join(format!("{name}.OVMF_VARS.fd")).exists())
                .unwrap_or(false);
            snaps.push(Snapshot {
                name,
                vm_state_size: s.get("vm-state-size").and_then(|x| x.as_u64()).unwrap_or(0),
                date_sec: s.get("date-sec").and_then(|x| x.as_i64()).unwrap_or(0),
                has_vars_backup,
            });
        }
    }
    DiskInfo {
        format: v.get("format").and_then(|x| x.as_str()).unwrap_or("?").to_string(),
        virtual_size: u("virtual-size").unwrap_or(0),
        actual_size: u("actual-size").unwrap_or(0),
        backing_file: v.get("backing-filename").and_then(|x| x.as_str()).map(str::to_string),
        snapshots: snaps,
        error: None,
    }
}
