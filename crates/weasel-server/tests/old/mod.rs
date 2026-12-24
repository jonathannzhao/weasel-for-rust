// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The original server as a process, its protocol, and its answers in our terms.
use crate::common::*;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use weasel_ipc::*;
use weasel_server::place::Place;

const ECHO: u32 = 0x8001; // WM_APP + 1; the others follow
const START_SESSION: u32 = ECHO + 1;
const PROCESS_KEY_EVENT: u32 = ECHO + 3;
const SHUTDOWN_SERVER: u32 = ECHO + 4;
const FOCUS_IN: u32 = ECHO + 5;
const FOCUS_OUT: u32 = ECHO + 6;
const COMMIT_COMPOSITION: u32 = ECHO + 10;
const CLEAR_COMPOSITION: u32 = ECHO + 11;
const TRAY_COMMAND: u32 = ECHO + 12;
const SELECT_CANDIDATE: u32 = ECHO + 13;
const HIGHLIGHT_CANDIDATE: u32 = ECHO + 14;
const CHANGE_PAGE: u32 = ECHO + 15;

/// The original with the files of one of our sites, but in folders of its own.
pub struct Old {
    process: Child,
    pipe: String,
}
impl Old {
    pub fn start(program: &Path, place: &Place) -> Old {
        assert!(is_wine());
        let home = place.program_dir.join("original");
        let _ = std::fs::remove_dir_all(&home);
        let (user, temp) = (home.join("appdata").join("Rime"), home.join("temp"));
        std::fs::create_dir_all(&temp).unwrap();
        copy_dir(&place.dirs.shared, &home.join("data"));
        copy_dir(&place.dirs.user, &user);
        // It compiles its own dictionaries. Only the settings program builds weasel.yaml.
        let _ = std::fs::remove_dir_all(user.join("build"));
        let _ = std::fs::remove_file(user.join("user.yaml"));
        std::fs::create_dir_all(user.join("build")).unwrap();
        std::fs::copy(place.dirs.staging.join("weasel.yaml"), user.join("build").join("weasel.yaml")).unwrap();
        for file in ["WeaselServer.exe", "rime.dll", "WinSparkle.dll"] {
            std::fs::copy(program.join(file), home.join(file)).unwrap();
        }
        let process = Command::new(home.join("WeaselServer.exe"))
            .current_dir(&home)
            .env("APPDATA", home.join("appdata"))
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .spawn()
            .unwrap();
        Old { process, pipe: format!(r"\\.\pipe\{}\WeaselNamedPipe", user_name()) }
    }

    fn connect(&mut self) -> File {
        let begin = Instant::now();
        loop {
            if let Ok(pipe) = File::options().read(true).write(true).open(&self.pipe) {
                return pipe;
            }
            assert!(self.process.try_wait().unwrap().is_none(), "the original has ended");
            assert!(begin.elapsed() < Duration::from_secs(120), "the original does not answer");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn session(&mut self, app: &str) -> OldSession {
        let mut s = OldSession { pipe: self.connect(), id: 0, welcome: Response::default() };
        let hello = format!("action=session\nsession.client_app={app}\nsession.client_type=tsf\n.\n");
        s.welcome = s.ask(START_SESSION, 0, &hello);
        s.id = s.welcome.result;
        assert_ne!(s.id, 0, "the original gives no session");
        s
    }

    pub fn quit(&mut self) {
        let mut s = OldSession { pipe: self.connect(), id: 0, welcome: Response::default() };
        s.ask(SHUTDOWN_SERVER, 0, "");
        let begin = Instant::now();
        while self.process.try_wait().unwrap().is_none() {
            if begin.elapsed() > Duration::from_secs(10) {
                println!("the original does not end by itself");
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Old {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

pub struct OldSession {
    pipe: File,
    id: u32,
    welcome: Response,
}
impl OldSession {
    fn ask(&mut self, what: u32, parameter: u32, body: &str) -> Response {
        let mut message = Vec::new();
        [what, parameter, self.id].iter().for_each(|v| message.extend(v.to_le_bytes()));
        body.encode_utf16().for_each(|c| message.extend(c.to_le_bytes()));
        self.pipe.write_all(&message).unwrap();
        let mut answer = vec![0; 1 << 17];
        let n = self.pipe.read(&mut answer).unwrap();
        let result = u32::from_le_bytes(answer[..4].try_into().unwrap());
        let text: Vec<u16> = answer[4..n].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        Response { result, ..parse(&text[..end]) }
    }
}

fn unescape(s: &[u16]) -> WString {
    let mut out = Vec::new();
    let mut units = s.iter().copied();
    while let Some(c) = units.next() {
        if c != b'\\' as u16 {
            out.push(c);
            continue;
        }
        match units.next() {
            Some(c) if c == b'n' as u16 => out.push(b'\n' as u16),
            Some(c) if c == b't' as u16 => out.push(b'\t' as u16),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

/// What `ResponseParser` and its helpers make of an answer.
fn parse(text: &[u16]) -> Response {
    let mut r = Response::default();
    let mut has_context = false;
    for line in text.split(|c| *c == b'\n' as u16) {
        let Some(at) = line.iter().position(|c| *c == b'=' as u16) else { continue };
        let (key, value) = (from_w(&line[..at]), &line[at + 1..]);
        let on = !value.is_empty() && value != [b'0' as u16];
        match key.as_str() {
            "action" => {
                let actions = from_w(value);
                has_context = actions.split(',').any(|a| a == "ctx");
                if actions.split(',').any(|a| a == "status") {
                    r.status = Some(Status::default());
                }
            }
            "commit" => r.commit = Some(unescape(value)),
            "ctx.preedit" => r.preedit = Some(Text::new(unescape(value))),
            "ctx.preedit.cursor" => {
                let n: Vec<i32> = from_w(value).split(',').map(|n| n.parse().unwrap()).collect();
                let range = TextRange { start: n[0], end: n[1], cursor: n[2] };
                r.preedit.as_mut().unwrap().attributes.push(TextAttribute { range, ty: TextAttributeType::Highlighted });
            }
            "ctx.cand" => r.cinfo = Some(candidates_of(value)),
            "config.inline_preedit" => r.inline_preedit = on,
            "style" => r.style = Some(Box::new(style_of(value))),
            _ => {
                let s = r.status.as_mut().unwrap_or_else(|| panic!("{key}"));
                match key.as_str() {
                    "status.ascii_mode" => s.ascii_mode = on,
                    "status.composing" => s.composing = on,
                    "status.disabled" => s.disabled = on,
                    "status.full_shape" => s.full_shape = on,
                    "status.schema_id" => s.schema_id = value.to_vec(),
                    _ => panic!("{key}"),
                }
            }
        }
    }
    assert!(has_context || r.preedit.is_none(), "a context that the client would not look at");
    r
}

/// boost::archive::text_wiarchive, as far as it is needed.
struct Archive<'a> {
    rest: &'a [u16],
    known: HashSet<&'static str>,
}
impl<'a> Archive<'a> {
    fn new(text: &'a [u16]) -> Self {
        let mut a = Archive { rest: text, known: HashSet::new() };
        assert_eq!(from_w(&a.string()), "serialization::archive");
        a.number(); // version of the library
        a
    }
    fn number(&mut self) -> i32 {
        let space = |c: &u16| *c == b' ' as u16;
        while self.rest.first().is_some_and(space) {
            self.rest = &self.rest[1..];
        }
        let n = self.rest.iter().position(space).unwrap_or(self.rest.len());
        let (number, rest) = self.rest.split_at(n);
        self.rest = rest;
        from_w(number).parse::<i64>().unwrap_or_else(|_| panic!("a number, not {:?}", from_w(number))) as i32
    }
    fn flag(&mut self) -> bool {
        self.number() != 0
    }
    fn choice<T: From<i32>>(&mut self) -> T {
        self.number().into()
    }
    fn string(&mut self) -> WString {
        let n = self.number() as usize;
        let (text, rest) = self.rest[1..].split_at(n);
        self.rest = rest;
        text.to_vec()
    }
    /// The first object of a class is preceded by its tracking level and version.
    fn object(&mut self, class: &'static str) {
        if self.known.insert(class) {
            self.number();
            self.number();
        }
    }
    fn list<T>(&mut self, class: &'static str, mut item: impl FnMut(&mut Self) -> T) -> Vec<T> {
        self.object(class);
        let n = self.number();
        self.number(); // version of the items
        (0..n).map(|_| item(self)).collect()
    }
    fn texts(&mut self) -> Vec<Text> {
        self.list("texts", |a| {
            a.object("text");
            let str = unescape(&a.string());
            let attributes = a.list("attributes", |a| {
                a.object("attribute");
                a.object("range");
                let range = TextRange { start: a.number(), end: a.number(), cursor: a.number() };
                let ty = if a.number() == 1 { TextAttributeType::Highlighted } else { TextAttributeType::None };
                TextAttribute { range, ty }
            });
            Text { str, attributes }
        })
    }
}

fn candidates_of(text: &[u16]) -> CandidateInfo {
    let mut a = Archive::new(text);
    a.object("candidates");
    CandidateInfo {
        current_page: a.number(),
        total_pages: a.number(),
        highlighted: a.number(),
        is_last_page: a.flag(),
        candies: a.texts(),
        comments: a.texts(),
        labels: a.texts(),
    }
}

fn style_of(text: &[u16]) -> UIStyle {
    let mut a = Archive::new(text);
    a.object("style");
    let mut s = UIStyle::default();
    macro_rules! read {
        ($($kind:ident: $($field:ident)+;)*) => { $($(s.$field = a.$kind();)+)* };
    }
    read! {
        string: font_face label_font_face comment_font_face;
        choice: hover_type;
        number: font_point label_font_point comment_font_point candidate_abbreviate_length;
        flag: inline_preedit;
        choice: align_type;
        choice: antialias_mode;
        string: mark_text;
        choice: preedit_type;
        flag: display_tray_icon ascii_tip_follow_cursor;
        string: current_zhung_icon current_ascii_icon current_half_icon current_full_icon;
        flag: enhanced_position click_to_capture;
        string: label_text_format;
        choice: layout_type;
        flag: vertical_text_left_to_right vertical_text_with_wrap vertical_right_to_left paging_on_scroll;
        number: min_width max_width min_height max_height border margin_x margin_y spacing candidate_spacing
            hilite_spacing hilite_padding_x hilite_padding_y round_corner round_corner_ex shadow_radius
            shadow_offset_x shadow_offset_y;
        flag: vertical_auto_reverse;
        number: text_color candidate_text_color candidate_back_color candidate_shadow_color candidate_border_color
            label_text_color comment_text_color back_color shadow_color border_color hilited_text_color
            hilited_back_color hilited_shadow_color hilited_candidate_text_color hilited_candidate_back_color
            hilited_candidate_shadow_color hilited_candidate_border_color hilited_label_text_color
            hilited_comment_text_color hilited_mark_color prevpage_color nextpage_color client_caps baseline
            linespacing;
    }
    assert!(a.rest.iter().all(|c| *c == b' ' as u16), "something is left over");
    s
}

/// An answer as names and values.
fn describe(r: &Response) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut add = |name: &str, value: String| out.push((name.to_string(), value));
    let text = |s: &[u16]| format!("{:?}", from_w(s));
    add("result", r.result.to_string());
    add("commit", format!("{:?}", r.commit.as_deref().map(from_w)));
    add("inline_preedit", r.inline_preedit.to_string());
    if let Some(s) = &r.status {
        let flags = format!("ascii {}, composing {}, full {}", s.ascii_mode, s.composing, s.full_shape);
        add("status", format!("{flags}, disabled {}, schema {}", s.disabled, text(&s.schema_id)));
    }
    if let Some(p) = &r.preedit {
        add("preedit", text(&p.str));
        add("preedit.attributes", format!("{:?}", p.attributes));
    }
    if let Some(c) = &r.cinfo {
        let page = (c.current_page, c.total_pages, c.highlighted, c.is_last_page);
        add("page, pages, highlighted, last", format!("{page:?}"));
        for (name, list) in [("candidates", &c.candies), ("comments", &c.comments), ("labels", &c.labels)] {
            add(name, format!("{:?}", list.iter().map(|t| from_w(&t.str)).collect::<Vec<_>>()));
            add("attributes", list.iter().map(|t| t.attributes.len()).sum::<usize>().to_string());
        }
    }
    if let Some(s) = &r.style {
        let mut rest = s.clone();
        for (name, field) in [
            ("font_face", &mut rest.font_face),
            ("label_font_face", &mut rest.label_font_face),
            ("comment_font_face", &mut rest.comment_font_face),
            ("mark_text", &mut rest.mark_text),
            ("label_text_format", &mut rest.label_text_format),
            ("current_zhung_icon", &mut rest.current_zhung_icon),
            ("current_ascii_icon", &mut rest.current_ascii_icon),
            ("current_half_icon", &mut rest.current_half_icon),
            ("current_full_icon", &mut rest.current_full_icon),
        ] {
            add(name, text(&std::mem::take(field)));
        }
        for line in format!("{rest:#?}").lines() {
            if let Some((name, value)) = line.split_once(": ") {
                let value = value.trim_end_matches(',');
                let value = match value.parse::<i32>() {
                    Ok(v) if name.contains("color") => format!("{v:#010x}"),
                    _ => value.to_string(),
                };
                add(&format!("style.{}", name.trim()), value);
            }
        }
    }
    out
}

/// Sends the same to both servers.
pub struct Pair {
    old: OldSession,
    new: Typist,
    history: String,
    compared: usize,
    /// Name of the field, and where.
    differences: Vec<(String, String)>,
    /// Do not print what somebody has written.
    pub private: bool,
}
impl Pair {
    pub fn new(old: OldSession, pipe: &str, app: &str) -> Pair {
        let (new, welcome) = Typist::connect(pipe, app);
        let (mut a, mut b) = (old.welcome.clone(), welcome);
        (a.result, b.result) = (0, 0); // each has numbers of its own
        let mut pair =
            Pair { old, new, history: String::new(), compared: 0, differences: Vec::new(), private: false };
        pair.compare("(start)", &a, &b);
        pair
    }
    pub fn note(&mut self, what: &str) {
        self.history = format!("[{what}] ");
    }
    fn compare(&mut self, what: &str, old: &Response, new: &Response) {
        self.history.push_str(what);
        self.compared += 1;
        let (a, b) = (describe(old), describe(new));
        let find = |list: &[(String, String)], name: &str| {
            list.iter().find(|f| f.0 == name).map_or("(nothing)".to_string(), |f| f.1.clone())
        };
        let mut names: Vec<&String> = a.iter().chain(&b).map(|f| &f.0).collect();
        let mut seen = HashSet::new();
        names.retain(|n| seen.insert(n.as_str()));
        for name in names {
            let (theirs, ours) = (find(&a, name), find(&b, name));
            if theirs != ours {
                let values = if self.private { String::new() } else { format!(": original {theirs}, ours {ours}") };
                let tail: String = self.history.chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect();
                self.differences.push((name.clone(), format!("after ...{tail}: {name}{values}")));
            }
        }
    }
    pub fn key(&mut self, keycode: u32, mask: u32) {
        let old = self.old.ask(PROCESS_KEY_EVENT, keycode | mask << 16, "");
        let new = self.new.key(keycode, mask);
        let name = match char::from_u32(keycode).filter(|c| c.is_ascii_graphic() || *c == ' ') {
            Some(c) => c.to_string(),
            None => format!("<{keycode:x}>"),
        };
        let what = match mask {
            0 => name,
            RELEASE => String::new(),
            _ => format!("{{{mask:x}+{name}}}"),
        };
        self.compare(&what, &old, &new);
    }
    pub fn press(&mut self, keycode: u32) {
        self.key(keycode, 0);
        self.key(keycode, RELEASE);
    }
    pub fn text(&mut self, text: &str) {
        text.chars().for_each(|c| self.press(c as u32));
    }
    /// Requests that the original answers with a bare number: compares the state afterwards.
    pub fn ask(&mut self, request: Request) {
        let (what, parameter) = match &request {
            Request::CommitComposition => (COMMIT_COMPOSITION, 0),
            Request::ClearComposition => (CLEAR_COMPOSITION, 0),
            Request::TrayCommand(id) => (TRAY_COMMAND, *id),
            Request::SelectCandidateOnCurrentPage(i) => (SELECT_CANDIDATE, *i),
            Request::HighlightCandidateOnCurrentPage(i) => (HIGHLIGHT_CANDIDATE, *i),
            Request::ChangePage { backward } => (CHANGE_PAGE, *backward as u32),
            Request::FocusIn { .. } => (FOCUS_IN, 0),
            Request::FocusOut => (FOCUS_OUT, 0),
            _ => panic!("{request:?} is not comparable"),
        };
        let name = format!("{{{request:?}}}");
        let first = self.old.ask(what, parameter, "");
        let mut old = self.old.ask(PROCESS_KEY_EVENT, 0, "");
        old.commit = first.commit.or(old.commit);
        old.style = first.style.or(old.style);
        let first = self.new.send(request);
        let mut new = self.new.state();
        new.commit = first.commit.or(new.commit);
        new.style = first.style.or(new.style);
        self.compare(&name, &old, &new);
    }
    pub fn different_fields(&self) -> Vec<String> {
        let names: std::collections::BTreeSet<_> = self.differences.iter().map(|d| d.0.clone()).collect();
        names.into_iter().collect()
    }
    pub fn report(&self) -> usize {
        let shown = 25;
        self.differences.iter().take(shown).for_each(|d| println!("  {}", d.1));
        if self.differences.len() > shown {
            println!("  ... and {} more", self.differences.len() - shown);
        }
        println!("  {} answers compared, {} differences", self.compared, self.differences.len());
        self.differences.len()
    }
}
