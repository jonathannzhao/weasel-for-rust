// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Controls that several pages have.
use weasel_ui::kit::*;

/// A white box that something is on.
pub fn card(ui: &mut Ui, a: Area) {
    let t = ui.theme;
    if !t.dark {
        ui.p.shadow(a, 14.0, 10.0, 2.0, Color(0x1420_2840));
    }
    ui.p.fill(a, 14.0, t.card);
    ui.p.stroke(a, 14.0, 1.0, t.line.fade(0.7));
}

/// A picture that can be chosen; returns whether it was clicked. What is on it comes afterwards.
pub fn choice(ui: &mut Ui, id: u64, a: Area, on: bool) -> bool {
    let touch = ui.touch(id, a);
    let t = ui.theme;
    let lit = ui.part(a.grown(24.0), |ui| ui.ease(id ^ 0x77, on as u8 as f32, 20.0));
    if !t.dark {
        ui.p.shadow(a, 14.0, 10.0, 2.0 + touch.warm, Color(0x1420_2840));
    }
    ui.p.fill(a, 14.0, t.card.mix(t.soft, lit.max(touch.warm * 0.6)));
    ui.p.stroke(a, 14.0, 1.0, t.line.fade(0.7));
    if lit > 0.01 {
        ui.p.stroke(a, 14.0, 2.0, t.accent.fade(lit));
    }
    touch.clicked
}

/// The small word below a picture.
pub fn caption(ui: &mut Ui, a: Area, text: &str, on: bool) {
    let t = ui.theme;
    let line = Area::new(a.x + 4.0, a.y + a.h - 27.0, a.w - 8.0, 20.0);
    ui.say(line, text, Type { size: 12.5, bold: on }, Align::Center, if on { t.accent } else { t.dim });
}

/// The name of a box in its corner, and a few words about it if there is room.
pub fn title(ui: &mut Ui, a: Area, name: &str, about: &str) {
    let t = ui.theme;
    let w = ui.say(Area::new(a.x + 16.0, a.y + 11.0, a.w - 32.0, 20.0), name, Type::bold(13.5), Align::Left, t.text);
    let room = a.w - 32.0 - w - 10.0;
    if !about.is_empty() && ui.p.width(about, Type::new(12.0)) <= room {
        ui.say(Area::new(a.x + 26.0 + w, a.y + 11.5, room + 2.0, 20.0), about, Type::new(12.0), Align::Left, t.dim);
    }
}

pub fn switch(ui: &mut Ui, id: u64, x: f32, y: f32, on: bool) -> bool {
    let a = Area::new(x, y, 44.0, 26.0);
    let touch = ui.touch(id, a);
    let t = ui.theme;
    let v = ui.part(a.grown(4.0), |ui| ui.ease(id ^ 0x99, on as u8 as f32, 18.0));
    ui.p.fill(a, 13.0, t.faint.fade(0.6).mix(t.accent, v));
    ui.p.circle(x + 13.0 + 18.0 * v, y + 13.0, 9.5 + touch.warm * 0.7, Color::rgb(0xffffff));
    touch.clicked
}

/// Moves between 0 and 1. The new place, while the mouse holds it.
pub fn slider(ui: &mut Ui, id: u64, a: Area, value: f32) -> Option<f32> {
    let touch = ui.touch(id, a.grown(6.0));
    let t = ui.theme;
    let y = a.y + a.h / 2.0;
    let at = a.x + a.w * value;
    ui.p.fill(Area::new(a.x, y - 2.5, a.w, 5.0), 2.5, t.line);
    ui.p.fill(Area::new(a.x, y - 2.5, a.w * value, 5.0), 2.5, t.accent);
    ui.p.circle(at, y + 1.0, 11.0, Color(0x3010_1828));
    ui.p.circle(at, y, 10.0 + touch.warm, Color::rgb(0xffffff));
    ui.p.circle(at, y, 5.0, t.accent);
    if ui.has_focus(id) {
        let step = ui.input.keys.iter().map(|k| match k {
            Key::Left | Key::Down => -0.05,
            Key::Right | Key::Up => 0.05,
            _ => 0.0,
        });
        let step: f32 = step.sum();
        if step != 0.0 {
            return Some((value + step).clamp(0.0, 1.0));
        }
    }
    touch.held.then(|| ((ui.input.x - a.x) / a.w).clamp(0.0, 1.0))
}

/// A sheet of paper with a color for its kind, and the ending of its name on it.
pub fn sheet(ui: &mut Ui, x: f32, y: f32, size: f32, ending: &str) {
    let t = ui.theme;
    let color = color_of(ending);
    let a = Area::new(x, y, size * 0.78, size);
    ui.p.shadow(a, size * 0.1, size * 0.12, size * 0.04, Color(0x3010_1828));
    ui.p.fill(a, size * 0.1, if t.dark { Color::rgb(0xe9ebf0) } else { Color::rgb(0xffffff) });
    ui.p.stroke(a, size * 0.1, 1.0, Color(0x2010_1828));
    for i in 0..3 {
        let w = [0.5, 0.5, 0.32][i];
        ui.p.fill(Area::new(x + size * 0.13, y + size * (0.16 + 0.11 * i as f32), size * w, size * 0.045), size * 0.02, Color::rgb(0xcfd4de));
    }
    let band = Area::new(x - size * 0.06, y + size * 0.55, size * 0.72, size * 0.3);
    ui.p.fill(band, size * 0.07, color);
    let name = ending.to_uppercase();
    let letters = if name.chars().count() > 4 { 0.15 } else { 0.2 };
    ui.p.text(band, &name, Type::bold(size * letters), Align::Center, Color::rgb(0xffffff));
}
pub fn color_of(ending: &str) -> Color {
    Color::rgb(match ending {
        "pdf" => 0xe5484d,
        "doc" | "docx" | "wps" | "rtf" | "odt" | "docm" | "pages" => 0x2b6cd4,
        "ppt" | "pptx" | "pps" | "ppsx" | "dps" | "odp" => 0xe06c2f,
        "xls" | "xlsx" | "et" | "ods" | "csv" | "tsv" => 0x1d9a58,
        "md" | "markdown" | "rst" | "org" => 0x4a5160,
        "tex" | "latex" | "ltx" | "bib" | "typ" => 0x0c8f86,
        "epub" | "mobi" | "azw" | "azw3" | "fb2" => 0x8a5bd6,
        "htm" | "html" | "xhtml" | "mhtml" => 0xd9822b,
        _ => 0x7a8294,
    })
}
/// Of a name such as 论文.pdf.txt what it was called, and what kind it was.
fn parts(name: &str) -> (&str, String) {
    let split = |n: &'_ str| n.rfind('.').map(|i| (i, n[i + 1..].to_lowercase()));
    let whole = name.strip_suffix(".txt").unwrap_or(name);
    match split(whole) {
        Some((i, ending)) if doc_text::format_of(std::path::Path::new(whole)).is_some() => (&whole[..i], ending),
        _ => (whole, "txt".into()),
    }
}
pub fn ending_of(name: &str) -> String {
    parts(name).1
}
pub fn without_ending(name: &str) -> &str {
    parts(name).0
}
/// 12,345 as 1.2万.
pub fn short(n: usize, lang: weasel_style::UiLang) -> String {
    use weasel_style::UiLang::*;
    let one = |v: f64| if v >= 10.0 { format!("{v:.0}") } else { format!("{v:.1}") };
    match (lang, n) {
        (English, 1_000_000..) => format!("{}M", one(n as f64 / 1e6)),
        (English, 1000..) => format!("{}k", one(n as f64 / 1e3)),
        (Hans, 10_000..) => format!("{}万", one(n as f64 / 1e4)),
        (Hant, 10_000..) => format!("{}萬", one(n as f64 / 1e4)),
        _ => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_kinds() {
        let of = |n: &'static str| (without_ending(n), ending_of(n));
        assert_eq!(of("论文.pdf.txt"), ("论文", "pdf".into()));
        assert_eq!(of("笔记.txt"), ("笔记", "txt".into()));
        assert_eq!(of("第 1.2 稿.txt"), ("第 1.2 稿", "txt".into()));
        assert_eq!(short(9999, weasel_style::UiLang::Hans), "9999");
        assert_eq!(short(12_345, weasel_style::UiLang::Hans), "1.2万");
    }
}
