//! Nüchternes dunkles Theme nach GNOME/Adwaita-Vorbild, Schriften und Zeichenhelfer.
//!
//! Grundsätze: ruhige, neutrale Grautöne, eine gedämpfte blaue Akzentfarbe, sonst Farbe nur
//! matt für Zustände (Statuspunkt, Fehler). Keine Verläufe, kein Leuchten, keine Emoji-Icons.

use egui::epaint::text::{LayoutJob, TextFormat, VariationCoords};
use egui::{Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

/// Inhaltsbereich
pub const BG: Color32 = Color32::from_rgb(0x22, 0x22, 0x26);
/// Seitenleiste und Kopfleisten
pub const SIDEBAR: Color32 = Color32::from_rgb(0x2e, 0x2e, 0x32);
/// Vertiefte Flächen: Vorschau, Protokoll, Tabellen
pub const VIEW: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1d);
/// Dialoge und Menüs
pub const DIALOG: Color32 = Color32::from_rgb(0x36, 0x36, 0x3a);
/// Trennlinie innerhalb eines Bereichs
pub const SEP: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3f);

pub const TEXT: Color32 = Color32::from_rgb(0xdc, 0xdc, 0xde);
pub const DIM: Color32 = Color32::from_rgb(0x98, 0x98, 0x9d);
pub const FAINT: Color32 = Color32::from_rgb(0x6c, 0x6c, 0x73);

pub const ACCENT: Color32 = Color32::from_rgb(0x44, 0x6e, 0xa6);
pub const ACCENT_FG: Color32 = Color32::from_rgb(0x8f, 0xaa, 0xcc);
pub const RUNNING: Color32 = Color32::from_rgb(0x6f, 0xa8, 0x7e);
pub const PAUSED: Color32 = Color32::from_rgb(0xc4, 0xa2, 0x5e);
pub const ERROR: Color32 = Color32::from_rgb(0xd0, 0x86, 0x78);
pub const DESTRUCTIVE: Color32 = Color32::from_rgb(0x9a, 0x48, 0x48);
pub const OFF: Color32 = Color32::from_rgb(0x5e, 0x5e, 0x64);

/// Zeilenauswahl in Listen (wie GNOME-Seitenleisten: Weiß mit wenig Deckkraft)
pub fn row_selected() -> Color32 {
    Color32::from_white_alpha(26)
}
pub fn row_hover() -> Color32 {
    Color32::from_white_alpha(12)
}

const SANS_PATHS: &[&str] = &[
    "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
    "/usr/share/fonts/adwaita-sans-fonts/AdwaitaSans-Regular.ttf",
    "/usr/share/fonts/truetype/adwaita/AdwaitaSans-Regular.ttf",
    "/usr/share/fonts/cantarell/Cantarell-VF.otf",
    "/usr/share/fonts/opentype/cantarell/Cantarell-VF.otf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
];
const MONO_PATHS: &[&str] = &[
    "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
    "/usr/share/fonts/adwaita-mono-fonts/AdwaitaMono-Regular.ttf",
    "/usr/share/fonts/truetype/adwaita/AdwaitaMono-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
];

/// Liest die erste verfügbare Schrift aus `families` (über `fc-match`), sonst aus `paths`.
fn find_font(families: &[&str], paths: &[&str]) -> Option<Vec<u8>> {
    for fam in families {
        let Ok(out) = std::process::Command::new("fc-match")
            .args(["--format=%{family}\n%{file}", &format!("{fam}:style=Regular")])
            .output()
        else {
            break; // kein fontconfig: gleich zu den festen Pfaden
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let (Some(found), Some(file)) = (lines.next(), lines.next()) else { continue };
        // fc-match liefert immer irgendeine Schrift; nur die gewünschte Familie zählt.
        // Schriftsammlungen (.ttc) lässt egui ohne Index nicht sauber zu.
        let wanted = found.split(',').any(|f| f.trim().eq_ignore_ascii_case(fam));
        if wanted && !file.ends_with(".ttc") {
            if let Ok(bytes) = std::fs::read(file) {
                return Some(bytes);
            }
        }
    }
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Bevorzugte Schriften in dieser Reihenfolge; gefunden über fontconfig (Pfade unterscheiden sich
    // je nach Distribution), sonst über bekannte Pfade, sonst bleibt egui bei seiner eingebauten Schrift.
    let sans = ["Adwaita Sans", "Inter", "Cantarell", "Noto Sans", "DejaVu Sans"];
    let mono = ["Adwaita Mono", "Noto Sans Mono", "DejaVu Sans Mono"];
    if let Some(bytes) = find_font(&sans, SANS_PATHS) {
        fonts.font_data.insert("ui-sans".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui-sans".into());
    }
    if let Some(bytes) = find_font(&mono, MONO_PATHS) {
        fonts.font_data.insert("ui-mono".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "ui-mono".into());
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        use egui::TextStyle::*;
        s.text_styles.insert(Heading, FontId::proportional(18.0));
        s.text_styles.insert(Body, FontId::proportional(14.0));
        s.text_styles.insert(Button, FontId::proportional(14.0));
        s.text_styles.insert(Small, FontId::proportional(12.0));
        s.text_styles.insert(Monospace, FontId::monospace(12.5));
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(10.0, 4.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.indent = 12.0;
        s.spacing.window_margin = egui::Margin::same(18);
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
        s.interaction.selectable_labels = false;

        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = DIALOG;
        v.window_stroke = Stroke::new(1.0, Color32::from_black_alpha(110));
        v.window_corner_radius = CornerRadius::same(12);
        v.window_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(110) };
        v.popup_shadow = egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(90) };
        v.window_highlight_topmost = false;
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = VIEW;
        v.text_edit_bg_color = Some(Color32::from_rgb(0x1e, 0x1e, 0x21));
        v.faint_bg_color = Color32::from_white_alpha(6);
        v.weak_text_color = Some(Color32::from_rgb(0x7e, 0x7e, 0x84));
        v.hyperlink_color = ACCENT_FG;
        v.warn_fg_color = PAUSED;
        v.error_fg_color = ERROR;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.6);
        v.selection.stroke = Stroke::new(1.0, ACCENT_FG);
        v.button_frame = true;
        v.collapsing_header_frame = false;
        v.indent_has_left_vline = false;

        let r = CornerRadius::same(6);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BG;
        w.noninteractive.weak_bg_fill = BG;
        w.noninteractive.bg_stroke = Stroke::new(1.0, SEP);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = r;
        w.inactive.bg_fill = Color32::from_white_alpha(20);
        w.inactive.weak_bg_fill = Color32::from_white_alpha(20);
        w.inactive.bg_stroke = Stroke::NONE;
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        w.inactive.corner_radius = r;
        w.inactive.expansion = 0.0;
        w.hovered.bg_fill = Color32::from_white_alpha(30);
        w.hovered.weak_bg_fill = Color32::from_white_alpha(30);
        w.hovered.bg_stroke = Stroke::NONE;
        w.hovered.fg_stroke = Stroke::new(1.0, TEXT);
        w.hovered.corner_radius = r;
        w.hovered.expansion = 0.0;
        w.active.bg_fill = Color32::from_white_alpha(44);
        w.active.weak_bg_fill = Color32::from_white_alpha(44);
        w.active.bg_stroke = Stroke::NONE;
        w.active.fg_stroke = Stroke::new(1.0, TEXT);
        w.active.corner_radius = r;
        w.active.expansion = 0.0;
        w.open = w.hovered;
    });
}

// ---------------------------------------------------------------------------
// Text

/// Text mit Schriftgewicht (wirkt bei variablen Schriften wie Adwaita Sans).
pub fn job(text: &str, size: f32, color: Color32, weight: f32) -> LayoutJob {
    let mut j = LayoutJob::default();
    j.append(
        text,
        0.0,
        TextFormat {
            font_id: FontId::proportional(size),
            color,
            coords: VariationCoords::new([(b"wght", weight)]),
            ..Default::default()
        },
    );
    j
}

pub fn galley(ui: &Ui, text: &str, size: f32, color: Color32, weight: f32) -> Arc<egui::Galley> {
    ui.painter().layout_job(job(text, size, color, weight))
}

pub fn rich(text: impl Into<String>, size: f32, color: Color32, weight: f32) -> egui::RichText {
    egui::RichText::new(text).size(size).color(color).variation(b"wght", weight)
}

pub fn mono(text: impl Into<String>, color: Color32) -> egui::RichText {
    egui::RichText::new(text).monospace().size(12.5).color(color)
}

// ---------------------------------------------------------------------------
// Bausteine

/// Abschnitt wie in den Details des VirtualBox-Managers: fetter Titel, Inhalt leicht eingerückt.
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.label(rich(title, 14.0, TEXT, 700.0));
    ui.add_space(3.0);
    let r = ui.indent(title, add).inner;
    ui.add_space(14.0);
    r
}

/// Raster für Schlüssel/Wert-Zeilen eines Abschnitts.
pub fn kv_grid(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id).num_columns(2).min_col_width(118.0).min_row_height(18.0).spacing([14.0, 6.0]).show(ui, add);
}

/// Eine Schlüssel/Wert-Zeile.
pub fn kv(ui: &mut Ui, key: &str, value: impl Into<egui::WidgetText>) {
    ui.label(rich(key, 13.5, DIM, 400.0));
    ui.add(egui::Label::new(value).wrap());
    ui.end_row();
}

pub fn val(text: impl Into<String>) -> egui::RichText {
    rich(text, 13.5, TEXT, 400.0)
}

/// Waagerechte Linie über die volle Breite.
pub fn hline(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, color));
}

/// Schlichter Füllstandsbalken.
pub fn usage_bar(ui: &mut Ui, frac: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(2), Color32::from_white_alpha(22));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let fill = Rect::from_min_size(rect.min, vec2((rect.width() * f).max(2.0), rect.height()));
        p.rect_filled(fill, CornerRadius::same(2), ACCENT);
    }
}

/// Linienverlauf (z. B. CPU-Last) in einem vertieften Kasten, ohne Füllung.
pub fn line_graph(ui: &mut Ui, hist: &[f32], slots: usize, max_hint: f32, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), VIEW);
    p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, SEP), StrokeKind::Inside);
    for i in 1..4 {
        let y = rect.top() + rect.height() * i as f32 / 4.0;
        p.hline(rect.shrink(1.0).x_range(), y, Stroke::new(1.0, Color32::from_white_alpha(5)));
    }
    if hist.len() < 2 {
        return;
    }
    let max = hist.iter().copied().fold(max_hint, f32::max).max(1.0);
    let inner = rect.shrink2(vec2(2.0, 4.0));
    let step = inner.width() / (slots.max(2) - 1) as f32;
    let start = inner.right() - step * (hist.len() - 1) as f32;
    let pts: Vec<Pos2> = hist
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(start + step * i as f32, inner.bottom() - inner.height() * (v / max).clamp(0.0, 1.0)))
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.5, ACCENT_FG)));
}

/// Statuspunkt.
pub fn dot(p: &egui::Painter, center: Pos2, color: Color32) {
    p.circle_filled(center, 4.0, color);
}

// Kleine Vektor-Icons (statt Emoji-Glyphen) -----------------------------------

pub fn icon_menu(p: &egui::Painter, r: Rect, color: Color32) {
    let c = r.center();
    for dy in [-5.0, 0.0, 5.0] {
        p.line_segment([pos2(c.x - 7.0, c.y + dy), pos2(c.x + 7.0, c.y + dy)], Stroke::new(1.6, color));
    }
}

pub fn icon_more(p: &egui::Painter, r: Rect, color: Color32) {
    let c = r.center();
    for dx in [-6.0, 0.0, 6.0] {
        p.circle_filled(pos2(c.x + dx, c.y), 1.7, color);
    }
}

/// Flacher Icon-Knopf (z. B. für Menüs in Kopfleisten).
pub fn icon_button(ui: &mut Ui, paint: fn(&egui::Painter, Rect, Color32), tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 28.0), Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    let fill = if open || resp.is_pointer_button_down_on() {
        Color32::from_white_alpha(36)
    } else if resp.hovered() {
        Color32::from_white_alpha(20)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(r, CornerRadius::same(6), fill);
    paint(ui.painter(), r, TEXT);
    resp.on_hover_text(tip)
}

/// Knopf mit Akzentfarbe (Hauptaktion) bzw. Warnfarbe (zerstörerisch).
pub fn suggested_button(text: &str, color: Color32) -> egui::Button<'static> {
    egui::Button::new(rich(text, 14.0, Color32::WHITE, 600.0)).fill(color)
}

// ---------------------------------------------------------------------------
// Formatierung (deutsch)

pub fn de_num(x: f64, decimals: usize) -> String {
    format!("{x:.decimals$}").replace('.', ",")
}

pub fn fmt_bytes(b: u64) -> String {
    let b = b as f64;
    const K: f64 = 1024.0;
    if b >= K * K * K * K {
        format!("{} TB", de_num(b / (K * K * K * K), 2))
    } else if b >= K * K * K {
        let v = b / (K * K * K);
        format!("{} GB", de_num(v, if v >= 100.0 { 0 } else { 1 }))
    } else if b >= K * K {
        format!("{} MB", de_num(b / (K * K), 0))
    } else if b >= K {
        format!("{} KB", de_num(b / K, 0))
    } else {
        format!("{} B", b as u64)
    }
}

pub fn fmt_mem_mb(mb: u64) -> String {
    if mb >= 1024 {
        let g = mb as f64 / 1024.0;
        if (g - g.round()).abs() < 0.05 { format!("{} GB", g.round() as u64) } else { format!("{} GB", de_num(g, 1)) }
    } else {
        format!("{mb} MB")
    }
}

pub fn fmt_dur(secs: u64) -> String {
    let d = secs / 86400;
    let h = (secs % 86400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if d > 0 {
        format!("{d} Tg {h} Std")
    } else if h > 0 {
        format!("{h} Std {m} Min")
    } else if m > 0 {
        format!("{m} Min")
    } else {
        format!("{s} s")
    }
}

pub fn fmt_date(sec: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(sec, 0) {
        chrono::LocalResult::Single(t) => t.format("%d.%m.%Y %H:%M").to_string(),
        _ => "–".into(),
    }
}
