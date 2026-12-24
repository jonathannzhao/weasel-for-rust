// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Runs the original C++ code and this crate on the same content and styles and compares
//! every rectangle, and for a part of the cases every pixel.
//!
//! The C++ side is built by tests/cpp/build.cmd from the untouched sources below upstream/.
//! Without a C++ compiler the test says so and passes.

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use support::*;
use weasel_ipc::codec::Writer;
use weasel_ipc::types::*;
use weasel_ui::offscreen::{Offscreen, View};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 20) as usize % n
    }
    fn range(&mut self, from: i32, to: i32) -> i32 {
        from + self.below((to - from + 1) as usize) as i32
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
    }
}

struct Case {
    style: UIStyle,
    ctx: Context,
    status: Status,
    view: View,
    pixels: bool,
}

const FONTS: [&str; 7] = [
    "Microsoft YaHei",
    "Segoe UI Emoji:1f000:1ffff,Microsoft YaHei:bold",
    "SimSun",
    "Arial:30:39,Microsoft YaHei Light:italic",
    "Consolas,Microsoft JhengHei:light",
    "No Such Font",
    "Segoe UI Variable Text:semi_bold:41:7a,DengXian",
];
const WORDS: [&str; 14] = [
    "配色", "陪", "a", "fjord", "这是一个相当长的候选词，用来看窗口怎样变宽", "😀👨‍👩‍👧", "𠮷野家",
    "한국어", "ÿģÅ", "……", "二 三", "W", "ffi", "鬱",
];
const NOTES: [&str; 6] = ["", "", "pei se", "~", "擴展區", "jgy"];

fn random_case(r: &mut Rng, pixels: bool) -> Case {
    let layout = if r.chance(60) { r.range(0, 1) } else { r.range(0, 5) };
    let mut s = UIStyle { layout_type: LayoutType::from(layout), ..UIStyle::default() };
    if pixels {
        s.antialias_mode = r.pick(&[
            AntiAliasMode::Default,
            AntiAliasMode::Default,
            AntiAliasMode::Grayscale,
            AntiAliasMode::ClearType,
            AntiAliasMode::Aliased,
        ]);
    }
    s.align_type = LayoutAlignType::from(r.range(0, 2));
    s.font_face = w(r.pick(&FONTS));
    s.label_font_face = w(r.pick(&FONTS));
    s.comment_font_face = w(r.pick(&FONTS));
    s.font_point = r.range(8, 28);
    s.label_font_point = if r.chance(15) { 0 } else { r.range(7, 24) };
    s.comment_font_point = if r.chance(15) { 0 } else { r.range(7, 24) };
    s.label_text_format = w(r.pick(&["%s.", "%s", "%s ", "[%s]", "%3s", "%%%s"]));
    s.mark_text = w(r.pick(&["", "", "→", "*"]));
    s.inline_preedit = r.chance(35);
    s.client_caps = i32::from(r.chance(70));
    s.vertical_text_left_to_right = r.chance(50);
    s.vertical_text_with_wrap = r.chance(50);
    s.vertical_right_to_left = r.chance(20);
    s.vertical_auto_reverse = r.chance(40);
    if r.chance(40) {
        s.min_width = r.range(0, 500);
        s.min_height = r.range(0, 300);
    }
    if r.chance(40) {
        s.max_width = r.range(120, 700);
        s.max_height = r.range(120, 500);
    }
    s.border = r.range(0, 4);
    s.margin_x = r.range(0, 20);
    s.margin_y = r.range(0, 20);
    s.spacing = r.range(0, 16);
    s.candidate_spacing = r.range(0, 24);
    s.hilite_spacing = r.range(0, 10);
    s.hilite_padding_x = r.range(0, 12);
    s.hilite_padding_y = r.range(0, 10);
    s.round_corner = r.range(0, 14);
    s.round_corner_ex = r.range(0, 16);
    if r.chance(60) {
        s.shadow_radius = r.range(1, 12);
        s.shadow_offset_x = r.range(-8, 8);
        s.shadow_offset_y = r.range(-8, 8);
    }
    if r.chance(15) {
        s.linespacing = r.range(90, 180);
        s.baseline = r.range(60, 130);
    }
    let mut color = |opaque: usize| {
        let c = r.next() as u32 & 0xff_ffff;
        let a = if r.chance(opaque) { 0xff } else { r.pick(&[0, 0, 0x40, 0x80, 0xc0]) };
        (a << 24 | c) as i32
    };
    for (c, opaque) in [
        (&mut s.text_color, 95),
        (&mut s.candidate_text_color, 95),
        (&mut s.candidate_back_color, 30),
        (&mut s.candidate_shadow_color, 10),
        (&mut s.candidate_border_color, 20),
        (&mut s.label_text_color, 90),
        (&mut s.comment_text_color, 85),
        (&mut s.back_color, 85),
        (&mut s.shadow_color, 30),
        (&mut s.border_color, 70),
        (&mut s.hilited_text_color, 95),
        (&mut s.hilited_back_color, 80),
        (&mut s.hilited_shadow_color, 10),
        (&mut s.hilited_candidate_text_color, 95),
        (&mut s.hilited_candidate_back_color, 90),
        (&mut s.hilited_candidate_shadow_color, 20),
        (&mut s.hilited_candidate_border_color, 20),
        (&mut s.hilited_label_text_color, 90),
        (&mut s.hilited_comment_text_color, 85),
        (&mut s.hilited_mark_color, 40),
        (&mut s.prevpage_color, 60),
        (&mut s.nextpage_color, 60),
    ] {
        *c = color(opaque);
    }

    let mut ctx = Context::default();
    let kind = r.below(100);
    if kind < 85 {
        let n = r.range(1, 9) as usize;
        for i in 0..n {
            ctx.cinfo.candies.push(Text::new(w(r.pick(&WORDS))));
            ctx.cinfo.comments.push(Text::new(w(r.pick(&NOTES))));
            ctx.cinfo.labels.push(Text::new(w(&((i + 1) % 10).to_string())));
        }
        ctx.cinfo.highlighted = r.range(-1, n as i32);
        ctx.cinfo.current_page = r.range(0, 1);
        ctx.cinfo.is_last_page = r.chance(50);
    }
    if kind < 95 {
        ctx.preedit = match r.below(4) {
            0 => Text::new(w("ni hao\u{2038}")),
            1 => hilited("小狼毫pei se\u{2038}", 3, 9),
            2 => hilited("pei se", 0, 6),
            _ => hilited("你好shi jie", 2, 9),
        };
    }
    let mut status = composing();
    let full = matches!(
        s.layout_type,
        LayoutType::VerticalFullscreen
            | LayoutType::HorizontalFullscreen
            | LayoutType::VerticalTextFullscreen
    );
    if kind >= 85 {
        // The original searches a font size for ever if nothing visible grows with it.
        ctx.preedit.clear();
        if r.chance(50) && !full {
            ctx.aux = Text::new(w("正在部署 RIME"));
        }
        status.composing = false;
    }
    status.ascii_mode = r.chance(20);
    status.full_shape = r.chance(20);
    status.disabled = r.chance(5);
    if r.chance(20) {
        status.ty = IconType::FullShape;
    }
    if r.chance(5) {
        status.schema_id = w(".default");
        s.margin_x = -s.margin_x;
    }
    if full {
        s.inline_preedit = false;
        s.label_font_point = s.label_font_point.max(7);
        s.comment_font_point = s.comment_font_point.max(7);
    }
    // At some scales the original loses a point when it converts a font size to pixels and
    // back, and then its full-screen search never ends.
    let safe = |dpi: &u32| {
        let s = *dpi as f32 / 72.0;
        !full || (1..2000).all(|p| (p as f32 * s / s) as i32 == p)
    };
    let scales = [96, 96, 120, 144, 168, 192, 216, 240];
    let scales: Vec<u32> = scales.into_iter().filter(safe).collect();
    let view = View {
        dpi: r.pick(&scales),
        in_server: r.chance(50),
        reversed: s.vertical_auto_reverse && s.layout_type == LayoutType::Vertical && r.chance(50),
        hover: r.chance(20).then(|| r.below(5)),
        ..View::default()
    };
    Case { style: s, ctx, status, view, pixels }
}

fn write_cases(cases: &[Case]) -> Vec<u8> {
    let mut o = Writer::default();
    o.i32(cases.len() as i32);
    for c in cases {
        o.i32(c.view.dpi as i32);
        o.bool(c.pixels);
        o.bool(c.view.reversed);
        o.i32(c.view.hover.map_or(-1, |h| h as i32));
        o.bool(c.view.in_server);
        c.style.encode(&mut o);
        o.text(&c.ctx.preedit);
        o.text(&c.ctx.aux);
        let info = &c.ctx.cinfo;
        o.i32(info.current_page);
        o.bool(info.is_last_page);
        o.i32(info.total_pages);
        o.i32(info.highlighted);
        o.texts(&info.candies);
        o.texts(&info.comments);
        o.texts(&info.labels);
        o.str(&c.status.schema_name);
        o.str(&c.status.schema_id);
        o.bool(c.status.ascii_mode);
        o.bool(c.status.composing);
        o.bool(c.status.disabled);
        o.bool(c.status.full_shape);
        o.u8(c.status.ty as u8);
    }
    o.buf
}

struct Answer {
    numbers: Vec<i32>,
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

/// The work area and icon size the C++ side has seen, and its results. A missing answer
/// means that the original never came back from that case.
type Answers = ((i32, i32), i32, Vec<Option<Answer>>);

fn ask_cpp(name: &str, cases: &[Case]) -> Option<Answers> {
    let dir = project_file("target/weasel-ui/cpp");
    let exe = dir.join("reference.exe");
    if !exe.exists() {
        let script = project_file("crates/weasel-ui/tests/cpp/build.cmd");
        let built = Command::new("cmd").arg("/c").arg(script).output();
        if !exe.exists() {
            println!("no C++ reference program, comparison skipped: {built:?}");
            return None;
        }
    }
    let file = |suffix: &str| -> PathBuf { dir.join(format!("{name}.{suffix}")) };
    std::fs::write(file("cases"), write_cases(cases)).expect("write cases");
    let mut head = Vec::new();
    let mut answers: Vec<Option<Answer>> = Vec::new();
    let mut hung = 0;
    while answers.len() < cases.len() {
        let run = Command::new(&exe)
            .args([file("cases"), file("results")])
            .arg(answers.len().to_string())
            .output()
            .expect("run");
        let said = String::from_utf8_lossy(&run.stdout).trim().to_owned();
        let stuck = run.status.code() == Some(9);
        if !run.status.success() && !stuck {
            let number = said.split([' ', ':']).nth(1).and_then(|n| n.parse::<usize>().ok());
            let case = number.and_then(|n| cases.get(n)).map(describe).unwrap_or_default();
            panic!("reference.exe: {said} {}\n{case}", run.status);
        }
        let raw = std::fs::read(file("results")).expect("results");
        let mut ints = raw.chunks_exact(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let mut take = |n: usize| -> Vec<i32> { ints.by_ref().take(n).collect() };
        head = take(3);
        while let Some(&n) = take(1).first() {
            let numbers = take(n as usize);
            let size = take(2);
            let (width, height) = (size[0] as usize, size[1] as usize);
            let pixels = take(width * height).into_iter().map(|v| v as u32).collect();
            answers.push(Some(Answer { numbers, width, height, pixels }));
        }
        if stuck {
            answers.push(None);
            hung += 1;
        } else {
            println!("C++: {said}");
        }
    }
    println!("{hung} of {} cases hang in the original", cases.len());
    let _ = std::fs::remove_file(file("cases"));
    let _ = std::fs::remove_file(file("results"));
    Some(((head[0], head[1]), head[2], answers))
}

fn describe(c: &Case) -> String {
    let texts = |v: &[Text]| v.iter().map(|t| from_w(&t.str)).collect::<Vec<_>>().join("|");
    format!(
        "{:?} dpi {} preedit {:?} aux {:?} candidates {} comments {} highlighted {} {:?}\n{:?}",
        c.style.layout_type,
        c.view.dpi,
        from_w(&c.ctx.preedit.str),
        from_w(&c.ctx.aux.str),
        texts(&c.ctx.cinfo.candies),
        texts(&c.ctx.cinfo.comments),
        c.ctx.cinfo.highlighted,
        c.status,
        c.style
    )
}

const RECT_NAMES: [&str; 12] = [
    "content", "preedit", "aux", "preedit before", "preedit hilite", "preedit after",
    "aux before", "aux hilite", "aux after", "icon", "prev page", "next page",
];

fn name_of(index: usize, candidates: usize) -> String {
    let heads = ["width", "height", "offset x", "offset y", "mark w", "mark h", "mark gap"];
    let side = ["left", "top", "right", "bottom"];
    if index < 7 {
        return heads[index].into();
    }
    let i = index - 7;
    if i < 48 {
        return format!("{} {}", RECT_NAMES[i / 4], side[i % 4]);
    }
    let i = i - 48;
    if i < candidates * 16 {
        let part = ["line", "label", "text", "comment"][i % 16 / 4];
        return format!("candidate {} {part} {}", i / 16, side[i % 4]);
    }
    format!("corner flags {}", i - candidates * 16)
}

/// The full-screen search of the original runs its layout several times and lets rectangles
/// of things that are not there (no icon, no comment) drift with every round. They are empty
/// and never drawn; only their position differs.
fn without_drift(case: &Case, numbers: &[i32]) -> Vec<i32> {
    let mut out = numbers.to_vec();
    if case.style.layout_type as i32 >= LayoutType::VerticalFullscreen as i32 {
        let rects = 7 + 48 + case.ctx.cinfo.candies.len() * 16;
        for r in out[7..rects].chunks_exact_mut(4) {
            if r[0] == r[2] && r[1] == r[3] {
                r.fill(0);
            }
        }
    }
    out
}

/// The largest difference in any of the four channels.
fn distance(a: u32, b: u32) -> u8 {
    let pairs = a.to_le_bytes().into_iter().zip(b.to_le_bytes());
    pairs.map(|(x, y)| x.abs_diff(y)).max().unwrap_or(0)
}

/// How often pixels differ by more than each of the limits.
#[derive(Clone, Default)]
struct Tally {
    pictures: usize,
    identical: usize,
    pixels: usize,
    off: [usize; LIMITS.len()],
    most: u8,
}
const LIMITS: [u8; 5] = [0, 4, 16, 48, 96];
/// Index of the limit that counts as visible.
const VISIBLE: usize = 3;

impl Tally {
    fn of(ours: &[u32], theirs: &[u32]) -> Tally {
        let mut t = Tally { pictures: 1, pixels: ours.len(), ..Tally::default() };
        for (&a, &b) in ours.iter().zip(theirs) {
            let d = distance(a, b);
            t.most = t.most.max(d);
            for (n, limit) in t.off.iter_mut().zip(LIMITS) {
                *n += usize::from(d > limit);
            }
        }
        t.identical = usize::from(t.most == 0);
        t
    }
    fn add(&mut self, other: &Tally) {
        self.pictures += other.pictures;
        self.identical += other.identical;
        self.pixels += other.pixels;
        self.most = self.most.max(other.most);
        self.off.iter_mut().zip(other.off).for_each(|(a, b)| *a += b);
    }
    fn print(&self, name: &str) {
        println!(
            "{name:44} {:4} pictures {:4} identical {:9} pixels, off by more than {LIMITS:?}: {:?}, at most {}",
            self.pictures, self.identical, self.pixels, self.off, self.most
        );
    }
}

#[test]
fn rectangles_are_the_same() {
    let mut r = Rng(0x2026_1223_0001);
    let mut cases: Vec<Case> = (0..1500).map(|_| random_case(&mut r, false)).collect();
    let Some((work, icon_size, answers)) = ask_cpp("rectangles", &cases) else { return };
    let mut off = Offscreen::new();
    let mut wrong = 0;
    for (k, (case, answer)) in cases.iter_mut().zip(&answers).enumerate() {
        let Some(answer) = answer else { continue };
        case.view.screen = work;
        case.view.icon_size = icon_size;
        off.forget_fonts();
        let ours = off.numbers(&case.style, &case.ctx, &case.status, &case.view);
        let ours = without_drift(case, &ours);
        let theirs = without_drift(case, &answer.numbers);
        if ours == theirs {
            continue;
        }
        wrong += 1;
        if wrong <= 6 {
            println!("--- case {k}: {}", describe(case));
            let n = case.ctx.cinfo.candies.len();
            for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
                if a != b {
                    println!("  {}: ours {a}, C++ {b}", name_of(i, n));
                }
            }
            if ours.len() != theirs.len() {
                println!("  {} numbers, C++ {}", ours.len(), theirs.len());
            }
        }
    }
    println!("{} cases, {} numbers compared, {wrong} cases differ", cases.len(),
        answers.iter().flatten().map(|a| a.numbers.len()).sum::<usize>());
    assert_eq!(wrong, 0);
}

#[test]
fn pixels_are_the_same() {
    let mut r = Rng(0x2026_1223_0002);
    let mut cases: Vec<Case> = (0..300).map(|_| random_case(&mut r, true)).collect();
    let yaml = Yaml::load(&project_file("testdata/shared19/weasel.yaml"));
    for scheme in yaml.schemes() {
        for layout in [LayoutType::Vertical, LayoutType::Horizontal, LayoutType::VerticalText] {
            cases.push(Case {
                style: with_layout(style(&yaml, &scheme), layout),
                ctx: page(&PLAIN, 0),
                status: composing(),
                view: View::default(),
                pixels: true,
            });
        }
    }
    let Some((work, icon_size, answers)) = ask_cpp("pixels", &cases) else { return };
    let mut off = Offscreen::new();
    let mut wrong = 0;
    let mut groups: BTreeMap<String, Tally> = BTreeMap::new();
    let mut all = Tally::default();
    let mut worst: Vec<(usize, u8, usize)> = Vec::new();
    let mut render = |case: &Case| {
        off.forget_fonts();
        off.render(&case.style, &case.ctx, &case.status, &case.view)
    };
    for (k, (case, answer)) in cases.iter_mut().zip(&answers).enumerate() {
        let Some(answer) = answer else { continue };
        if answer.width == 0 {
            continue;
        }
        case.view.screen = work;
        case.view.icon_size = icon_size;
        let ours = render(case);
        if (ours.width, ours.height) != (answer.width, answer.height) {
            println!("case {k}: size {}x{} C++ {}x{}\n{}", ours.width, ours.height, answer.width,
                answer.height, describe(case));
            wrong += 1;
            continue;
        }
        let t = Tally::of(&ours.pixels, &answer.pixels);
        let emoji = case.ctx.cinfo.candies.iter().any(|c| c.str.contains(&0xd83d));
        let blurred = case.style.antialias_mode == AntiAliasMode::ClearType && case.style.back_color as u32 >> 24 != 0xff;
        let name = format!("{:?} {:?}{}", case.style.layout_type, case.style.antialias_mode,
            if blurred { SEE_THROUGH } else if emoji { " with emoji" } else { "" });
        groups.entry(name).or_default().add(&t);
        all.add(&t);
        worst.push((t.off[VISIBLE], t.most, k));
    }
    groups.iter().for_each(|(name, t)| t.print(name));
    all.print("all");
    worst.sort_unstable_by(|a, b| b.cmp(a));
    worst.truncate(8);
    let mut shots: Vec<(usize, usize, Vec<u32>)> = Vec::new();
    let mut report = String::new();
    for &(visible, most, k) in &worst {
        let (case, Some(theirs)) = (&cases[k], &answers[k]) else { continue };
        let ours = render(case);
        let line = format!("case {k}: {visible} pixels visibly different, by up to {most}: {}", describe(case));
        println!("{}", line.lines().next().unwrap_or_default());
        report += &line;
        report += "\n\n";
        report_area(&ours.pixels, theirs);
        let diff = ours.pixels.iter().zip(&theirs.pixels)
            .map(|(&a, &b)| 0xff00_0000 | u32::from(distance(a, b).saturating_mul(4)) << 16)
            .collect();
        shots.push((ours.width, ours.height, ours.pixels));
        shots.push((theirs.width, theirs.height, theirs.pixels.clone()));
        shots.push((theirs.width, theirs.height, diff));
    }
    if !shots.is_empty() {
        arrange(&shots, 1800).save(&out_dir().join("against_cpp_worst.png"));
        let _ = std::fs::write(out_dir().join("against_cpp_worst.txt"), report);
    }
    assert_eq!(wrong, 0, "pictures of another size");
    // Shadows are computed exactly here and approximately there, and Direct2D draws small round
    // corners with two or four straight lines; neither is visible. Anything more would be.
    for (name, t) in groups.iter().filter(|(name, _)| !name.ends_with(SEE_THROUGH)) {
        // without smoothing a pixel on an edge has either the one colour or the other
        let share = if name.contains("Aliased") { 250 } else { 500 };
        assert!(t.off[VISIBLE] * share <= t.pixels, "{name} looks different");
    }
}
/// Direct2D cannot draw subpixels on a window that one can see through: the original shows texts in wrong, much too
/// bright colours there. Here they have the colours of the style.
const SEE_THROUGH: &str = " on a window to look through";

/// Where two pictures differ visibly, and how.
fn report_area(ours: &[u32], theirs: &Answer) {
    let spots: Vec<(usize, usize, u32, u32)> = ours
        .iter()
        .zip(&theirs.pixels)
        .enumerate()
        .filter(|(_, (a, b))| distance(**a, **b) > LIMITS[VISIBLE])
        .map(|(i, (a, b))| (i % theirs.width, i / theirs.width, *a, *b))
        .collect();
    let (Some(x0), Some(x1)) =
        (spots.iter().map(|s| s.0).min(), spots.iter().map(|s| s.0).max())
    else {
        return;
    };
    let (y0, y1) = (spots.first().map_or(0, |s| s.1), spots.last().map_or(0, |s| s.1));
    println!("  in x {x0}..={x1}, y {y0}..={y1} of {}x{}", theirs.width, theirs.height);
    for s in spots.iter().step_by((spots.len() / 6).max(1)).take(6) {
        println!("    at {},{}: ours {:08x}, C++ {:08x}", s.0, s.1, s.2, s.3);
    }
}
