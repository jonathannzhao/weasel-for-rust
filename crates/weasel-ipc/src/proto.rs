// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use crate::codec::{Reader, Writer};
use crate::types::*;

pub const PROTOCOL_VERSION: u32 = 1;

/// `keycode` is an X11 keysym, `mask` uses the ibus modifier bits of weasel's `KeyEvent.h`
/// folded to 16 bits (release = 1 << 14); see `expand_modifiers`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent {
    pub keycode: u32,
    pub mask: u32,
}
/// weasel packs the high ibus modifier bits into bits 8..16 on the wire.
pub fn expand_modifiers(m: u32) -> u32 {
    (m & 0xff) | ((m & 0xff00) << 16)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// What the document has before the caret, for guessing what comes next. It is the user's private
/// text: `Debug` gives away nothing but its length, so that no log quotes it by accident.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TextBefore(String);
impl TextBefore {
    /// In UTF-16 code units. More is never sent and never accepted.
    pub const MAX: usize = 64;

    /// Keeps the end of a longer text. Whoever cuts text off at some unit may leave half a
    /// character behind; that one goes, too.
    pub fn new(text: &[u16]) -> TextBefore {
        let end = &text[text.len().saturating_sub(Self::MAX)..];
        TextBefore(from_w(match end {
            [0xdc00..=0xdfff, rest @ ..] => rest,
            whole => whole,
        }))
    }
    /// Instead of a text: the program says that nobody should know what is typed there. No text is like this, because
    /// what stands for a picture is never sent.
    pub fn secret() -> TextBefore {
        TextBefore(SECRET.into())
    }
    pub fn is_secret(&self) -> bool {
        self.0 == SECRET
    }
}
const SECRET: &str = "\u{fffc}";
impl std::ops::Deref for TextBefore {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for TextBefore {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "TextBefore({} bytes)", self.0.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Echo,
    /// `client_app` is the lower-cased file name of the host executable, e.g. "notepad.exe".
    StartSession { client_app: String },
    EndSession,
    ProcessKeyEvent(KeyEvent),
    /// A key that may begin a composition, and the text it would come after. A key without it says
    /// that the program does not tell.
    ProcessKeyEventAfter { key: KeyEvent, before: TextBefore },
    ShutdownServer,
    FocusIn { client_caps: u32 },
    FocusOut,
    UpdateInputPosition(Rect),
    StartMaintenance,
    EndMaintenance,
    CommitComposition,
    ClearComposition,
    TrayCommand(u32),
    SelectCandidateOnCurrentPage(u32),
    HighlightCandidateOnCurrentPage(u32),
    ChangePage { backward: bool },
    SetOption { name: String, value: bool },
    /// Anything that is not about a key: a word that says what is wanted, and what belongs to it, with tabs in between. The answer
    /// is in `Response::commit`, in the same way, a line for each thing. A server that does not know the word says nothing.
    Call(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub session: u32,
    pub request: Request,
}

/// What a frontend needs to redraw after one request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    /// StartSession: new session id. Key events: 1 if the key was consumed.
    pub result: u32,
    /// Text to insert into the document, if any.
    pub commit: Option<WString>,
    pub status: Option<Status>,
    /// Present while composing. The first attribute is the highlighted range and carries
    /// the caret in `range.cursor`.
    pub preedit: Option<Text>,
    pub aux: Option<Text>,
    pub cinfo: Option<CandidateInfo>,
    pub inline_preedit: bool,
    /// Sent once per session and again whenever it changes.
    pub style: Option<Box<UIStyle>>,
}

impl Message {
    pub fn encode(&self, w: &mut Writer) {
        w.clear();
        w.u32(self.session);
        match &self.request {
            Request::Echo => w.u8(0),
            Request::StartSession { client_app } => {
                w.u8(1);
                w.u32(PROTOCOL_VERSION);
                w.str(&crate::types::w(client_app));
            }
            Request::EndSession => w.u8(2),
            Request::ProcessKeyEvent(k) => {
                w.u8(3);
                w.u32(k.keycode);
                w.u32(k.mask);
            }
            Request::ProcessKeyEventAfter { key, before } => {
                w.u8(17);
                w.u32(key.keycode);
                w.u32(key.mask);
                w.str(&crate::types::w(before));
            }
            Request::ShutdownServer => w.u8(4),
            Request::FocusIn { client_caps } => {
                w.u8(5);
                w.u32(*client_caps);
            }
            Request::FocusOut => w.u8(6),
            Request::UpdateInputPosition(r) => {
                w.u8(7);
                w.i32(r.left);
                w.i32(r.top);
                w.i32(r.right);
                w.i32(r.bottom);
            }
            Request::StartMaintenance => w.u8(8),
            Request::EndMaintenance => w.u8(9),
            Request::CommitComposition => w.u8(10),
            Request::ClearComposition => w.u8(11),
            Request::TrayCommand(id) => {
                w.u8(12);
                w.u32(*id);
            }
            Request::SelectCandidateOnCurrentPage(i) => {
                w.u8(13);
                w.u32(*i);
            }
            Request::HighlightCandidateOnCurrentPage(i) => {
                w.u8(14);
                w.u32(*i);
            }
            Request::ChangePage { backward } => {
                w.u8(15);
                w.bool(*backward);
            }
            Request::SetOption { name, value } => {
                w.u8(16);
                w.str(&crate::types::w(name));
                w.bool(*value);
            }
            Request::Call(text) => {
                w.u8(18);
                w.str(&crate::types::w(text));
            }
        }
    }
    pub fn decode(buf: &[u8]) -> Option<Message> {
        let mut r = Reader::new(buf);
        let session = r.u32()?;
        let request = match r.u8()? {
            0 => Request::Echo,
            1 => {
                if r.u32()? != PROTOCOL_VERSION {
                    return None;
                }
                Request::StartSession { client_app: from_w(&r.str()?) }
            }
            2 => Request::EndSession,
            3 => Request::ProcessKeyEvent(KeyEvent { keycode: r.u32()?, mask: r.u32()? }),
            4 => Request::ShutdownServer,
            5 => Request::FocusIn { client_caps: r.u32()? },
            6 => Request::FocusOut,
            7 => Request::UpdateInputPosition(Rect {
                left: r.i32()?,
                top: r.i32()?,
                right: r.i32()?,
                bottom: r.i32()?,
            }),
            8 => Request::StartMaintenance,
            9 => Request::EndMaintenance,
            10 => Request::CommitComposition,
            11 => Request::ClearComposition,
            12 => Request::TrayCommand(r.u32()?),
            13 => Request::SelectCandidateOnCurrentPage(r.u32()?),
            14 => Request::HighlightCandidateOnCurrentPage(r.u32()?),
            15 => Request::ChangePage { backward: r.bool()? },
            16 => Request::SetOption { name: from_w(&r.str()?), value: r.bool()? },
            17 => {
                let key = KeyEvent { keycode: r.u32()?, mask: r.u32()? };
                let before = r.str().filter(|text| text.len() <= TextBefore::MAX)?;
                Request::ProcessKeyEventAfter { key, before: TextBefore::new(&before) }
            }
            18 => Request::Call(from_w(&r.str()?)),
            _ => return None,
        };
        Some(Message { session, request })
    }
}

impl Response {
    pub fn encode(&self, w: &mut Writer) {
        w.clear();
        w.u32(self.result);
        let flags = self.commit.is_some() as u8
            | (self.status.is_some() as u8) << 1
            | (self.preedit.is_some() as u8) << 2
            | (self.aux.is_some() as u8) << 3
            | (self.cinfo.is_some() as u8) << 4
            | (self.inline_preedit as u8) << 5
            | (self.style.is_some() as u8) << 6;
        w.u8(flags);
        if let Some(s) = &self.commit {
            w.str(s);
        }
        if let Some(s) = &self.status {
            w.str(&s.schema_name);
            w.str(&s.schema_id);
            w.u8(s.ascii_mode as u8
                | (s.composing as u8) << 1
                | (s.disabled as u8) << 2
                | (s.full_shape as u8) << 3
                | (s.ty as u8) << 4);
        }
        if let Some(t) = &self.preedit {
            w.text(t);
        }
        if let Some(t) = &self.aux {
            w.text(t);
        }
        if let Some(c) = &self.cinfo {
            w.i32(c.current_page);
            w.bool(c.is_last_page);
            w.i32(c.total_pages);
            w.i32(c.highlighted);
            w.texts(&c.candies);
            w.texts(&c.comments);
            w.texts(&c.labels);
        }
        if let Some(s) = &self.style {
            s.encode(w);
        }
    }
    pub fn decode(buf: &[u8]) -> Option<Response> {
        let mut r = Reader::new(buf);
        let result = r.u32()?;
        let f = r.u8()?;
        let has = |bit: u8| f & (1 << bit) != 0;
        let commit = if has(0) { Some(r.str()?) } else { None };
        let status = if has(1) {
            let schema_name = r.str()?;
            let schema_id = r.str()?;
            let b = r.u8()?;
            Some(Status {
                schema_name,
                schema_id,
                ascii_mode: b & 1 != 0,
                composing: b & 2 != 0,
                disabled: b & 4 != 0,
                full_shape: b & 8 != 0,
                ty: if b & 16 != 0 { IconType::FullShape } else { IconType::Schema },
            })
        } else {
            None
        };
        let preedit = if has(2) { Some(r.text()?) } else { None };
        let aux = if has(3) { Some(r.text()?) } else { None };
        let cinfo = if has(4) {
            Some(CandidateInfo {
                current_page: r.i32()?,
                is_last_page: r.bool()?,
                total_pages: r.i32()?,
                highlighted: r.i32()?,
                candies: r.texts()?,
                comments: r.texts()?,
                labels: r.texts()?,
            })
        } else {
            None
        };
        let style = if has(6) { Some(Box::new(UIStyle::decode(&mut r)?)) } else { None };
        Some(Response { result, commit, status, preedit, aux, cinfo, inline_preedit: has(5), style })
    }
}
