// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The look: a stage where the candidate window is at work, and below it pictures of what it could be.
use super::parts::*;
use super::*;
use crate::control::{COLORS, USUAL_FONT};

/// What our own engine answers while 春暖花开 is typed, letter by letter.
const TYPED: [(&str, [&str; 9]); 14] = [
    ("c", ["从", "吃", "此", "出", "陈", "车", "超", "才", "成"]),
    ("ch", ["吃", "出", "陈", "车", "超", "成", "传", "长", "常"]),
    ("chu", ["出", "初", "楚", "除", "处", "触", "储", "厨", "橱"]),
    ("chun", ["春", "纯", "唇", "蠢", "醇", "淳", "椿", "鹑", "朐"]),
    ("chun n", ["春暖", "纯奶", "处女女", "处女男", "春泥", "春妮", "春", "纯女", "纯酿"]),
    ("chun nu", ["纯奴", "春怒", "蠢奴", "唇部", "纯母", "春", "纯", "唇", "蠢"]),
    ("chun nua", ["春暖", "春花", "春暖花", "蠢奴啊", "春怒啊", "纯奴啊", "春", "纯", "唇"]),
    ("chun nuan", ["春暖", "春", "纯", "唇", "蠢", "醇", "淳", "椿", "鹑"]),
    ("chun nuan h", ["春暖花", "春暖", "春", "纯", "唇", "蠢", "处女", "醇", "淳"]),
    ("chun nuan hu", ["春暖花", "春暖乎", "春暖虎", "春暖蝴", "春暖后", "春暖", "春", "纯", "唇"]),
    ("chun nuan hua", ["春暖花", "春暖", "春", "纯", "唇", "蠢", "醇", "淳", "椿"]),
    ("chun nuan hua k", ["春暖花开", "春暖花开草长莺飞", "春暖花开的季节", "春暖花开的日子", "春暖花开的时节", "春暖花开季", "春暖花开日", "春暖", "春"]),
    ("chun nuan hua ka", ["春暖花开", "春暖花卡", "春暖花咔", "春暖花咯", "春暖", "春", "纯", "唇", "蠢"]),
    ("chun nuan hua kai", ["春暖花开", "春暖花开草长莺飞", "春暖花开的季节", "春暖花开的日子", "春暖花开的时节", "春暖花开季", "春暖花开日", "春暖", "春"]),
];
/// Letters in a second, and seconds that the finished text stays.
const PACE: f64 = 3.2;
const REST: f64 = 2.2;

impl App {
    pub(super) fn look_page(&mut self, ui: &mut Ui) {
        self.stage(ui, Area::new(PAGE.x, PAGE.y, PAGE.w, 246.0));
        let row = Area::new(PAGE.x, PAGE.y + 260.0, PAGE.w, 162.0);
        self.layouts(ui, Area::new(row.x, row.y, 420.0, row.h));
        self.colors(ui, Area::new(row.x + 436.0, row.y, row.w - 436.0, row.h));
        let row = Area::new(PAGE.x, row.y + row.h + 14.0, PAGE.w, PAGE.y + PAGE.h - row.y - row.h - 14.0);
        self.sizes(ui, Area::new(row.x, row.y, 250.0, row.h));
        self.counts(ui, Area::new(row.x + 266.0, row.y, 154.0, row.h));
        self.fonts(ui, Area::new(row.x + 436.0, row.y, row.w - 436.0, row.h));
    }

    /// Somebody is typing, and the real window answers.
    fn stage(&mut self, ui: &mut Ui, a: Area) {
        let t = ui.theme;
        let dark = self.dark_window();
        let accent = t.accent;
        let sky = if dark { (accent.mix(Color::rgb(0x0b0d12), 0.62), Color::rgb(0x14171d)) } else { (accent.mix(Color::rgb(0xffffff), 0.66), accent.mix(Color::rgb(0xffffff), 0.88)) };
        ui.p.fill(a, 16.0, Fill::Slant(sky.0, sky.1));
        let clip = ui.p.clip(a);
        // a sheet to write on
        let page = Area::new(a.x + 44.0, a.y + 26.0, a.w - 88.0, a.h);
        ui.p.shadow(page, 12.0, 22.0, 6.0, Color(0x2a10_1828));
        ui.p.fill(page, 12.0, if dark { Color::rgb(0x1d2026) } else { Color::rgb(0xffffff) });
        let line = if dark { Color::rgb(0x353a44) } else { Color::rgb(0xe6e9ef) };
        for (i, w) in [0.62].into_iter().enumerate() {
            ui.p.fill(Area::new(page.x + 28.0, page.y + 24.0 + 18.0 * i as f32, page.w * w, 7.0), 3.5, line);
        }
        for (i, w) in [0.86, 0.9, 0.74, 0.88, 0.6].into_iter().enumerate() {
            ui.p.fill(Area::new(page.x + 28.0, page.y + 86.0 + 22.0 * i as f32, page.w * w, 7.0), 3.5, line);
        }

        let whole = TYPED.len() as f64 / PACE + REST;
        let at = ui.now % whole;
        let n = (at * PACE) as usize;
        let done = n >= TYPED.len();
        let inline = self.control.is_on("look.inline");
        let text = if done { "春暖花开" } else if inline { TYPED[n].0 } else { "" };
        let ink = if dark { Color::rgb(0xeceef2) } else { Color::rgb(0x1c1f26) };
        let place = Area::new(page.x + 28.0, page.y + 40.0, 300.0, 28.0);
        let w = ui.p.text(place, text, Type::new(19.0), Align::Left, ink);
        let blink = (ui.now * 1.6).fract() < 0.55 || !done;
        if blink {
            // letters that are not words yet have a line below them
            if inline && !done {
                ui.p.fill(Area::new(place.x, place.y + 26.0, w, 1.5), 0.0, accent);
            }
            ui.p.fill(Area::new(place.x + w + 2.0, place.y + 4.0, 1.6, 21.0), 0.0, accent);
        }
        if !done {
            let count = self.control.number("look.count").clamp(3, 9) as usize;
            let (letters, words) = TYPED[n];
            let c = shown(letters, &words[..count], n + 1 == TYPED.len());
            // as large as it is on the screen, unless it does not fit
            let mut dpi = 96.0 * ui.p.scale;
            let mut p = self.preview(&format!("stage{n}.{count}"), &[], &c, dpi);
            let room = ((a.h - 96.0) * ui.p.scale, (page.w - 20.0) * ui.p.scale);
            let last = shown(TYPED[11].0, &TYPED[11].1[..count], true);
            let largest = self.preview(&format!("stage11.{count}"), &[], &last, dpi);
            let fit = (room.0 / largest.height as f32).min(room.1 / largest.width as f32).min(1.0);
            if fit < 1.0 {
                dpi *= fit;
                p = self.preview(&format!("stage{n}.{count}"), &[], &c, dpi);
            }
            ui.p.picture(place.x - 14.0, place.y + 24.0, &p);
        }
        ui.p.set_clip(clip);
        // until the next letter, or until the caret blinks
        let blink = (ui.now * 1.6).fract();
        let left = if done { (if blink < 0.55 { 0.55 - blink } else { 1.0 - blink }) / 1.6 } else { 1.0 / PACE - (at * PACE).fract() / PACE };
        ui.part(a, |ui| ui.after(left as f32 + 0.004));

        // letters in the document or in the window
        let b = Area::new(a.x + a.w - 172.0, a.y + a.h - 44.0, 38.0, 32.0);
        let touch = ui.touch(id("inline", 0), b);
        ui.p.fill(b, 16.0, if inline { accent } else if dark { Color(0xb000_0000) } else { Color(0xd0ff_ffff) });
        let (x, y) = b.center();
        ui.p.icon(Icon::TextCursorInput, x, y, 18.0, if inline { t.on_accent } else { t.dim.mix(accent, touch.warm) });
        const INLINE: Label = Label::new(
            "拼音写在哪里\n点亮时，还没选字的拼音直接写在文档里；不点亮，写在候选窗里。",
            "拼音寫在哪裏\n點亮時，還沒選字的拼音直接寫在文檔裏；不點亮，寫在候選窗裏。",
            "Where the letters are\nLit: letters that are not words yet stand in the document. Otherwise they are in the window.",
        );
        ui.hint(b, INLINE.get(self.lang));
        if touch.clicked {
            self.change("look.inline", if inline { "off" } else { "on" });
        }

        // light, dark, or as Windows is
        let now = self.control.get("look.theme").unwrap_or_default();
        let bar = Area::new(a.x + a.w - 122.0, a.y + a.h - 44.0, 108.0, 32.0);
        ui.p.fill(bar, 16.0, if dark { Color(0xb000_0000) } else { Color(0xd0ff_ffff) });
        for (i, (name, icon)) in [("auto", Icon::SunMoon), ("light", Icon::Sun), ("dark", Icon::Moon)].into_iter().enumerate() {
            let b = bar.column(i, 3, 0.0);
            let touch = ui.touch(id("theme", i), b);
            if now == name {
                ui.p.fill(b.grown(-3.0), 13.0, accent);
            }
            let color = if now == name { t.on_accent } else { t.dim.mix(accent, touch.warm) };
            let (x, y) = b.center();
            ui.p.icon(icon, x, y, 17.0, color);
            const ABOUT: [Label; 3] = [
                Label::new("跟着 Windows\nWindows 换成深色，候选窗也换。", "跟著 Windows\nWindows 換成深色，候選窗也換。", "As Windows is\nDark when Windows is dark."),
                Label::new("一直用浅色", "一直用淺色", "Always light"),
                Label::new("一直用深色", "一直用深色", "Always dark"),
            ];
            ui.hint(b, ABOUT[i].get(self.lang));
            if touch.clicked {
                self.change("look.theme", name);
            }
        }
    }

    fn layouts(&mut self, ui: &mut Ui, a: Area) {
        const NAMES: [(&str, Label); 3] = [
            ("vertical", Label::new("竖排", "豎排", "List")),
            ("horizontal", Label::new("横排", "橫排", "Row")),
            ("upright", Label::new("直书", "直書", "Upright")),
        ];
        let now = self.control.get("look.layout").unwrap_or_default();
        for (i, (value, name)) in NAMES.into_iter().enumerate() {
            let b = a.column(i, 3, 12.0);
            if choice(ui, id("layout", i), b, now == value) {
                self.change("look.layout", value);
            }
            const ABOUT: [Label; 3] = [
                Label::new("竖排\n候选字一行一个，从上往下看。", "豎排\n候選字一行一個，從上往下看。", "List\nOne candidate in each line."),
                Label::new("横排\n候选字排成一行，占的地方小。", "橫排\n候選字排成一行，佔的地方小。", "Row\nAll candidates in one line. Takes little room."),
                Label::new("直书\n每个候选字竖着写，从右往左排，像古书。", "直書\n每個候選字豎著寫，從右往左排，像古書。", "Upright\nWritten from top to bottom, like old books."),
            ];
            ui.hint(b, ABOUT[i].get(self.lang));
            let words: &[&str] = if value == "horizontal" { &["春", "纯", "唇"] } else { &["春", "纯", "唇", "蠢"] };
            let c = shown("chun", words, false);
            self.picture_in(ui, Area::new(b.x + 4.0, b.y + 6.0, b.w - 8.0, b.h - 38.0), "layout", &[("look.layout", value), ("look.size", "13")], &c, 80.0);
            caption(ui, b, name.get(self.lang), now == value);
        }
    }
    /// A candidate window in the middle of a box, not larger than the box.
    pub(super) fn picture_in(&mut self, ui: &mut Ui, a: Area, name: &str, other: &[(&str, &str)], c: &Shown, dpi: f32) {
        let scale = ui.p.scale;
        let mut dpi = dpi * scale;
        let mut p = self.preview(name, other, c, dpi);
        // the shadow around it may be cut off
        let fit = (a.w * scale / p.width as f32).min(a.h * scale / p.height as f32) * 1.16;
        if fit < 1.0 {
            dpi *= fit;
            p = self.preview(name, other, c, dpi);
        }
        let clip = ui.p.clip(a.grown(3.0));
        ui.p.picture(a.x + (a.w - p.width as f32 / scale) / 2.0, a.y + (a.h - p.height as f32 / scale) / 2.0, &p);
        ui.p.set_clip(clip);
    }

    fn colors(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        let t = ui.theme;
        const TITLE: Label = Label::new("颜色", "顏色", "Color");
        const ABOUT: Label = Label::new("选中的候选字用这个颜色", "選中的候選字用這個顏色", "of the chosen candidate");
        title(ui, a, TITLE.get(self.lang), ABOUT.get(self.lang));
        let now = self.control.get("look.color").unwrap_or_default();
        let dark = if self.dark_window() { "dark" } else { "light" };
        let cell = Area::new(a.x + 10.0, a.y + 38.0, a.w - 20.0, 56.0);
        for (i, color) in COLORS.iter().enumerate() {
            let b = Area { y: cell.y + (i / 5) as f32 * 58.0, ..cell }.column(i % 5, 5, 0.0);
            let (x, y) = b.center();
            let touch = ui.touch(id("color", i), Area::new(x - 22.0, y - 22.0, 44.0, 44.0));
            let on = now == *color;
            let style = self.control.style(dark == "dark", &[("look.theme", dark), ("look.color", color)]);
            let c = from_style(style.hilited_candidate_back_color);
            let lit = ui.ease(id("lit", i), on as u8 as f32, 18.0);
            ui.p.circle(x, y, 17.0 + 4.0 * lit, c.fade(0.28 * lit));
            ui.p.circle(x, y, 14.5 + 1.5 * touch.warm, Fill::Down(c.mix(Color::rgb(0xffffff), 0.16), c));
            if on {
                ui.p.icon(Icon::Check, x, y, 16.0, Color::rgb(0xffffff));
            }
            const NAMES: [Label; 8] = [
                Label::new("蓝", "藍", "Blue"),
                Label::new("青", "青", "Teal"),
                Label::new("绿", "綠", "Green"),
                Label::new("橙", "橙", "Orange"),
                Label::new("红", "紅", "Red"),
                Label::new("粉", "粉", "Pink"),
                Label::new("紫", "紫", "Violet"),
                Label::new("墨", "墨", "Ink"),
            ];
            ui.hint(Area::new(x - 22.0, y - 22.0, 44.0, 44.0), NAMES[i % NAMES.len()].get(self.lang));
            if touch.clicked {
                self.change("look.color", color);
            }
        }
        // the schemes of the official Weasel are all still there
        let b = Area { y: cell.y + 58.0, ..cell }.column(4, 5, 0.0);
        let other = !COLORS.contains(&now.as_str());
        let (x, y) = b.center();
        let b = Area { x: x - 40.0, w: 62.0, ..b };
        let touch = ui.touch(id("schemes", 0), b);
        for (i, c) in [0xe5484d, 0xf0a020, 0x2b9348, 0x2f6bed].into_iter().enumerate() {
            ui.p.circle(x - 28.0 + 12.0 * i as f32, y, 8.0 + touch.warm, Color::rgb(c));
        }
        const NAME: Label = Label::new("官方配色", "官方配色", "More");
        ui.say(Area::new(b.x - 10.0, y + 11.0, b.w + 20.0, 16.0), NAME.get(self.lang), Type { size: 11.0, bold: other }, Align::Center, if other { t.accent } else { t.dim });
        if other {
            ui.p.stroke(Area::new(b.x - 4.0, y - 13.0, b.w + 2.0, 26.0), 13.0, 2.0, t.accent);
        }
        const MORE: Label = Label::new("官方配色\n官方小狼毫带的几十种配色，一个不少。", "官方配色\n官方小狼毫帶的幾十種配色，一個不少。", "More schemes\nAll color schemes of the official Weasel.");
        ui.hint(b, MORE.get(self.lang));
        if touch.clicked {
            (self.above, self.scroll) = (Some(Above::Schemes), 0.0);
        }
    }

    fn sizes(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        let t = ui.theme;
        const RANGE: (f32, f32) = (9.0, 28.0);
        let now = self.control.number("look.size") as f32;
        const TITLE: Label = Label::new("字号", "字號", "Size");
        title(ui, a, TITLE.get(self.lang), &format!("{now:.0}"));
        const ABOUT: Label = Label::new("字号\n左右拖动，松手就生效。", "字號\n左右拖動，鬆手就生效。", "Size\nDrag it. It counts when you let go.");
        ui.hint(a, ABOUT.get(self.lang));
        let y = a.y + a.h / 2.0 + 12.0;
        ui.p.text(Area::new(a.x + 12.0, y - 20.0, 24.0, 40.0), "字", Type::new(13.0), Align::Center, t.dim);
        ui.p.text(Area::new(a.x + a.w - 48.0, y - 25.0, 40.0, 50.0), "字", Type::new(28.0), Align::Center, t.text);
        let bar = Area::new(a.x + 48.0, y - 8.0, a.w - 108.0, 16.0);
        if let Some(v) = slider(ui, id("size", 0), bar, ((now - RANGE.0) / (RANGE.1 - RANGE.0)).clamp(0.0, 1.0)) {
            let new = (RANGE.0 + v * (RANGE.1 - RANGE.0)).round();
            if new != now {
                self.try_out("look.size", &new.to_string());
            }
        }
    }

    /// How many candidates there are: a small window with so many lines, and a step up or down.
    fn counts(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        let t = ui.theme;
        let now = self.control.number("look.count").clamp(3, 9);
        const TITLE: Label = Label::new("每页候选", "每頁候選", "Per page");
        title(ui, a, TITLE.get(self.lang), &now.to_string());
        const ABOUT: Label = Label::new("每页候选\n一次看到几个候选字，3 到 9 个。", "每頁候選\n一次看到幾個候選字，3 到 9 個。", "Per page\nHow many candidates are shown at once, 3 to 9.");
        ui.hint(a, ABOUT.get(self.lang));
        let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0 + 12.0);
        for (i, (icon, step, x)) in [(Icon::Minus, -1, a.x + 24.0), (Icon::Plus, 1, a.x + a.w - 24.0)].into_iter().enumerate() {
            let touch = ui.touch(id("count", i), Area::new(x - 16.0, cy - 16.0, 32.0, 32.0));
            let possible = (3..=9).contains(&(now + step));
            ui.p.circle(x, cy, 15.0, t.soft.fade(touch.warm * possible as u8 as f32));
            ui.p.icon(icon, x, cy, 17.0, if possible { t.accent } else { t.faint.fade(0.5) });
            if touch.clicked && possible {
                self.change("look.count", &(now + step).to_string());
            }
        }
        let h = ((a.h - 56.0) / 9.0).min(10.0);
        let all = now as f32 * h;
        for i in 0..now {
            let line = Area::new(cx - 25.0, cy - all / 2.0 + i as f32 * h, if i == 0 { 50.0 } else { 34.0 + (i * 7 % 13) as f32 }, h - 3.0);
            ui.p.fill(line, 2.0, if i == 0 { t.accent } else { t.faint.fade(0.55) });
        }
    }

    fn fonts(&mut self, ui: &mut Ui, a: Area) {
        const TILES: [&str; 4] = [USUAL_FONT, "DengXian", "SimSun", "KaiTi"];
        let now = self.control.get("look.font").unwrap_or_default();
        let t = ui.theme;
        for (i, font) in TILES.into_iter().chain([""]).enumerate() {
            let b = a.column(i, 5, 10.0);
            let on = if font.is_empty() { !TILES.contains(&now.as_str()) } else { now == font };
            if choice(ui, id("font", i), b, on) {
                match font {
                    "" => (self.above, self.scroll) = (Some(Above::Fonts), 0.0),
                    _ => self.change("look.font", font),
                }
            }
            const NAMES: [Label; 5] = [
                Label::new("雅黑", "雅黑", "YaHei"),
                Label::new("等线", "等線", "DengXian"),
                Label::new("宋体", "宋體", "SimSun"),
                Label::new("楷体", "楷體", "KaiTi"),
                Label::new("更多字体", "更多字體", "More"),
            ];
            caption(ui, Area { h: b.h - 8.0, ..b }, NAMES[i].get(self.lang), on);
            const ABOUT: Label = Label::new("候选窗用的字体", "候選窗用的字體", "The font of the candidate window");
            const MORE: Label = Label::new("更多字体\n这台电脑上所有的中文字体。", "更多字體\n這台電腦上所有的中文字體。", "More\nAll Chinese fonts on this computer.");
            ui.hint(b, if font.is_empty() { MORE } else { ABOUT }.get(self.lang));
            let b = Area { h: b.h - 24.0, ..b };
            if font.is_empty() {
                let (x, y) = b.center();
                let family = if on { now.clone() } else { String::new() };
                match on {
                    true => _ = ui.p.text_with(b, "春", Type::new(28.0), Align::Center, t.accent, &family),
                    false => (0..3).for_each(|k| ui.p.circle(x - 9.0 + 9.0 * k as f32, y, 2.4, t.dim)),
                }
            } else {
                ui.p.text_with(b, "春", Type::new(28.0), Align::Center, if on { t.accent } else { t.text }, font);
            }
        }
    }

    /// All color schemes, or all fonts, as pictures.
    pub(super) fn draw_above(&mut self, ui: &mut Ui) {
        let Some(above) = self.above else { return };
        let t = ui.theme;
        let come = ui.ease(id("above", 0), 1.0, 1000.0);
        ui.p.fill(Area::new(0.0, 0.0, SIZE.0, SIZE.1), 0.0, Color(0x6010_1420).fade(come));
        let a = Area::new(110.0, 50.0, SIZE.0 - 220.0, SIZE.1 - 100.0);
        ui.p.shadow(a, 18.0, 30.0, 10.0, Color(0x5010_1420));
        ui.p.fill(a, 18.0, t.back);
        let schemes = if above == Above::Schemes { self.control.other_schemes() } else { Vec::new() };
        if above == Above::Fonts && self.fonts.is_none() {
            let mut fonts = ui.p.tools.chinese_fonts();
            fonts.sort_by_key(|f| (f.0.is_ascii(), f.0.clone()));
            self.fonts = Some(fonts);
        }
        let fonts = self.fonts.clone().unwrap_or_default();
        let (n, across, high) = if above == Above::Schemes { (schemes.len(), 4, 138.0) } else { (fonts.len(), 5, 104.0) };
        let inner = Area::new(a.x + 18.0, a.y + 18.0, a.w - 36.0, a.h - 36.0);
        let rows = n.div_ceil(across) as f32;
        let most = (rows * (high + 12.0) - 12.0 - inner.h).max(0.0);
        self.scroll = (self.scroll + ui.input.wheel * 90.0).clamp(0.0, most);
        let up = ui.ease(id("scroll", 0), self.scroll, 22.0);
        let clip = ui.p.clip(Area::new(a.x, a.y + 8.0, a.w, a.h - 16.0));
        let mut chosen = None;
        for i in 0..n {
            let b = Area::new(inner.x, inner.y + (i / across) as f32 * (high + 12.0) - up, inner.w, high).column(i % across, across, 12.0);
            if b.y + b.h < a.y || b.y > a.y + a.h {
                continue;
            }
            if above == Above::Schemes {
                let (key, name) = &schemes[i];
                let on = self.control.get("look.color").as_deref() == Some(key);
                if choice(ui, id("scheme", i), b, on) {
                    chosen = Some(("look.color", key.clone()));
                }
                let c = shown("chun", &["春", "纯", "唇"], false);
                self.picture_in(ui, Area::new(b.x + 4.0, b.y + 6.0, b.w - 8.0, b.h - 36.0), "scheme", &[("look.color", key), ("look.size", "13")], &c, 72.0);
                let own = name.split('／').next().unwrap_or(name);
                ui.p.text(Area::new(b.x + 6.0, b.y + b.h - 26.0, b.w - 12.0, 20.0), own, Type::new(12.0), Align::Center, t.dim);
            } else {
                let (own, latin) = &fonts[i];
                let on = self.control.get("look.font").as_deref() == Some(latin);
                if choice(ui, id("family", i), b, on) {
                    chosen = Some(("look.font", latin.clone()));
                }
                ui.p.text_with(Area { h: b.h - 26.0, ..b }, "春天", Type::new(27.0), Align::Center, t.text, latin);
                ui.p.text(Area::new(b.x + 6.0, b.y + b.h - 27.0, b.w - 12.0, 20.0), own, Type::new(11.5), Align::Center, t.dim);
            }
        }
        ui.p.set_clip(clip);
        if most > 0.0 {
            let h = inner.h * inner.h / (inner.h + most);
            ui.p.fill(Area::new(a.x + a.w - 10.0, inner.y + (inner.h - h) * up / most, 4.0, h), 2.0, t.faint.fade(0.7));
        }
        if let Some((name, value)) = chosen {
            self.change(name, &value);
        }
        // a click beside it closes it
        if ui.input.pressed && !a.has(ui.input.x, ui.input.y) {
            self.above = None;
            ui.more();
        }
    }
}
