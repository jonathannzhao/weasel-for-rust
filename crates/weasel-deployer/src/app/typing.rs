// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How to type: which way of writing characters with letters, simplified or traditional, sounds that are mixed up, keys.
use super::parts::*;
use super::*;
use crate::control::FUZZY;

/// The schemas that come with the program, one for each way to type.
const WAYS: [(&str, &str, Label); 6] = [
    ("smart_pinyin", "AI", Label::new("AI 拼音", "AI 拼音", "AI Pinyin")),
    ("luna_pinyin_simp", "拼", Label::new("拼音", "拼音", "Pinyin")),
    ("terra_pinyin", "調", Label::new("带调拼音", "帶調拼音", "With tones")),
    ("bopomofo_tw", "ㄅ", Label::new("注音", "注音", "Bopomofo")),
    ("cangjie5", "倉", Label::new("仓颉", "倉頡", "Cangjie")),
    ("stroke", "一", Label::new("笔画", "筆畫", "Strokes")),
];

/// Below each, and when the mouse rests on it.
const SHORT: [Label; 6] = [
    Label::new("看上下文选词", "看上下文選詞", "Reads the context"),
    Label::new("朙月拼音", "朙月拼音", "Luna Pinyin"),
    Label::new("拼音后面打声调", "拼音後面打聲調", "Terra Pinyin"),
    Label::new("台湾常用", "臺灣常用", "Used in Taiwan"),
    Label::new("按字形拆字", "按字形拆字", "By shape"),
    Label::new("横竖撇点折", "橫豎撇點折", "By strokes"),
];
const LONG: [Label; 6] = [
    Label::new("AI 拼音\n先看光标前面的字，再决定哪个词排第一。会猜打错的字母，能中英混输，还会记住你的选择。", "AI 拼音\n先看游標前面的字，再決定哪個詞排第一。會猜打錯的字母，能中英混輸，還會記住你的選擇。", "AI Pinyin\nReads what is before the caret, guesses slips, takes English words, and remembers what you choose."),
    Label::new("拼音\n官方小狼毫的“朙月拼音·简化字”，不用 AI。", "拼音\n官方小狼毫的“朙月拼音·簡化字”，不用 AI。", "Pinyin\nThe one of the official Weasel, without AI."),
    Label::new("带调拼音\n官方的“地球拼音”。拼音后面加声调，重音字少很多。", "帶調拼音\n官方的“地球拼音”。拼音後面加聲調，重音字少很多。", "With tones\nA tone after each syllable leaves fewer characters to choose from."),
    Label::new("注音\n用注音符号打字，键盘排法和台湾的一样。", "注音\n用注音符號打字，鍵盤排法和臺灣的一樣。", "Bopomofo\nPhonetic symbols on the keyboard of Taiwan."),
    Label::new("仓颉\n把字拆成字根来打，不用知道读音。", "倉頡\n把字拆成字根來打，不用知道讀音。", "Cangjie\nBy the parts of a character."),
    Label::new("笔画\nh 横，s 竖，p 撇，n 点，z 折，照笔顺打。", "筆畫\nh 橫，s 豎，p 撇，n 點，z 折，照筆順打。", "Strokes\nh, s, p, n and z in the order of writing."),
];

impl App {
    pub(super) fn type_page(&mut self, ui: &mut Ui) {
        let row = Area::new(PAGE.x, PAGE.y, PAGE.w, 156.0);
        self.ways(ui, row);
        let smart = self.control.list("type.schemas").first().is_some_and(|s| s == "smart_pinyin");
        let row = Area::new(PAGE.x, row.y + row.h + 14.0, PAGE.w, 192.0);
        self.keyboard(ui, Area::new(row.x, row.y, 470.0, row.h));
        let right = Area::new(row.x + 486.0, row.y, row.w - 486.0, row.h);
        self.scripts(ui, right);
        let row = Area::new(PAGE.x, row.y + row.h + 14.0, PAGE.w, PAGE.y + PAGE.h - row.y - row.h - 14.0);
        // the rest is about AI 拼音
        ui.p.opacity *= if smart { 1.0 } else { 0.35 };
        if !smart {
            const ONLY: Label = Label::new("只有 AI 拼音有这几样\n先在最上面选“AI 拼音”，这里就能点了。", "只有 AI 拼音有這幾樣\n先在最上面選“AI 拼音”，這裏就能點了。", "Only for AI Pinyin\nChoose it at the top first.");
            ui.hint(row, ONLY.get(self.lang));
        }
        ui.deaf |= !smart;
        self.fuzzy(ui, Area::new(row.x, row.y, 470.0, row.h));
        self.slips(ui, Area::new(row.x + 486.0, row.y, right.w / 2.0 - 8.0, row.h));
        self.english(ui, Area::new(row.x + 494.0 + right.w / 2.0, row.y, right.w / 2.0 - 8.0, row.h));
        ui.deaf = self.above.is_some();
    }

    fn ways(&mut self, ui: &mut Ui, a: Area) {
        let now = self.control.list("type.schemas");
        for (i, (schema, sign, name)) in WAYS.into_iter().enumerate() {
            let b = a.column(i, WAYS.len(), 12.0);
            let on = now.first().is_some_and(|n| n == schema);
            if choice(ui, id("way", i), b, on) && !on {
                // the others stay in the list that F4 shows
                let mut all = vec![schema.to_string()];
                all.extend(now.iter().filter(|n| *n != schema).cloned());
                self.change("type.schemas", &all.join(","));
            }
            let t = ui.theme;
            let tile = Area::new(b.x + b.w / 2.0 - 31.0, b.y + 20.0, 62.0, 62.0);
            let fill = if schema == "smart_pinyin" { Fill::Slant(t.mind.0, t.mind.1) } else { Fill::Solid(t.back.mix(t.accent, if on { 0.18 } else { 0.06 })) };
            ui.p.fill(tile, 16.0, fill);
            let color = if schema == "smart_pinyin" { Color::rgb(0xffffff) } else if on { t.accent } else { t.text };
            ui.p.text(tile, sign, Type::bold(30.0), Align::Center, color);
            caption(ui, Area { h: b.h - 32.0, ..b }, name.get(self.lang), on);
            ui.say(Area::new(b.x + 4.0, b.y + b.h - 36.0, b.w - 8.0, 18.0), SHORT[i].get(self.lang), Type::new(11.5), Align::Center, t.dim);
            ui.hint(b, LONG[i].get(self.lang));
        }
    }

    /// A keyboard whose keys can be clicked: those that switch between Chinese and English shine.
    fn keyboard(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        const TITLE: Label = Label::new("中英切换键", "中英切換鍵", "Chinese / English");
        const ABOUT: Label = Label::new("点亮的键，按一下就在中文和英文之间切换", "點亮的鍵，按一下就在中文和英文之間切換", "a tap on a lit key switches");
        title(ui, a, TITLE.get(self.lang), ABOUT.get(self.lang));
        let t = ui.theme;
        let on = self.control.list("type.switch");
        const ROWS: [(&str, f32, &str, &str, f32); 3] = [("caps", 1.75, "asdfghjkl", "", 2.25), ("shift_l", 2.25, "zxcvbnm,.", "shift_r", 1.75 + 1.0), ("ctrl_l", 1.75, "", "ctrl_r", 1.75)];
        let lang = self.lang;
        let unit = (a.w - 36.0) / 14.0;
        let mut y = a.y + 40.0;
        let h = (a.h - 54.0) / 3.0;
        for (row, (left, wide, letters, right, end)) in ROWS.into_iter().enumerate() {
            let mut x = a.x + 18.0;
            let key = |ui: &mut Ui, x: &mut f32, w: f32, name: &str, sign: &str| -> bool {
                let b = Area::new(*x + 2.0, y + 2.0, w * unit - 4.0, h - 5.0);
                *x += w * unit;
                let lit = on.iter().any(|o| o == name);
                let mut clicked = false;
                let mut warm = 0.0;
                if !name.is_empty() {
                    let touch = ui.touch(id(name, 0), b);
                    const KEY: Label = Label::new("点一下，让这个键切换或者不切换中英文", "點一下，讓這個鍵切換或者不切換中英文", "Click to let this key switch, or not");
                    ui.hint(b, KEY.get(lang));
                    (clicked, warm) = (touch.clicked, touch.warm);
                }
                let v = ui.ease(id("key", name.len() * 100 + *x as usize), lit as u8 as f32, 20.0);
                ui.p.fill(b.moved(0.0, 2.0), 6.0, t.line.mix(t.accent, v * 0.6));
                ui.p.fill(b, 6.0, t.back.mix(t.soft, warm).mix(t.accent, v));
                let strong = !name.is_empty();
                ui.p.text(b, sign, Type { size: if strong { 12.5 } else { 11.5 }, bold: lit }, Align::Center, if strong { t.text.mix(t.on_accent, v) } else { t.faint });
                clicked
            };
            let sign = |name: &str| match name {
                "caps" => "Caps",
                "shift_l" | "shift_r" => "⇧ Shift",
                _ => "Ctrl",
            };
            let mut clicked = None;
            if key(ui, &mut x, wide, left, sign(left)) {
                clicked = Some(left);
            }
            if row == 2 {
                key(ui, &mut x, 14.0 - 2.0 * 1.75, "", "");
            }
            for c in letters.chars() {
                key(ui, &mut x, 1.0, "", &c.to_uppercase().to_string());
            }
            if row == 0 {
                key(ui, &mut x, end + 1.0, "", "↵");
            } else if key(ui, &mut x, if row == 1 { 14.0 - 2.25 - 9.0 } else { end }, right, sign(right)) {
                clicked = Some(right);
            }
            if let Some(k) = clicked {
                let mut all = on.clone();
                match all.iter().position(|o| o == k) {
                    Some(i) => _ = all.remove(i),
                    None => all.push(k.to_string()),
                }
                self.change("type.switch", &all.join(","));
            }
            y += h;
        }
    }

    fn scripts(&mut self, ui: &mut Ui, a: Area) {
        const NAMES: [(&str, &str, Label); 4] = [
            ("zh_hans", "汉", Label::new("简体", "簡體", "Simplified")),
            ("zh_hant", "漢", Label::new("繁体", "繁體", "Traditional")),
            ("zh_hant_hk", "港", Label::new("香港", "香港", "Hong Kong")),
            ("zh_hant_tw", "臺", Label::new("台湾", "臺灣", "Taiwan")),
        ];
        let now = self.control.get("type.script").unwrap_or_default();
        let t = ui.theme;
        for (i, (value, sign, name)) in NAMES.into_iter().enumerate() {
            let b = Area { y: a.y + (i / 2) as f32 * (a.h / 2.0 + 6.0), h: a.h / 2.0 - 6.0, ..a }.column(i % 2, 2, 12.0);
            let on = now == value;
            if choice(ui, id("script", i), b, on) {
                self.change("type.script", value);
            }
            const ABOUT: [Label; 4] = [
                Label::new("简体\n大陆用的简化字。", "簡體\n大陸用的簡化字。", "Simplified\nAs in mainland China."),
                Label::new("繁体\n不分地区的传统写法。", "繁體\n不分地區的傳統寫法。", "Traditional\nWithout regional variants."),
                Label::new("香港\n香港的标准写法。", "香港\n香港的標準寫法。", "Hong Kong\nThe standard of Hong Kong."),
                Label::new("台湾\n台湾的标准写法和用词。", "臺灣\n臺灣的標準寫法和用詞。", "Taiwan\nThe standard of Taiwan."),
            ];
            ui.hint(b, ABOUT[i].get(self.lang));
            ui.p.text(Area { w: b.w * 0.52, x: b.x + 6.0, ..b }, sign, Type::new(36.0), Align::Center, if on { t.accent } else { t.text });
            ui.say(Area { x: b.x + b.w * 0.5, w: b.w * 0.46, ..b }, name.get(self.lang), Type::new(12.5), Align::Left, if on { t.accent } else { t.dim });
        }
    }

    /// Pairs of sounds with a bridge between them.
    fn fuzzy(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        const TITLE: Label = Label::new("模糊音", "模糊音", "Mixed-up sounds");
        const ABOUT: Label = Label::new("分不清的两个音，点亮以后打哪个都行", "分不清的兩個音，點亮以後打哪個都行", "either of the two will do when it is lit");
        title(ui, a, TITLE.get(self.lang), ABOUT.get(self.lang));
        let t = ui.theme;
        let on = self.control.list("type.fuzzy");
        let h = (a.h - 50.0) / 3.0;
        for (i, pair) in FUZZY.iter().enumerate() {
            let b = Area::new(a.x + 14.0, a.y + 38.0 + (i / 3) as f32 * h, a.w - 28.0, h - 8.0).column(i % 3, 3, 10.0);
            let lit = on.iter().any(|o| o == pair);
            let touch = ui.touch(id("fuzzy", i), b);
            let v = ui.ease(id("fuzzylit", i), lit as u8 as f32, 18.0);
            ui.p.fill(b, 9.0, t.back.mix(t.soft, v.max(touch.warm * 0.7)));
            let Some((one, other)) = pair.split_once('-') else { continue };
            let (x, y) = b.center();
            let color = t.dim.mix(t.accent, v);
            const PAIR: Label = Label::new("点亮以后，打 A 也能打出 B 的字，反过来也一样", "點亮以後，打 A 也能打出 B 的字，反過來也一樣", "A finds the characters of B, and the other way round");
            ui.hint(b, &PAIR.get(self.lang).replace('A', one).replace('B', other));
            // the two come closer when they count as one
            let far = 30.0 - 6.0 * v;
            ui.p.text(Area::new(x - far - 40.0, b.y, 40.0, b.h), one, Type { size: 15.0, bold: lit }, Align::Right, color);
            ui.p.text(Area::new(x + far, b.y, 40.0, b.h), other, Type { size: 15.0, bold: lit }, Align::Left, color);
            ui.p.icon(Icon::ArrowRightLeft, x, y, 15.0, t.faint.fade(0.6).mix(t.accent, v));
            if touch.clicked {
                let mut all = on.clone();
                match all.iter().position(|o| o == pair) {
                    Some(i) => _ = all.remove(i),
                    None => all.push(pair.to_string()),
                }
                self.change("type.fuzzy", &all.join(","));
            }
        }
    }

    /// Letters that went wrong, and how much of that is put right.
    fn slips(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        const TITLE: Label = Label::new("纠错", "糾錯", "Slips");
        const LEVELS: [Label; 4] = [Label::new("关", "關", "off"), Label::new("弱", "弱", "weak"), Label::new("中", "中", "usual"), Label::new("强", "強", "strong")];
        title(ui, a, TITLE.get(self.lang), LEVELS[self.control.number("type.slips").clamp(0, 3) as usize].get(self.lang));
        const ABOUT: Label = Label::new(
            "纠错\n字母打错了也能猜出你想打的字，比如 haung 出“黄”。下面四格越高，猜得越多；点最矮的一格就关掉。",
            "糾錯\n字母打錯了也能猜出你想打的字，比如 haung 出“黃”。下面四格越高，猜得越多；點最矮的一格就關掉。",
            "Slips\nFinds what you meant when letters went wrong, as in haung for huang. The higher the more; the lowest turns it off.",
        );
        ui.hint(a, ABOUT.get(self.lang));
        let t = ui.theme;
        let now = self.control.number("type.slips");
        let x = a.x + a.w / 2.0;
        // two letters change places, and the right character appears
        let swap = if now > 0 { ((ui.now * 0.7).fract() as f32 * 3.0 - 0.7).clamp(0.0, 1.0) } else { 0.0 };
        if now > 0 {
            // it stands still most of the time
            let phase = (ui.now * 0.7).fract() as f32 * 3.0;
            let next = if phase < 0.7 { (0.7 - phase) / 2.1 } else if phase < 1.7 { 0.03 } else { (3.0 - phase) / 2.1 };
            ui.part(Area::new(a.x + 4.0, a.y + 36.0, a.w - 8.0, 84.0), |ui| ui.after(next));
        }
        let y = a.y + 56.0;
        for (i, (c, to)) in [('h', 0.0), ('a', 1.0), ('u', -1.0), ('n', 0.0), ('g', 0.0)].into_iter().enumerate() {
            let off = to * swap * 13.0;
            let lift = (swap * std::f32::consts::PI).sin() * -7.0 * to;
            let color = if to != 0.0 { t.bad.mix(t.good, swap) } else { t.text };
            ui.p.text(Area::new(x - 32.5 + i as f32 * 13.0 + off, y + lift, 13.0, 22.0), &c.to_string(), Type::new(17.0), Align::Center, color);
        }
        ui.p.text(Area::new(a.x, y + 22.0, a.w, 34.0), "黄", Type::new(24.0), Align::Center, t.text.fade(0.15 + 0.85 * swap));
        // like the strength of a signal
        for i in 0..4 {
            let h = 7.0 + 7.0 * i as f32;
            let b = Area::new(x - 42.0 + 22.0 * i as f32, a.y + a.h - 14.0 - h, 16.0, h);
            let touch = ui.touch(id("slips", i), Area::new(b.x - 3.0, a.y + a.h - 46.0, 22.0, 38.0));
            let on = i as i32 <= now && now > 0;
            ui.p.fill(b, 3.0, if on { t.accent } else { t.faint.fade(0.35 + 0.4 * touch.warm) });
            if touch.clicked {
                self.change("type.slips", &i.to_string());
            }
        }
    }

    fn english(&mut self, ui: &mut Ui, a: Area) {
        card(ui, a);
        const TITLE: Label = Label::new("中英混输", "中英混輸", "Mixed");
        title(ui, a, TITLE.get(self.lang), "");
        const ABOUT: Label = Label::new(
            "中英混输\n打中文的时候直接打英文单词，不用切换。比如连着打 heyibeicoffee，出“喝一杯coffee”。",
            "中英混輸\n打中文的時候直接打英文單詞，不用切換。比如連著打 heyibeicoffee，出“喝一杯coffee”。",
            "Mixed\nEnglish words among Chinese ones, without switching: heyibeicoffee gives 喝一杯coffee.",
        );
        ui.hint(a, ABOUT.get(self.lang));
        let t = ui.theme;
        let on = self.control.is_on("type.english");
        let (x, _) = a.center();
        let v = ui.ease(id("mixed", 0), on as u8 as f32, 14.0);
        ui.p.text(Area::new(a.x, a.y + 58.0, a.w, 26.0), "喝一杯", Type::new(17.0), Align::Center, t.text);
        ui.p.text(Area::new(a.x, a.y + 86.0, a.w, 26.0), "coffee", Type::bold(17.0), Align::Center, t.faint.mix(t.accent, v));
        if switch(ui, id("english", 0), x - 22.0, a.y + a.h - 40.0, on) {
            self.change("type.english", if on { "off" } else { "on" });
        }
    }
}
