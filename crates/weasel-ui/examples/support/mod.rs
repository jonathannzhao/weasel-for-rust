// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Shared by the examples and tests: a reader for the few parts of weasel.yaml they need
//! (the real one is the job of `weasel-style`), sample content and a PNG writer.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use weasel_ipc::types::*;

/// The programs are built on one machine and may run on another, so the project is looked for
/// from where they are started, and from where they are.
pub fn project_file(relative: &str) -> PathBuf {
    let here = std::env::current_dir().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_default();
    let built = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = [here.as_path(), exe.as_path(), built]
        .into_iter()
        .flat_map(Path::ancestors)
        .find(|dir| dir.join("testdata/shared19/weasel.yaml").exists());
    root.unwrap_or(built).join(relative)
}

/// Keeps the list of system fonts alive from now on. Windows does not need this, but Wine 11
/// counts the users of that list wrongly when one thread asks for it while another one is the
/// first or the last to use it (`factory_get_system_collection` in its dwrite/main.c), and then
/// the test crashes or hangs somewhere in dwrite.dll.
pub fn warm_up() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let s = UIStyle { font_face: w("Arial"), font_point: 9, ..UIStyle::default() };
        let view = weasel_ui::offscreen::View::default();
        let mut off = weasel_ui::offscreen::Offscreen::new();
        off.numbers(&s, &page(&PLAIN, 0), &composing(), &view);
        std::mem::forget(off);
    });
}

/// Where pictures and reports go.
pub fn out_dir() -> PathBuf {
    let out = project_file("crates/weasel-ui/out");
    std::fs::create_dir_all(&out).expect("out directory");
    out
}

/// Scalars of a YAML file by path, e.g. `style/layout/margin_x`.
pub struct Yaml(pub BTreeMap<String, String>);

impl Yaml {
    pub fn load(path: &Path) -> Yaml {
        let text = std::fs::read_to_string(path).expect("weasel.yaml");
        let mut out = BTreeMap::new();
        let mut stack: Vec<(usize, String)> = Vec::new();
        for line in text.lines() {
            let line = strip_comment(line);
            let indent = line.len() - line.trim_start().len();
            let Some((key, value)) = line.trim().split_once(':') else { continue };
            while stack.last().is_some_and(|(i, _)| *i >= indent) {
                stack.pop();
            }
            let mut path = String::new();
            for (_, part) in &stack {
                path += part;
                path += "/";
            }
            path += key.trim();
            let value = value.trim().trim_matches('"').to_owned();
            if value.is_empty() {
                stack.push((indent, key.trim().to_owned()));
            }
            out.insert(path, value);
        }
        Yaml(out)
    }
    pub fn get(&self, path: &str) -> Option<&str> {
        self.0.get(path).map(String::as_str)
    }
    fn int(&self, path: &str) -> Option<i32> {
        self.get(path)?.parse().ok()
    }
    pub fn schemes(&self) -> Vec<String> {
        let prefix = "preset_color_schemes/";
        let mut names: Vec<String> = self
            .0
            .keys()
            .filter_map(|k| k.strip_prefix(prefix)?.strip_suffix("/name").map(str::to_owned))
            .collect();
        names.sort();
        names
    }
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted && (i == 0 || line[..i].ends_with([' ', '\t'])) => return &line[..i],
            _ => {}
        }
    }
    line
}

fn color(value: &str, format: &str) -> Option<i32> {
    let digits = value.trim_start_matches("0x").trim_start_matches("0X").trim_start_matches('#');
    let v = u32::from_str_radix(digits, 16).ok()?;
    let swap = |v: u32| v & 0xff00_ff00 | (v & 0xff) << 16 | v >> 16 & 0xff;
    let abgr = match (digits.len(), format) {
        (6, "argb" | "rgba") => 0xff00_0000 | swap(v),
        (6, _) => 0xff00_0000 | v,
        (8, "argb") => swap(v),
        (8, "rgba") => v.swap_bytes(),
        (8, _) => v,
        _ => return None,
    };
    Some(abgr as i32)
}

fn blend(f: i32, b: i32) -> i32 {
    let (f, b) = (f as u32, b as u32);
    let ch = |c: u32, s: u32| (c >> s & 0xff) as f32;
    let (fa, ba) = (ch(f, 24) / 255.0, ch(b, 24) / 255.0);
    let a = fa + (1.0 - fa) * ba;
    if a <= 1e-6 {
        return b as i32;
    }
    let mix = |s: u32| ((ch(f, s) * fa + ch(b, s) * ba * (1.0 - fa)) / a) as u32;
    (((a * 255.0) as u32) << 24 | mix(16) << 16 | mix(8) << 8 | mix(0)) as i32
}

/// The style section and one colour scheme, by the rules of RimeWithWeasel.cpp.
pub fn style(yaml: &Yaml, scheme: &str) -> UIStyle {
    let mut s = UIStyle::default();
    let text = |p: &str| w(yaml.get(p).unwrap_or(""));
    s.font_face = text("style/font_face");
    s.label_font_face = text("style/label_font_face");
    s.comment_font_face = text("style/comment_font_face");
    s.font_point = yaml.int("style/font_point").unwrap_or(14);
    s.label_font_point = yaml.int("style/label_font_point").unwrap_or(s.font_point);
    s.comment_font_point = yaml.int("style/comment_font_point").unwrap_or(s.font_point);
    s.label_text_format = text("style/label_format");
    s.mark_text = text("style/mark_text");
    s.align_type = LayoutAlignType::Center;
    s.client_caps = INLINE_PREEDIT_CAPABLE;
    let len = |k: &str| yaml.int(&format!("style/layout/{k}")).unwrap_or(0);
    s.min_width = len("min_width");
    s.max_width = len("max_width");
    s.min_height = len("min_height");
    s.max_height = len("max_height");
    s.border = len("border_width");
    s.margin_x = len("margin_x");
    s.margin_y = len("margin_y");
    s.spacing = len("spacing");
    s.candidate_spacing = len("candidate_spacing");
    s.hilite_spacing = len("hilite_spacing");
    s.hilite_padding_x = len("hilite_padding");
    s.hilite_padding_y = len("hilite_padding");
    s.round_corner = len("round_corner");
    s.round_corner_ex = len("corner_radius");
    s.shadow_radius = len("shadow_radius");
    s.shadow_offset_x = len("shadow_offset_x");
    s.shadow_offset_y = len("shadow_offset_y");
    s.linespacing = len("linespacing");
    s.baseline = len("baseline");
    colors(yaml, scheme, &mut s);
    s
}

pub fn colors(yaml: &Yaml, scheme: &str, s: &mut UIStyle) {
    let prefix = format!("preset_color_schemes/{scheme}");
    let format = yaml.get(&format!("{prefix}/color_format")).unwrap_or("abgr").to_owned();
    let get = |key: &str, fallback: i32| {
        yaml.get(&format!("{prefix}/{key}")).and_then(|v| color(v, &format)).unwrap_or(fallback)
    };
    const BLACK: i32 = 0xff00_0000u32 as i32;
    s.back_color = get("back_color", -1);
    s.shadow_color = get("shadow_color", 0);
    s.prevpage_color = get("prevpage_color", 0);
    s.nextpage_color = get("nextpage_color", 0);
    s.text_color = get("text_color", BLACK);
    s.candidate_text_color = get("candidate_text_color", s.text_color);
    s.candidate_back_color = get("candidate_back_color", 0);
    s.border_color = get("border_color", s.text_color);
    s.hilited_text_color = get("hilited_text_color", s.text_color);
    s.hilited_back_color = get("hilited_back_color", s.back_color);
    s.hilited_candidate_text_color = get("hilited_candidate_text_color", s.hilited_text_color);
    s.hilited_candidate_back_color = get("hilited_candidate_back_color", s.hilited_back_color);
    s.hilited_candidate_shadow_color = get("hilited_candidate_shadow_color", 0);
    s.hilited_shadow_color = get("hilited_shadow_color", 0);
    s.candidate_shadow_color = get("candidate_shadow_color", 0);
    s.candidate_border_color = get("candidate_border_color", 0);
    s.hilited_candidate_border_color = get("hilited_candidate_border_color", 0);
    s.label_text_color =
        get("label_color", blend(s.candidate_text_color, s.candidate_back_color));
    s.hilited_label_text_color = get(
        "hilited_label_color",
        blend(s.hilited_candidate_text_color, s.hilited_candidate_back_color),
    );
    s.comment_text_color = get("comment_text_color", s.label_text_color);
    s.hilited_comment_text_color = get("hilited_comment_text_color", s.hilited_label_text_color);
    s.hilited_mark_color = get("hilited_mark_color", 0);
}

/// The corrections the loader makes after a layout type has been chosen.
pub fn with_layout(mut s: UIStyle, layout: LayoutType) -> UIStyle {
    s.layout_type = layout;
    if layout != LayoutType::VerticalText {
        s.spacing = s.spacing.max(s.hilite_padding_y * 2);
        let pad = if matches!(layout, LayoutType::Vertical | LayoutType::VerticalFullscreen) {
            s.hilite_padding_y
        } else {
            s.hilite_padding_x
        };
        s.candidate_spacing = s.candidate_spacing.max(pad * 2);
        if !s.inline_preedit {
            s.hilite_spacing = s.hilite_spacing.max(s.hilite_padding_x);
        }
    } else {
        s.spacing = s.spacing.max(s.hilite_padding_x * 2);
        s.candidate_spacing = s.candidate_spacing.max(s.hilite_padding_x * 2);
        if s.vertical_text_with_wrap {
            s.candidate_spacing = s.candidate_spacing.max(s.hilite_padding_y * 2);
        }
        if !s.inline_preedit {
            s.hilite_spacing = s.hilite_spacing.max(s.hilite_padding_y);
        }
    }
    s
}

pub fn hilited(text: &str, start: usize, end: usize) -> Text {
    let mut t = Text::new(w(text));
    t.attributes.push(TextAttribute {
        range: TextRange { start: start as i32, end: end as i32, cursor: end as i32 },
        ty: TextAttributeType::Highlighted,
    });
    t
}

/// An ordinary page: preedit with a converted head, the rest highlighted, and the caret.
pub fn page(words: &[(&str, &str)], highlighted: usize) -> Context {
    let mut c = Context { preedit: hilited("小狼毫pei se\u{2038}", 3, 9), ..Default::default() };
    for (i, (word, comment)) in words.iter().enumerate() {
        c.cinfo.candies.push(Text::new(w(word)));
        c.cinfo.comments.push(Text::new(w(comment)));
        c.cinfo.labels.push(Text::new(w(&((i + 1) % 10).to_string())));
    }
    c.cinfo.highlighted = highlighted as i32;
    c.cinfo.total_pages = 3;
    c
}

pub const PLAIN: [(&str, &str); 5] =
    [("配色", "pei se"), ("陪", "pei"), ("配", "pei"), ("賠", "pei"), ("培", "pei")];
pub const MIXED: [(&str, &str); 5] = [
    ("😀👨‍👩‍👧🇨🇳", "表情"),
    ("ăgÿ Latin fi", "abc"),
    ("这是一个相当长的候选词，用来看窗口怎样变宽", ""),
    ("𠮷野家", "擴展區"),
    ("한국어かな", "~"),
];

pub fn composing() -> Status {
    Status { composing: true, schema_id: w("luna_pinyin"), ..Default::default() }
}

/// An opaque RGB canvas, for showing translucent windows on a pattern.
pub struct Sheet {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

impl Sheet {
    pub fn new(width: usize, height: usize) -> Sheet {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let v = if (x / 8 + y / 8) % 2 == 0 { 0xf4 } else { 0xe4 };
                rgb.extend([v, v, v]);
            }
        }
        Sheet { width, height, rgb }
    }
    /// Blends a premultiplied picture in at a position.
    pub fn put(&mut self, x0: usize, y0: usize, w: usize, pixels: &[u32]) {
        for (i, p) in pixels.iter().enumerate() {
            let (x, y) = (x0 + i % w, y0 + i / w);
            if x >= self.width || y >= self.height {
                continue;
            }
            let at = (y * self.width + x) * 3;
            let a = p >> 24;
            for (k, shift) in [16, 8, 0].into_iter().enumerate() {
                let under = u32::from(self.rgb[at + k]);
                self.rgb[at + k] = ((p >> shift & 0xff) + under * (255 - a) / 255).min(255) as u8;
            }
        }
    }
    pub fn save(&self, path: &Path) {
        std::fs::write(path, png(self.width, self.height, &self.rgb)).expect("write png");
    }
}

/// Places pictures row by row on one sheet.
pub fn arrange(pictures: &[(usize, usize, Vec<u32>)], max_width: usize) -> Sheet {
    const GAP: usize = 16;
    let mut places = Vec::new();
    let (mut x, mut y, mut row, mut width) = (GAP, GAP, 0, 0);
    for (w, h, _) in pictures {
        if x > GAP && x + w + GAP > max_width {
            x = GAP;
            y += row + GAP;
            row = 0;
        }
        places.push((x, y));
        x += w + GAP;
        row = row.max(*h);
        width = width.max(x);
    }
    let mut sheet = Sheet::new(width, y + row + GAP);
    for ((w, _, pixels), (x, y)) in pictures.iter().zip(places) {
        sheet.put(x, y, *w, pixels);
    }
    sheet
}

// ---- PNG ----------------------------------------------------------------------------

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}
impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        self.acc |= u64::from(v) << self.n;
        self.n += n;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    fn code(&mut self, v: u32, n: u32) {
        self.put(v.reverse_bits() >> (32 - n), n);
    }
    fn literal(&mut self, v: u32) {
        match v {
            0..=143 => self.code(0x30 + v, 8),
            144..=255 => self.code(0x190 + v - 144, 9),
            256..=279 => self.code(v - 256, 7),
            _ => self.code(0xc0 + v - 280, 8),
        }
    }
}

/// Fixed-Huffman deflate with a one-entry hash table: enough for flat pictures.
fn deflate(data: &[u8]) -> Vec<u8> {
    let mut b = Bits { out: vec![0x78, 1], acc: 0, n: 0 };
    b.put(1, 1);
    b.put(1, 2);
    let mut table = vec![usize::MAX; 1 << 15];
    let mut i = 0;
    while i < data.len() {
        let mut len = 0;
        let mut dist = 0;
        if i + 4 <= data.len() {
            let key = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
            let slot = (key.wrapping_mul(0x9e37_79b1) >> 17) as usize;
            let from = std::mem::replace(&mut table[slot], i);
            if from != usize::MAX && i - from <= 32768 {
                len = (0..258.min(data.len() - i))
                    .take_while(|&k| data[from + k] == data[i + k])
                    .count();
                dist = i - from;
            }
        }
        if len < 4 {
            b.literal(u32::from(data[i]));
            i += 1;
            continue;
        }
        // Length and distance codes of RFC 1951, computed instead of tabulated.
        if len == 258 {
            b.literal(285);
        } else {
            let l = (len - 3) as u32;
            let extra = if l < 8 { 0 } else { 29 - l.leading_zeros() };
            b.literal(257 + extra * 4 + (l >> extra));
            b.put(l & ((1 << extra) - 1), extra);
        }
        let d = (dist - 1) as u32;
        let extra = if d < 4 { 0 } else { 30 - d.leading_zeros() };
        b.code(extra * 2 + (d >> extra), 5);
        b.put(d & ((1 << extra) - 1), extra);
        i += len;
    }
    b.literal(256);
    b.put(0, 7);
    let (mut s1, mut s2) = (1u32, 0u32);
    for &v in data {
        s1 = (s1 + u32::from(v)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    b.out.extend((s2 << 16 | s1).to_be_bytes());
    b.out
}

/// Three bytes for each pixel, or four with how opaque it is.
pub fn png(width: usize, height: usize, bytes: &[u8]) -> Vec<u8> {
    let n = bytes.len() / (width * height);
    let mut raw = Vec::with_capacity((width * n + 1) * height);
    for row in bytes.chunks(width * n) {
        raw.push(1); // each byte minus the one a pixel to the left
        raw.extend((0..row.len()).map(|i| row[i].wrapping_sub(if i < n { 0 } else { row[i - n] })));
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |name: &[u8; 4], body: &[u8]| {
        out.extend((body.len() as u32).to_be_bytes());
        let mut crc = !0u32;
        for &b in name.iter().chain(body) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = crc >> 1 ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
            }
        }
        out.extend(name);
        out.extend(body);
        out.extend((!crc).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend((width as u32).to_be_bytes());
    head.extend((height as u32).to_be_bytes());
    head.extend([8, if n == 4 { 6 } else { 2 }, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &deflate(&raw));
    chunk(b"IEND", &[]);
    out
}
