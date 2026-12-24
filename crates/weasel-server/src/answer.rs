// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Turns the state of an input session into what the text service gets to see: the port of
//! `_Respond` and `_GetCandidateInfo`. Text becomes UTF-16 here, once, for all consumers.
use rime_core::composition::Preedit;
use rime_core::session::{ContextView, MenuView};
use weasel_ipc::types::*;

pub fn utf16(s: &str) -> WString {
    // UTF-16 never needs more units than UTF-8 needs bytes
    let mut out = Vec::with_capacity(s.len());
    if s.is_ascii() {
        out.extend(s.bytes().map(u16::from));
    } else {
        out.extend(s.encode_utf16());
    }
    out
}

/// How many UTF-16 units the first `bytes` bytes of `s` make.
fn units(s: &str, bytes: usize) -> i32 {
    let head = &s.as_bytes()[..bytes.min(s.len())];
    if head.is_ascii() {
        return head.len() as i32;
    }
    match std::str::from_utf8(head) {
        Ok(h) => h.encode_utf16().count() as i32,
        // a position inside a character: the broken rest counts as one unit
        Err(_) => String::from_utf8_lossy(head).encode_utf16().count() as i32,
    }
}

fn text(s: &str) -> Text {
    Text::new(utf16(s))
}

pub fn candidate_info(menu: &MenuView) -> CandidateInfo {
    let n = menu.candidates.len();
    let (labels, keys) = (menu.select_labels(), menu.select_keys().as_bytes());
    let label = |i: usize| -> Text {
        if !labels.is_empty() {
            text(labels.get(i).map_or("", |l| l))
        } else if !keys.is_empty() {
            Text::new(keys.get(i).map(|&k| k as u16).into_iter().collect())
        } else {
            Text::new(vec![b'0' as u16 + ((i + 1) % 10) as u16])
        }
    };
    let mut info = CandidateInfo {
        current_page: menu.page_no as i32,
        is_last_page: menu.is_last_page,
        // unknown: the engine produces candidates only as far as somebody looks
        total_pages: 0,
        highlighted: menu.highlighted as i32,
        candies: Vec::with_capacity(n),
        comments: Vec::with_capacity(n),
        labels: Vec::with_capacity(n),
    };
    for (i, c) in menu.candidates.iter().enumerate() {
        info.candies.push(c.with_text(text));
        info.comments.push(text(&c.comment()));
        info.labels.push(label(i));
    }
    info
}

/// What goes into the document while composing.
pub fn preedit(view: &ContextView, info: Option<&CandidateInfo>, style: &UIStyle) -> Text {
    let empty = Preedit::default();
    let p = view.preedit.as_ref().unwrap_or(&empty);
    let mut out = Text::default();
    match style.preedit_type {
        PreeditType::Preview if !view.commit_text_preview.is_empty() => {
            out.str = utf16(&view.commit_text_preview);
            let end = out.str.len() as i32;
            highlight(&mut out, 0, end, end);
            return out;
        }
        PreeditType::PreviewAll => {
            out.str = utf16(&p.text);
            append_candidates(&mut out.str, info, style);
        }
        // without a preview, too
        PreeditType::Composition | PreeditType::Preview => out.str = utf16(&p.text),
    }
    if p.sel_start <= p.sel_end {
        let at = |bytes| units(&p.text, bytes);
        highlight(&mut out, at(p.sel_start), at(p.sel_end), at(p.caret_pos));
    }
    out
}

fn highlight(t: &mut Text, start: i32, end: i32, cursor: i32) {
    t.attributes.push(TextAttribute { range: TextRange { start, end, cursor }, ty: TextAttributeType::Highlighted });
}

/// `preedit_type: preview_all` lists the whole page behind the input: "ni hao  [ *1.你好  2.拟好  ]".
fn append_candidates(out: &mut WString, info: Option<&CandidateInfo>, style: &UIStyle) {
    let push = |out: &mut WString, s: &str| out.extend(s.encode_utf16());
    push(out, "  [");
    let mark: &[u16] = if style.mark_text.is_empty() { &[b'*' as u16] } else { &style.mark_text };
    for i in 0..info.map_or(0, |c| c.candies.len()) {
        let Some(c) = info else { break };
        push(out, " ");
        if i as i32 == c.highlighted {
            out.extend_from_slice(mark);
        }
        // The original escapes labels and comments twice and unescapes them once, so a tab
        // or a backslash in them shows as an escape sequence.
        if style.label_font_point > 0 {
            format_label(&escape(&c.labels[i].str), &style.label_text_format, out);
        }
        out.extend_from_slice(&c.candies[i].str);
        push(out, " ");
        if style.comment_font_point > 0 {
            out.extend_from_slice(&escape(&c.comments[i].str));
        }
    }
    push(out, " ]");
}

fn escape(s: &[u16]) -> WString {
    let mut out = Vec::with_capacity(s.len());
    for &c in s {
        match u8::try_from(c) {
            Ok(b'\\') => out.extend([b'\\' as u16; 2]),
            Ok(b'\n') => out.extend([b'\\' as u16, b'n' as u16]),
            Ok(b'\t') => out.extend([b'\\' as u16, b't' as u16]),
            _ => out.push(c),
        }
    }
    out
}

/// `swprintf(format, label)` for the formats people use: one plain "%s".
fn format_label(label: &[u16], format: &[u16], out: &mut WString) {
    const PERCENT: u16 = b'%' as u16;
    let (mut i, mut label, begin) = (0, Some(label), out.len());
    while i < format.len() {
        let next = format.get(i + 1).copied().unwrap_or(0);
        match format[i] {
            PERCENT if next == PERCENT => {
                out.push(PERCENT);
                i += 1;
            }
            PERCENT if next == b's' as u16 || next == b'S' as u16 => {
                // only one argument is passed
                out.extend_from_slice(label.take().unwrap_or(&[]));
                i += 1;
            }
            c => out.push(c),
        }
        i += 1;
    }
    // the original's buffer has room for 127 characters
    out.truncate(begin + 127);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(text: &str, start: usize, end: usize, caret: usize) -> ContextView {
        ContextView {
            preedit: Some(Preedit { text: text.into(), sel_start: start, sel_end: end, caret_pos: caret }),
            ..Default::default()
        }
    }
    fn page() -> CandidateInfo {
        let t = |list: [&str; 2]| list.map(|s| Text::new(w(s))).to_vec();
        CandidateInfo {
            highlighted: 1,
            candies: t(["你好", "拟\\好"]),
            comments: t(["", "a\tb"]),
            labels: t(["1", "2"]),
            ..Default::default()
        }
    }

    #[test]
    fn positions_are_counted_in_utf16() {
        // two converted characters, one of them outside the basic plane, then the input
        let p = preedit(&view("你𠀀hao", 7, 10, 10), None, &UIStyle::default());
        assert_eq!(from_w(&p.str), "你𠀀hao");
        assert_eq!(p.attributes[0].range, TextRange { start: 3, end: 6, cursor: 6 });
        assert_eq!(p.attributes[0].ty, TextAttributeType::Highlighted);
        assert_eq!(units("你好", 4), 2, "inside a character");
        assert_eq!(units("abc", 99), 3);
    }

    #[test]
    fn preview_replaces_the_input() {
        let style = UIStyle { preedit_type: PreeditType::Preview, ..Default::default() };
        let mut v = view("ni hao", 0, 6, 6);
        assert_eq!(from_w(&preedit(&v, None, &style).str), "ni hao", "no preview, the input stays");
        v.commit_text_preview = "你好".into();
        let p = preedit(&v, None, &style);
        assert_eq!(from_w(&p.str), "你好");
        assert_eq!(p.attributes[0].range, TextRange { start: 0, end: 2, cursor: 2 });
    }

    #[test]
    fn preview_all_lists_the_page() {
        let mut style = UIStyle {
            preedit_type: PreeditType::PreviewAll,
            label_font_point: 12,
            comment_font_point: 12,
            ..Default::default()
        };
        let v = view("nihao", 0, 5, 5);
        let p = preedit(&v, Some(&page()), &style);
        assert_eq!(from_w(&p.str), "nihao  [ 1.你好  *2.拟\\好 a\\tb ]");
        assert_eq!(p.attributes[0].range, TextRange { start: 0, end: 5, cursor: 5 });
        style.label_font_point = 0;
        style.comment_font_point = 0;
        style.mark_text = w("▶");
        assert_eq!(from_w(&preedit(&v, Some(&page()), &style).str), "nihao  [ 你好  ▶拟\\好  ]");
    }

    #[test]
    fn labels_follow_the_format() {
        let f = |format: &str| {
            let mut out = w("x");
            format_label(&w("3"), &w(format), &mut out);
            from_w(&out)
        };
        assert_eq!(f("%s."), "x3.");
        assert_eq!(f("〔%s〕%%"), "x〔3〕%");
        assert_eq!(f("%s%s"), "x3");
        assert_eq!(f("100%"), "x100%");
        assert_eq!(f(&"a".repeat(500)).len(), 128);
    }
}
