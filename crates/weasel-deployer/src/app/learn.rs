// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Learning from documents: one place to drop them, and a picture of what has been learned.
use super::parts::*;
use super::*;
use crate::work::{Doing, Fate};
use doc_text::Error;

/// A document that has been learned.
pub struct Known {
    /// Of the file with its words.
    pub file: String,
    pub bytes: u64,
}
#[derive(Default)]
pub struct Learn {
    known: Vec<Known>,
    /// Terms that the user uses, the most important ones first, with a weight.
    terms: Vec<(String, f32)>,
    /// As of which change; None: not read yet.
    seen: Option<usize>,
    scroll: f32,
    /// Where each term of the picture is, for the size it was made for.
    cloud: Vec<(String, Area, f32)>,
}

/// So many terms are in the picture at most.
const TERMS: usize = 46;

impl App {
    fn read_known(&mut self) {
        let changes = self.work.status.lock().changes;
        if self.learn.seen == Some(changes) {
            return;
        }
        self.learn.seen = Some(changes);
        self.learn.cloud.clear();
        let user = self.user_folder();
        let mut known: Vec<(std::time::SystemTime, Known)> = std::fs::read_dir(user.join("texts"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| {
                let m = f.metadata().ok().filter(|m| m.is_file())?;
                Some((m.modified().ok()?, Known { file: f.file_name().to_string_lossy().into_owned(), bytes: m.len() }))
            })
            .collect();
        known.sort_by(|a, b| b.0.cmp(&a.0));
        self.learn.known = known.into_iter().map(|k| k.1).collect();
        // the pack that learning has written: word, code, weight; long terms say more than short words
        let pack = std::fs::read_to_string(user.join("my_texts.dict.yaml")).unwrap_or_default();
        let mut terms: Vec<(String, f32)> = pack
            .lines()
            .skip_while(|l| *l != "...")
            .filter_map(|l| {
                let mut f = l.split('\t');
                let (word, _, weight) = (f.next()?, f.next()?, f.next()?.parse::<f32>().ok()?);
                let n = word.chars().count();
                (n >= 3 && n <= 8).then(|| (word.to_string(), weight.sqrt() * n as f32))
            })
            .collect();
        terms.sort_by(|a, b| b.1.total_cmp(&a.1));
        terms.truncate(TERMS);
        self.learn.terms = terms;
    }

    pub(super) fn learn_page(&mut self, ui: &mut Ui) {
        self.read_known();
        let row = Area::new(PAGE.x, PAGE.y, PAGE.w, 362.0);
        self.drop_zone(ui, Area::new(row.x, row.y, 430.0, row.h));
        self.cloud(ui, Area::new(row.x + 446.0, row.y, row.w - 446.0, row.h));
        self.shelf(ui, Area::new(PAGE.x, row.y + row.h + 12.0, PAGE.w, PAGE.y + PAGE.h - row.y - row.h - 12.0));
    }

    fn drop_zone(&mut self, ui: &mut Ui, a: Area) {
        let t = ui.theme;
        let touch = ui.touch(id("drop", 0), a);
        let near = ui.ease(id("near", 0), (self.dragging || touch.over) as u8 as f32, 12.0);
        ui.p.fill(a, 18.0, t.card.mix(t.soft, near));
        // a dashed edge that runs when something is held over it
        let (r, len) = (18.0, 9.0);
        let run = if self.dragging { (ui.now as f32 * 26.0) % (2.0 * len) } else { 0.0 };
        let edge = t.faint.mix(t.accent, near);
        let (w, h) = (a.w - 2.0 * r, a.h - 2.0 * r);
        let arc = r * std::f32::consts::FRAC_PI_2;
        let whole = 2.0 * (w + h) + 4.0 * arc;
        let n = (whole / (2.0 * len)).round();
        let step = whole / n;
        let point = |mut s: f32| -> (f32, f32) {
            s = s.rem_euclid(whole);
            for side in 0..4 {
                let long = if side % 2 == 0 { w } else { h };
                let turn = |x: f32, y: f32| match side {
                    0 => (a.x + r + x, a.y + y),
                    1 => (a.x + a.w - y, a.y + r + x),
                    2 => (a.x + a.w - r - x, a.y + a.h - y),
                    _ => (a.x + y, a.y + a.h - r - x),
                };
                if s <= long {
                    return turn(s, 0.0);
                }
                s -= long;
                if s <= arc {
                    let v = s / r;
                    return turn(long + r * v.sin(), r - r * v.cos());
                }
                s -= arc;
            }
            (a.x + r, a.y)
        };
        for i in 0..n as usize {
            let s = i as f32 * step + run;
            let points: Vec<(f32, f32)> = (0..=3).map(|k| point(s + step * 0.5 * k as f32 / 3.0)).collect();
            ui.p.lines(&points, 1.8, edge);
        }
        if self.dragging {
            ui.more();
        }

        // sheets that fall into a head
        let (x, y) = (a.x + a.w / 2.0, a.y + 118.0);
        let open = near;
        let sheets: [(&str, f32, f32, f32); 5] = [("docx", -150.0, 4.0, 62.0), ("pdf", -82.0, -30.0, 74.0), ("md", 24.0, -34.0, 66.0), ("tex", 96.0, -2.0, 58.0), ("txt", -30.0, -52.0, 58.0)];
        for (i, (ending, dx, dy, size)) in sheets.into_iter().enumerate() {
            // they stir only while somebody comes near
            let float = (ui.now as f32 * 2.0 + i as f32 * 1.7).sin() * 3.0 * open;
            let pull = 1.0 - 0.32 * open;
            sheet(ui, x + dx * pull, y + dy * pull + float - 8.0 + 14.0 * open, size, ending);
        }
        if open > 0.0 {
            ui.part(a, |ui| ui.after(0.03));
        }
        let (cx, cy) = (x, a.y + 204.0);
        ui.p.circle(cx, cy + 3.0, 31.0 + 2.0 * near, t.mind.0.fade(0.22));
        let round = Area::new(cx - 29.0 - near * 2.0, cy - 29.0 - near * 2.0, 58.0 + near * 4.0, 58.0 + near * 4.0);
        ui.p.fill(round, 40.0, Fill::Slant(t.mind.0, t.mind.1));
        ui.p.icon(if self.dragging { Icon::Download } else { Icon::Plus }, cx, cy, 30.0, Color::rgb(0xffffff));
        const SAY: Label = Label::new("把写过的文章拖进来", "把寫過的文章拖進來", "Drop what you have written");
        ui.say(Area::new(a.x, a.y + 246.0, a.w, 26.0), SAY.get(self.lang), Type::bold(16.0), Align::Center, t.text);
        const OR: Label = Label::new("或者点这里选文件，整个文件夹也可以拖", "或者點這裏選檔案，整個資料夾也可以拖", "or click here to choose files. Folders can be dropped as well");
        ui.say(Area::new(a.x, a.y + 273.0, a.w, 20.0), OR.get(self.lang), Type::new(12.5), Align::Center, t.dim);
        const ABOUT: Label = Label::new(
            "导入文章\n读出里面的字，找出你常用的词和术语，以后打几个字母就出来。扫描的 PDF 会先认字。原来的文件不会动。",
            "導入文章\n讀出裏面的字，找出你常用的詞和術語，以後打幾個字母就出來。掃描的 PDF 會先認字。原來的檔案不會動。",
            "Add documents\nFinds the words and terms that you use, so that a few letters are enough. Scanned PDFs are read as well. The files stay as they are.",
        );
        ui.hint(a, ABOUT.get(self.lang));
        // the kinds, as colors with their names
        let kinds = ["pdf", "word", "txt", "md", "tex", "epub", "ppt", "html"];
        let w = 45.0;
        for (i, k) in kinds.into_iter().enumerate() {
            let b = Area::new(a.x + a.w / 2.0 - w * kinds.len() as f32 / 2.0 + i as f32 * w + 2.5, a.y + 312.0, w - 5.0, 20.0);
            let c = color_of(if k == "word" { "docx" } else if k == "ppt" { "pptx" } else { k });
            ui.p.fill(b, 10.0, c.fade(0.14));
            let c = if t.dark { c.mix(Color::rgb(0xffffff), 0.35) } else { c };
            ui.p.text(b, &k.to_uppercase(), Type::bold(10.0), Align::Center, c);
        }
        if touch.clicked && !self.work.is_busy() {
            self.choose_files();
        }
    }

    /// What has been learned: the terms of the user, the more he uses them the larger.
    fn cloud(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        let t = ui.theme;
        const TITLE: Label = Label::new("学到的词", "學到的詞", "Terms");
        const ABOUT: Label = Label::new("学到的词\n从你的文章里找出来的，字越大，用得越多。以后打字时它们会排得更靠前。", "學到的詞\n從你的文章裏找出來的，字越大，用得越多。以後打字時它們會排得更靠前。", "Terms\nFound in your documents, the larger the more often. They come earlier when you type.");
        ui.hint(a, ABOUT.get(self.lang));
        if self.learn.terms.is_empty() {
            title(ui, a, TITLE.get(self.lang), "");
            const NONE: Label = Label::new("还没有。导入文章以后，词会出现在这里", "還沒有。導入文章以後，詞會出現在這裏", "None yet. They appear here after an import");
            ui.say(Area::new(a.x, a.y + a.h - 62.0, a.w, 20.0), NONE.get(self.lang), Type::new(12.5), Align::Center, t.dim);
            let (x, y) = a.center();
            ui.p.icon(Icon::BookOpen, x, y - 12.0, 54.0, t.faint.fade(0.45));
            for i in 0..3 {
                ui.p.fill(Area::new(x - 40.0, y + 34.0 + 12.0 * i as f32, [80.0, 60.0, 44.0][i], 5.0), 2.5, t.faint.fade(0.22));
            }
            return;
        }
        let bytes: u64 = self.learn.known.iter().map(|k| k.bytes).sum();
        let n = ui.ease(id("characters", 0), bytes as f32 / 3.0, 6.0);
        title(ui, a, TITLE.get(self.lang), "");
        const READ: Label = Label::new("字，已经学完", "字，已經學完", "characters read");
        ui.p.text(Area::new(a.x + 16.0, a.y + 30.0, 220.0, 34.0), &short(n as usize, self.lang), Type::bold(24.0), Align::Left, t.accent);
        let w = ui.p.width(&short(n as usize, self.lang), Type::bold(24.0));
        ui.say(Area::new(a.x + 22.0 + w, a.y + 38.0, 140.0, 22.0), READ.get(self.lang), Type::new(13.0), Align::Left, t.dim);
        let room = Area::new(a.x + 16.0, a.y + 70.0, a.w - 32.0, a.h - 84.0);
        if self.learn.cloud.is_empty() {
            self.lay_out(ui, room);
        }
        for (i, (word, b, size)) in self.learn.cloud.iter().enumerate() {
            let come = ((ui.now - self.since.max(0.0)) as f32 * 3.0 - i as f32 * 0.05).clamp(0.0, 1.0);
            if come < 1.0 {
                ui.more();
            }
            let v = i as f32 / TERMS as f32;
            let color = if i % 3 == 0 { t.mind.0 } else if i % 3 == 1 { t.mind.1.mix(t.text, 0.25) } else { t.dim };
            ui.p.text(b.moved(0.0, (1.0 - come) * 8.0), word, Type { size: *size, bold: i < 6 }, Align::Center, color.fade((1.0 - 0.45 * v) * come));
        }
    }
    /// Finds a place for each term: from the middle outwards in a spiral, where nothing is yet.
    fn lay_out(&mut self, ui: &mut Ui, room: Area) {
        let terms = self.learn.terms.clone();
        let most = terms.first().map_or(1.0, |t| t.1).max(1.0);
        let (cx, cy) = room.center();
        let mut placed: Vec<Area> = Vec::new();
        for (word, weight) in terms {
            let size = 12.0 + 19.0 * (weight / most).powf(0.8);
            let w = ui.p.width(&word, Type { size, bold: placed.len() < 6 }) + 10.0;
            let h = size * 1.45;
            let free = (0..900).map(|k| k as f32 * 0.21).find_map(|v| {
                let b = Area::new(cx + 2.1 * v * v.cos() - w / 2.0, cy + 1.45 * v * v.sin() - h / 2.0, w, h);
                let inside = b.x >= room.x && b.y >= room.y && b.x + w <= room.x + room.w && b.y + h <= room.y + room.h;
                let apart = |p: &Area| b.x >= p.x + p.w || p.x >= b.x + w || b.y >= p.y + p.h || p.y >= b.y + h;
                (inside && placed.iter().all(apart)).then_some(b)
            });
            if let Some(b) = free {
                placed.push(b);
                self.learn.cloud.push((word, b, size));
            }
        }
    }

    /// Documents that are being read, and those that have been learned.
    fn shelf(&mut self, ui: &mut Ui, a: Area) {
        let t = ui.theme;
        let (doing, now) = {
            let s = self.work.status.lock();
            (s.doing, s.documents.clone())
        };
        struct Tile {
            name: String,
            ending: String,
            state: Option<Fate>,
            file: Option<String>,
            size: usize,
        }
        let busy = matches!(doing, Doing::Reading | Doing::Learning);
        let mut tiles: Vec<Tile> = Vec::new();
        for d in &now {
            // what could not be read stays until the next time; what was learned is among the others
            if busy || matches!(d.fate, Fate::Failed(_)) {
                let ending = ending_of(&d.name);
                tiles.push(Tile { name: without_ending(&d.name).to_string(), ending, state: Some(d.fate.clone()), file: None, size: 0 });
            }
        }
        for k in self.learn.known.iter().filter(|k| !busy || !now.iter().any(|d| k.file == crate::work::kept_name(d.name.as_ref()))) {
            tiles.push(Tile { name: without_ending(&k.file).to_string(), ending: ending_of(&k.file), state: None, file: Some(k.file.clone()), size: k.bytes as usize / 3 });
        }
        // a line above it
        let known = self.learn.known.len();
        const LEARNING: Label = Label::new("正在学", "正在學", "Learning");
        const READING: Label = Label::new("正在读", "正在讀", "Reading");
        const SHELF: Label = Label::new("学过的文章 #", "學過的文章 #", "Documents #");
        const FORGET: Label = Label::new("点 × 就忘掉那一篇", "點 × 就忘掉那一篇", "× forgets one");
        const EMPTY: Label = Label::new("还没有学过文章", "還沒有學過文章", "No documents yet");
        let line = match doing {
            Doing::Learning => LEARNING.get(self.lang).to_string(),
            Doing::Reading => READING.get(self.lang).to_string(),
            _ if known > 0 => SHELF.get(self.lang).replace('#', &known.to_string()),
            _ => EMPTY.get(self.lang).to_string(),
        };
        let about = if known > 0 && !busy { FORGET.get(self.lang) } else { "" };
        title(ui, Area::new(a.x - 14.0, a.y - 9.0, a.w, 30.0), &line, about);
        let a = Area::new(a.x, a.y + 30.0, a.w, a.h - 30.0);
        if tiles.is_empty() {
            // an empty shelf
            for i in 0..5 {
                let b = Area { h: 72.0, ..a }.column(i, 5, 12.0);
                ui.p.stroke(b, 14.0, 1.5, t.faint.fade(0.22));
            }
            return;
        }
        const FORGETS: Label = Label::new("忘掉这篇\n从它学来的词不再优先。你自己的文件不会动。", "忘掉這篇\n從它學來的詞不再優先。你自己的檔案不會動。", "Forget it\nIts words are no longer preferred. Your file stays as it is.");
        const ACROSS: usize = 4;
        let (h, gap) = (72.0, 12.0);
        let rows = tiles.len().div_ceil(ACROSS) as f32;
        let most = (rows * (h + gap) - gap - a.h).max(0.0);
        if ui.input.y > a.y {
            self.learn.scroll = (self.learn.scroll + ui.input.wheel * 84.0).clamp(0.0, most);
        }
        let up = ui.ease(id("shelf", 0), self.learn.scroll.min(most), 20.0);
        let clip = ui.p.clip(Area::new(a.x - 6.0, a.y - 4.0, a.w + 12.0, a.h + 14.0));
        for (i, tile) in tiles.iter().enumerate() {
            let b = Area::new(a.x, a.y + (i / ACROSS) as f32 * (h + gap) - up, a.w, h).column(i % ACROSS, ACROSS, gap);
            if b.y + b.h < a.y - 4.0 || b.y > a.y + a.h {
                continue;
            }
            card(ui, b);
            sheet(ui, b.x + 14.0, b.y + 13.0, 46.0, if tile.ending.is_empty() { "txt" } else { &tile.ending });
            let line = Area::new(b.x + 62.0, b.y + 14.0, b.w - 92.0, 20.0);
            // the name is that of the user's own file, not something that he has to read
            ui.p.text(line, &tile.name, Type::new(13.0), Align::Left, t.text);
            let below = Area { y: line.y + 23.0, ..line };
            let sign = (b.x + b.w - 21.0, b.y + b.h / 2.0);
            match &tile.state {
                None => {
                    ui.p.text(below, &short(tile.size, self.lang), Type::new(12.0), Align::Left, t.dim);
                    let touch = ui.touch(id("forget", i), Area::new(sign.0 - 14.0, sign.1 - 14.0, 28.0, 28.0));
                    ui.hint(Area::new(sign.0 - 14.0, sign.1 - 14.0, 28.0, 28.0), FORGETS.get(self.lang));
                    ui.p.circle(sign.0, sign.1, 13.0, t.bad.fade(0.14 * touch.warm));
                    ui.p.icon(Icon::X, sign.0, sign.1, 14.0, t.faint.mix(t.bad, touch.warm));
                    if touch.clicked
                        && let Some(f) = &tile.file
                    {
                        self.work.add(Job::Forget(f.clone()));
                    }
                }
                Some(Fate::Waiting) => ui.p.ring(sign.0, sign.1, 8.0, 2.5, 0.0, 1.0, t.line),
                Some(Fate::Reading(v)) => {
                    ui.p.ring(sign.0, sign.1, 8.0, 2.5, 0.0, 1.0, t.line);
                    ui.p.ring(sign.0, sign.1, 8.0, 2.5, 0.0, v.max(0.06), t.accent);
                    ui.p.fill(Area { h: 4.0, y: below.y + 8.0, ..below }, 2.0, t.line);
                    ui.p.fill(Area { h: 4.0, y: below.y + 8.0, w: below.w * v, ..below }, 2.0, t.accent);
                }
                Some(Fate::Learned) => match doing {
                    // read, and now the words are being found
                    Doing::Learning => ui.p.ring(sign.0, sign.1, 8.0, 2.5, ui.now as f32 * 1.4, 0.3, t.mind.0),
                    _ => ui.p.icon(Icon::Check, sign.0, sign.1, 17.0, t.good),
                },
                Some(Fate::Failed(e)) => {
                    ui.say(below, reason(e).get(self.lang), Type::new(12.0), Align::Left, t.bad);
                    let icon = if matches!(e, Error::Locked) { Icon::Lock } else { Icon::X };
                    ui.p.icon(icon, sign.0, sign.1, 15.0, t.bad);
                }
            }
        }
        ui.p.set_clip(clip);
        if busy {
            ui.after(0.03);
        }
    }
}

/// Why nothing was learned, in as few words as possible.
fn reason(e: &Error) -> Label {
    match e {
        Error::Unknown => Label::new("认不出这种文件", "認不出這種檔案", "Unknown kind of file"),
        Error::Locked => Label::new("有密码", "有密碼", "Needs a password"),
        Error::Scanned(_) => Label::new("全是图片，认不出字", "全是圖片，認不出字", "Only pictures"),
        Error::Damaged(_) => Label::new("里面没有字", "裏面沒有字", "No words in it"),
        Error::TooLarge => Label::new("太大了", "太大了", "Too large"),
        Error::Io(_) => Label::new("打不开，是不是正开着", "打不開，是不是正開着", "Cannot be opened"),
        Error::Stopped => Label::new("停了", "停了", "Stopped"),
    }
}
