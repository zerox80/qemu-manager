//! Hintergrund-Thread für Live-Vorschaubilder über `screendump PFAD -f png`.

use crate::monitor::{self, Hmp};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Target {
    pub id: String,
    pub monitor: PathBuf,
    /// große Vorschau (ausgewählte VM) – volle Auflösung, schnellerer Takt
    pub full: bool,
    /// Takt in Millisekunden
    pub every_ms: u64,
}

#[derive(Default)]
pub struct Control {
    pub targets: Vec<Target>,
    /// sofort neu holen (z. B. nach Auswahlwechsel)
    pub kick: Option<String>,
}

pub struct Frame {
    pub id: String,
    pub thumb: Option<egui::ColorImage>,
    pub full: Option<egui::ColorImage>,
    pub size: [usize; 2],
    /// Bild ist (fast) komplett schwarz – Gast hat den Bildschirm abgeschaltet
    pub blank: bool,
    pub status: Option<String>,
    pub error: Option<String>,
    pub took: Duration,
}

const THUMB_W: u32 = 480;

pub fn spawn(ctrl: Arc<Mutex<Control>>, tx: Sender<Frame>, ctx: egui::Context) {
    std::thread::Builder::new()
        .name("vorschau".into())
        .spawn(move || {
            let dir = monitor::shot_dir();
            let mut last: HashMap<String, Instant> = HashMap::new();
            loop {
                let (targets, kick) = {
                    let mut c = ctrl.lock().unwrap();
                    (c.targets.clone(), c.kick.take())
                };
                let now = Instant::now();
                // fällige Ziele, die ausgewählte VM zuerst
                let mut due: Vec<&Target> = targets
                    .iter()
                    .filter(|t| {
                        if kick.as_deref() == Some(t.id.as_str()) {
                            return true;
                        }
                        let every = Duration::from_millis(t.every_ms.max(150));
                        last.get(&t.id).map(|l| now.duration_since(*l) >= every).unwrap_or(true)
                    })
                    .collect();
                due.sort_by_key(|t| !t.full);
                for t in due {
                    last.insert(t.id.clone(), Instant::now());
                    let frame = capture(t, &dir);
                    if tx.send(frame).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
                last.retain(|id, _| targets.iter().any(|t| &t.id == id));
                std::thread::sleep(Duration::from_millis(50));
            }
        })
        .expect("Thread starten");
}

fn capture(t: &Target, dir: &std::path::Path) -> Frame {
    let t0 = Instant::now();
    let mut frame = Frame {
        id: t.id.clone(),
        thumb: None,
        full: None,
        size: [0, 0],
        blank: false,
        status: None,
        error: None,
        took: Duration::ZERO,
    };
    // Dateiname ohne Leer- und Sonderzeichen (HMP trennt an Leerzeichen)
    let safe: String = t.id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let safe = if safe.len() > 80 { safe[safe.len() - 80..].to_string() } else { safe };
    let path = dir.join(format!("{safe}.png"));
    let result = (|| -> Result<(), String> {
        let mut h = Hmp::connect(&t.monitor, Duration::from_secs(3))?;
        let st = h.cmd("info status")?;
        frame.status = Some(monitor::parse_status(&st));
        let _ = std::fs::remove_file(&path);
        let out = h.cmd(&format!("screendump {} -f png", path.display()))?;
        drop(h);
        if !out.is_empty() {
            return Err(out);
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("Bild nicht lesbar: {e}"))?;
        let _ = std::fs::remove_file(&path);
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .map_err(|e| format!("PNG: {e}"))?
            .to_rgba8();
        let (w, h) = img.dimensions();
        frame.size = [w as usize, h as usize];
        let small = if w > THUMB_W {
            let th = ((h as f32) * THUMB_W as f32 / w as f32).round().max(1.0) as u32;
            image::imageops::thumbnail(&img, THUMB_W, th)
        } else {
            img.clone()
        };
        frame.blank = small.pixels().all(|p| p.0[0] < 10 && p.0[1] < 10 && p.0[2] < 10);
        frame.thumb = Some(egui::ColorImage::from_rgba_unmultiplied(
            [small.width() as usize, small.height() as usize],
            small.as_raw(),
        ));
        if t.full {
            frame.full = Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw()));
        }
        Ok(())
    })();
    if let Err(e) = result {
        frame.error = Some(e);
    }
    frame.took = t0.elapsed();
    frame
}
