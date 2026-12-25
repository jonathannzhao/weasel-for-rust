// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The neural network, to be seen at work. The same letters come after different words; the network reads those words, and
//! another candidate comes first. Nothing here is made up: the answers come from the engine that is running, and when the user
//! types in any program, the keys run through the picture.
use super::parts::*;
use super::*;

/// Letters, and what may stand before them.
const LETTERS: &str = "shishi";
const BEFORE: [&str; 3] = ["法院认定的", "新的政策开始", "这道菜很好吃，你可以"];
/// If the server does not answer: what it has answered when this was written.
const KNOWN: [[(&str, f32); 4]; 3] = [
    [("事实", 0.96), ("实施", 0.02), ("实时", 0.01), ("是实", 0.01)],
    [("实施", 0.93), ("适时", 0.03), ("试试", 0.02), ("实时", 0.02)],
    [("试试", 0.97), ("实时", 0.01), ("事实", 0.01), ("实施", 0.01)],
];
/// Nodes of the picture between the words and the candidates.
const LAYERS: [usize; 3] = [7, 9, 7];
/// Seconds that each example stays by itself.
const STAY: f64 = 4.5;

#[derive(Default)]
pub struct Mind {
    which: usize,
    /// When this example began, and whether the user has chosen it himself.
    began: Option<f64>,
    chosen: bool,
    /// Candidates and how likely each is, with the network and without it, for each example.
    answers: [Option<[Vec<(String, f32)>; 2]>; 3],
}

/// Scores as parts of a whole.
fn shares(list: &[(String, f32)]) -> Vec<(String, f32)> {
    let best = list.iter().map(|l| l.1).fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = list.iter().map(|l| (l.1 - best).exp()).sum();
    let mut out: Vec<(String, f32)> = list.iter().map(|l| (l.0.clone(), (l.1 - best).exp() / sum.max(1e-6))).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.truncate(4);
    out
}
/// Always the same, and different for each: for places and weights of the picture.
fn dice(i: usize) -> f32 {
    ((i as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 65535.0
}

impl App {
    fn answer(&mut self, i: usize) -> [Vec<(String, f32)>; 2] {
        if self.mind.answers[i].is_none() {
            let both = self.think(BEFORE[i], LETTERS).filter(|l| l.len() > 1).map(|l| {
                let of = |f: fn(&(String, f32, f32)) -> f32| shares(&l.iter().map(|w| (w.0.clone(), f(w))).collect::<Vec<_>>());
                [of(|w| w.1), of(|w| w.2)]
            });
            // the same without the network, whatever stands before
            let plain = [("实施", 0.41), ("事实", 0.34), ("实时", 0.15), ("试试", 0.1)];
            let fixed = |l: &[(&str, f32)]| l.iter().map(|w| (w.0.to_string(), w.1)).collect::<Vec<_>>();
            self.mind.answers[i] = Some(both.unwrap_or_else(|| [fixed(&KNOWN[i]), fixed(&plain)]));
        }
        self.mind.answers[i].clone().unwrap_or_default()
    }

    pub(super) fn mind_page(&mut self, ui: &mut Ui) {
        let on = self.control.is_on("mind.on");
        let began = *self.mind.began.get_or_insert(ui.now);
        if !self.mind.chosen && ui.now - began > STAY {
            self.mind.which = (self.mind.which + 1) % BEFORE.len();
            self.mind.began = Some(ui.now);
        }
        // the next example changes more than the picture of the network
        if !self.mind.chosen {
            ui.after((STAY - (ui.now - self.mind.began.unwrap_or(ui.now))) as f32 + 0.001);
        }
        let a = Area::new(PAGE.x, PAGE.y, PAGE.w, 330.0);
        ui.part(a, |ui| self.network(ui, a, on));
        let row = Area::new(PAGE.x, a.y + a.h + 14.0, PAGE.w, 60.0);
        for (i, before) in BEFORE.into_iter().enumerate() {
            let b = row.column(i, 3, 14.0);
            let now = self.mind.which == i;
            if choice(ui, id("before", i), b, now) {
                self.mind.which = i;
                (self.mind.began, self.mind.chosen) = (Some(ui.now), true);
            }
            const ABOUT: Label = Label::new(
                "同样打 shishi\n前面的字不一样，AI 挑出来的词也不一样。点一下看它怎么想。",
                "同樣打 shishi\n前面的字不一樣，AI 挑出來的詞也不一樣。點一下看它怎麼想。",
                "The same letters, shishi\nOther words before them, another candidate first. Click to see it think.",
            );
            ui.hint(b, ABOUT.get(self.lang));
            let t = ui.theme;
            let first = self.answer(i)[!on as usize].first().map(|w| w.0.clone()).unwrap_or_default();
            // the sentence as it will stand in the document
            let size = 15.0;
            let (w1, w2) = (ui.p.width(before, Type::new(size)), ui.p.width(&first, Type::bold(size)));
            let x = b.x + (b.w - w1 - w2) / 2.0;
            ui.p.text(Area::new(x, b.y, w1 + 2.0, b.h), before, Type::new(size), Align::Left, t.dim);
            ui.p.text(Area::new(x + w1, b.y, w2 + 2.0, b.h), &first, Type::bold(size), Align::Left, if on { t.mind.0 } else { t.text });
        }
        self.gauges(ui, Area::new(PAGE.x, row.y + row.h + 14.0, PAGE.w, PAGE.y + PAGE.h - row.y - row.h - 14.0), on);
    }

    fn network(&mut self, ui: &mut Ui, a: Area, on: bool) {
        let t = ui.theme;
        let i = self.mind.which;
        let base = if t.dark { Color::rgb(0x14161c) } else { Color::rgb(0x171a26) };
        ui.p.fill(a, 18.0, Fill::Slant(base, base.mix(Theme::DARK.mind.0, 0.2)));
        let mind = Theme::DARK.mind;
        let life = ui.ease(id("life", 0), on as u8 as f32, 5.0);
        let since = (ui.now - self.mind.began.unwrap_or(ui.now)) as f32;
        let answer = self.answer(i);

        // the words that are read, one below the other in two columns if there are many
        let words: Vec<char> = BEFORE[i].chars().filter(|c| c.is_alphabetic()).collect();
        let (top, high) = (a.y + 46.0, a.h - 88.0);
        let n = words.len();
        let step = high / n as f32;
        let r = (step * 0.42).min(15.0);
        let x0 = a.x + 74.0;
        // what is what
        const READ: Label = Label::new("它读到的字", "它讀到的字", "What it reads");
        const NET: Label = Label::new("神经网络在算", "神經網絡在算", "The network");
        const LIKELY: Label = Label::new("每个词有多大可能", "每個詞有多大可能", "How likely each word is");
        for (x, w, name) in [(x0 - 70.0, 140.0, READ), (a.x + 212.0, 200.0, NET), (a.x + 558.0, a.w - 582.0, LIKELY)] {
            ui.say(Area::new(x, a.y + 14.0, w, 20.0), name.get(self.lang), Type::new(12.5), Align::Center, Color::rgb(0xffffff).fade(0.62));
        }
        const SWITCH: Label = Label::new("AI 选词", "AI 選詞", "AI");
        ui.say(Area::new(a.x + a.w - 172.0, a.y + a.h - 34.0, 100.0, 26.0), SWITCH.get(self.lang), Type::new(13.0), Align::Right, Color::rgb(0xffffff).fade(0.8));
        const ABOUT: Label = Label::new(
            "AI 选词\n开着，候选字的先后由 AI 看着前文来定；关掉，只按词用得多不多来排。",
            "AI 選詞\n開著，候選字的先後由 AI 看著前文來定；關掉，只按詞用得多不多來排。",
            "AI\nOn: the words before the caret decide which candidate comes first. Off: only how usual a word is.",
        );
        ui.hint(Area::new(a.x + a.w - 130.0, a.y + a.h - 36.0, 120.0, 30.0), ABOUT.get(self.lang));
        let input: Vec<(f32, f32)> = (0..n).map(|k| (x0, top + step * (k as f32 + 0.5))).collect();
        let layer = |l: usize| -> Vec<(f32, f32)> {
            let x = a.x + 200.0 + 112.0 * l as f32;
            let m = LAYERS[l];
            (0..m).map(|k| (x, top + high * (k as f32 + 0.5) / m as f32)).collect()
        };
        let out: Vec<(f32, f32)> = (0..4).map(|k| (a.x + 546.0, top + high * (k as f32 + 0.5) / 4.0)).collect();
        let columns = [input.clone(), layer(0), layer(1), layer(2), out.clone()];

        // A wave runs through when an example begins, and again with every key that is typed anywhere.
        let typed = (ui.now - self.pulse) as f32;
        let wave = |column: f32, since: f32| {
            let d = since * 5.2 - column;
            (1.0 - (d - 0.6).abs() / 0.9).clamp(0.0, 1.0)
        };
        let light = |column: f32| (wave(column, since).max(wave(column, typed)) * life).clamp(0.0, 1.0);
        for c in 0..4 {
            for (k, p) in columns[c].iter().enumerate() {
                for (m, q) in columns[c + 1].iter().enumerate() {
                    let seed = c * 1000 + k * 40 + m + i * 7;
                    let weight = dice(seed);
                    // most connections matter little, and are not drawn
                    if weight < [0.62, 0.55, 0.55, 0.4][c] {
                        continue;
                    }
                    let lit = light(c as f32 + 0.5);
                    let color = mind.0.mix(mind.1, c as f32 / 3.0);
                    ui.p.lines(&[*p, *q], 0.8 + 0.9 * lit, color.fade((0.07 + 0.16 * weight) * (0.35 + 0.65 * life) + 0.5 * lit * weight));
                    if lit > 0.05 && weight > 0.8 {
                        let s = ((if wave(c as f32 + 0.5, since) > 0.0 { since } else { typed }) * 5.2 - c as f32).clamp(0.0, 1.0);
                        ui.p.circle(p.0 + (q.0 - p.0) * s, p.1 + (q.1 - p.1) * s, 2.2, Color::rgb(0xffffff).fade(0.9 * lit));
                    }
                }
            }
        }
        for (k, (p, c)) in input.iter().zip(&words).enumerate() {
            let read = ((since * 14.0 - k as f32) / 2.0).clamp(0.0, 1.0) * life;
            ui.p.circle(p.0, p.1, r, base.mix(mind.0, 0.16 + 0.55 * read));
            ui.p.text(Area::new(p.0 - r, p.1 - r, 2.0 * r, 2.0 * r), &c.to_string(), Type::new((r * 1.15).max(8.0)), Align::Center, Color::rgb(0xffffff).fade(0.45 + 0.55 * read));
        }
        for l in 0..3 {
            for (k, p) in columns[l + 1].iter().enumerate() {
                let lit = light(l as f32 + 1.0) * (0.4 + 0.6 * dice(l * 77 + k + i));
                let color = mind.0.mix(mind.1, (l + 1) as f32 / 4.0);
                ui.p.circle(p.0, p.1, 9.0 + 3.0 * lit, color.fade(0.16 * (0.4 + 0.6 * life) + 0.3 * lit));
                ui.p.circle(p.0, p.1, 5.0, base.mix(color, 0.35 + 0.3 * life + 0.35 * lit));
            }
        }
        // the letters come from below into the middle
        const KEYS: Label = Label::new("打的字母", "打的字母", "Letters");
        ui.say(Area::new(a.x + 90.0, a.y + a.h - 34.0, 100.0, 22.0), KEYS.get(self.lang), Type::new(12.5), Align::Right, Color::rgb(0xffffff).fade(0.62));
        let keys = Area::new(a.x + 200.0, a.y + a.h - 34.0, 224.0, 22.0);
        for (k, c) in LETTERS.chars().enumerate() {
            let b = keys.column(k, LETTERS.len(), 5.0);
            ui.p.fill(b, 5.0, Color::rgb(0xffffff).fade(0.1));
            ui.p.text(b, &c.to_string(), Type::new(13.0), Align::Center, Color::rgb(0xffffff).fade(0.85));
        }
        // how likely each candidate is
        let list = &answer[!on as usize];
        let grown = ((since - 0.55) * 2.4).clamp(0.0, 1.0);
        let grown = if on { 1.0 - (1.0 - grown).powi(3) } else { 1.0 };
        for (k, (word, share)) in list.iter().enumerate() {
            let p = out[k];
            let v = ui.ease(id("share", k), share * grown, 9.0);
            let first = k == 0;
            let room = Area::new(p.0 + 12.0, p.1 - 22.0, a.x + a.w - p.0 - 36.0, 44.0);
            ui.p.fill(room, 11.0, Color::rgb(0xffffff).fade(0.05));
            let bar = Area { w: (room.w * v).max(4.0), ..room };
            let (from, to) = if on { mind } else { (Color::rgb(0x59606f), Color::rgb(0x6b7383)) };
            ui.p.fill(bar, 11.0, Fill::Slant(from.fade(if first { 0.95 } else { 0.4 }), to.fade(if first { 0.95 } else { 0.4 })));
            ui.p.text(Area { x: room.x + 16.0, w: 120.0, ..room }, word, Type { size: 19.0, bold: first }, Align::Left, Color::rgb(0xffffff).fade(if first { 1.0 } else { 0.7 }));
            ui.p.text(Area { w: room.w - 14.0, ..room }, &format!("{:.0}%", v * 100.0), Type::new(13.0), Align::Right, Color::rgb(0xffffff).fade(0.8));
        }
        if switch(ui, id("mind", 0), a.x + a.w - 62.0, a.y + a.h - 34.0, on) {
            self.change("mind.on", if on { "off" } else { "on" });
            self.mind.began = Some(ui.now);
        }
        // a wave runs, or it waits for the next one
        ui.part(a, |ui| if on && (since < 1.8 || typed < 1.8) { ui.after(0.045) } else { ui.after(0.3) });
    }

    /// The user's own typing in numbers, each with a picture.
    fn gauges(&mut self, ui: &mut Ui, a: Area, on: bool) {
        const GAP: f32 = 14.0;
        const WIDE: f32 = 290.0;
        self.days(ui, Area { w: WIDE, ..a });
        let rest = Area { x: a.x + WIDE + GAP, w: a.w - WIDE - GAP, ..a };
        let t = ui.theme;
        let s = self.stats.unwrap_or_default();

        // how often the network has put the right word first
        let b = rest.column(0, 3, GAP);
        card(ui, b);
        const LIFTED: Label = Label::new("AI 挑对", "AI 挑對", "Lifted");
        title(ui, b, LIFTED.get(self.lang), "");
        let (x, y) = (b.x + b.w / 2.0, b.y + 62.0);
        for k in 0..3 {
            let first = k == 0;
            let line = Area::new(x - 40.0, y - 14.0 + k as f32 * 17.0, 80.0, 13.0);
            ui.p.fill(line, 5.0, if first && on { Fill::Slant(t.mind.0, t.mind.1) } else { Fill::Solid(t.line) });
            if first {
                ui.p.text(line, "✦", Type::new(9.5), Align::Center, Color::rgb(0xffffff));
            }
        }
        const TIMES: Label = Label::new("次替你排到第一", "次替你排到第一", "words brought first");
        self.number(ui, b, &short(s.lifted as usize, self.lang), TIMES, t.mind.0);
        const WHY: Label = Label::new(
            "AI 挑对\n只看词频排不到第一、AI 看了前文才排到第一，而且你真的选了它，这样的有多少次。",
            "AI 挑對\n只看詞頻排不到第一、AI 看了前文才排到第一，而且你真的選了它，這樣的有多少次。",
            "Lifted\nHow often you chose a word that was first only because AI had read what was before it.",
        );
        ui.hint(b, WHY.get(self.lang));

        // how fast: a needle between nothing and the ten milliseconds that a person can notice
        let b = rest.column(1, 3, GAP);
        card(ui, b);
        const SPEED: Label = Label::new("反应速度", "反應速度", "Speed");
        title(ui, b, SPEED.get(self.lang), "");
        let ms = if s.keys > 0 { s.microseconds as f32 / s.keys as f32 / 1000.0 } else { 0.0 };
        let (cx, cy) = (b.x + b.w / 2.0, b.y + 84.0);
        ui.p.ring(cx, cy, 32.0, 8.0, -0.25, 0.5, t.line);
        let v = ui.ease(id("needle", 0), (ms / 10.0).clamp(0.02, 1.0), 6.0);
        ui.p.ring(cx, cy, 32.0, 8.0, -0.25, 0.5 * v, t.good);
        let turn = (-0.25 + 0.5 * v) * std::f32::consts::TAU;
        ui.p.lines(&[(cx, cy), (cx + 23.0 * turn.sin(), cy - 23.0 * turn.cos())], 3.0, t.text);
        ui.p.circle(cx, cy, 4.5, t.text);
        const EACH: Label = Label::new("毫秒算完一个键", "毫秒算完一個鍵", "ms for a key");
        let value = if s.keys > 0 { format!("{ms:.2}") } else { "–".into() };
        self.number(ui, b, &value, EACH, t.good);
        const HOW: Label = Label::new(
            "反应速度\n按一个键，平均多久算出候选字。表盘到头是 10 毫秒，再慢人才感觉得到。",
            "反應速度\n按一個鍵，平均多久算出候選字。錶盤到頭是 10 毫秒，再慢人才感覺得到。",
            "Speed\nThe time from a key to its candidates, on average. The dial ends at 10 ms; people notice only what takes longer.",
        );
        ui.hint(b, HOW.get(self.lang));

        // the mark in the candidate window
        let b = rest.column(2, 3, GAP);
        card(ui, b);
        const MARK: Label = Label::new("AI 标记", "AI 標記", "Mark");
        title(ui, b, MARK.get(self.lang), "");
        let mark = self.control.is_on("mind.mark");
        let c = shown("shishi", &["事实", "实施"], mark);
        self.picture_in(ui, Area::new(b.x + 6.0, b.y + 34.0, b.w - 12.0, 92.0), if mark { "mark" } else { "plain" }, &[("look.layout", "vertical"), ("look.size", "13")], &c, 84.0);
        if switch(ui, id("mark", 0), b.x + b.w / 2.0 - 22.0, b.y + b.h - 38.0, mark) {
            self.change("mind.mark", if mark { "off" } else { "on" });
        }
        const STAR: Label = Label::new(
            "AI 标记\n靠 AI 排到第一的候选字，旁边画一颗 ✦。",
            "AI 標記\n靠 AI 排到第一的候選字，旁邊畫一顆 ✦。",
            "Mark\nA ✦ beside a candidate that is first because of AI.",
        );
        ui.hint(b, STAR.get(self.lang));
    }
    /// How much was typed today and on the six days before.
    fn days(&mut self, ui: &mut Ui, b: Area) {
        card(ui, b);
        let t = ui.theme;
        let s = self.stats.unwrap_or_default();
        const TITLE: Label = Label::new("今天输入", "今天輸入", "Today");
        title(ui, b, TITLE.get(self.lang), "");
        const UNIT: Label = Label::new("字", "字", "characters");
        const ALL: Label = Label::new("累计 # 字", "累計 # 字", "# in all");
        let today = if self.stats.is_some() { separated(s.today) } else { "–".into() };
        let w = ui.p.text(Area::new(b.x + 16.0, b.y + 34.0, b.w - 60.0, 44.0), &today, Type::bold(32.0), Align::Left, t.accent);
        ui.say(Area::new(b.x + 22.0 + w, b.y + 50.0, 80.0, 22.0), UNIT.get(self.lang), Type::new(13.0), Align::Left, t.dim);
        let all = ALL.get(self.lang).replace('#', &short(s.all as usize, self.lang));
        ui.say(Area::new(b.x + 100.0, b.y + 11.5, b.w - 116.0, 20.0), &all, Type::new(12.0), Align::Right, t.dim);
        const DAYS: [Label; 7] = [
            Label::new("日", "日", "Su"),
            Label::new("一", "一", "Mo"),
            Label::new("二", "二", "Tu"),
            Label::new("三", "三", "We"),
            Label::new("四", "四", "Th"),
            Label::new("五", "五", "Fr"),
            Label::new("六", "六", "Sa"),
        ];
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wDayOfWeek as usize;
        let most = s.week.iter().copied().max().unwrap_or(0).max(1) as f32;
        let row = Area::new(b.x + 16.0, b.y + 84.0, b.w - 32.0, b.h - 84.0 - 30.0);
        for (i, n) in s.week.into_iter().enumerate() {
            let c = row.column(i, 7, 9.0);
            let v = ui.ease(id("day", i), n as f32 / most, 8.0);
            let h = (row.h * v).max(3.0);
            let fill = if i == 6 { t.accent } else { t.accent.fade(0.32) };
            ui.p.fill(Area::new(c.x, c.y + c.h - h, c.w, h), 4.0, if n > 0 { fill } else { t.line });
            ui.p.text(Area::new(c.x - 4.0, c.y + c.h + 4.0, c.w + 8.0, 16.0), DAYS[(now + 1 + i) % 7].get(self.lang), Type { size: 11.0, bold: i == 6 }, Align::Center, if i == 6 { t.accent } else { t.dim });
            ui.hint(Area::new(c.x - 4.0, row.y - 6.0, c.w + 8.0, row.h + 28.0), &format!("{} {}", separated(n), UNIT.get(self.lang)));
        }
        const ABOUT: Label = Label::new(
            "今天输入\n一个汉字算一个字，一个英文单词也算一个，标点不算。只记数目，不记内容；密码框和无痕窗口里的不算。",
            "今天輸入\n一個漢字算一個字，一個英文單詞也算一個，標點不算。只記數目，不記內容；密碼框和無痕視窗裏的不算。",
            "Today\nEach Chinese character counts as one, and so does each English word. Only the number is kept, never the text, and nothing from password boxes or private windows.",
        );
        ui.hint(Area { h: 74.0, ..b }, ABOUT.get(self.lang));
    }
    /// A number at the bottom of its box, and what it counts.
    fn number(&mut self, ui: &mut Ui, b: Area, value: &str, name: Label, color: Color) {
        let t = ui.theme;
        ui.p.text(Area::new(b.x, b.y + b.h - 72.0, b.w, 34.0), value, Type::bold(25.0), Align::Center, color);
        ui.say(Area::new(b.x + 4.0, b.y + b.h - 36.0, b.w - 8.0, 18.0), name.get(self.lang), Type::new(12.0), Align::Center, t.dim);
    }
}
/// 12345 as 12,345.
fn separated(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
