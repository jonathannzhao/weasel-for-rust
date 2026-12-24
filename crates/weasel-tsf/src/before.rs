// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The text before the caret, from which the engine guesses what comes next. The original does
//! not have this.
//!
//! It is read once per composition, while the key that may begin one waits. Reading it is the
//! program's work, so nobody knows how long that takes. A program that cannot do it, or not
//! quickly, is asked less and less often, but always once after the focus has changed: the place may
//! be a secret one now.
//!
//! The text is private. It goes to the server and nowhere else, and it is not even read where the
//! program says that it is a secret. The server is told so, and learns nothing from what is typed there.
use crate::composition::get_selection;
use crate::key::mask;
use crate::service::Service;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{Duration, Instant};
use weasel_ipc::{KeyEvent, TextBefore};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// How long a document is left alone after it could not tell its text, doubled each time in a row if
/// it has failed or taken too long. That may be over in a moment, so the first pause is short.
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(128);
/// Documents to remember. A thread rarely has more than a few.
const MOST: usize = 16;

/// Stands for a picture or the like within the text.
const OBJECT: u16 = TF_CHAR_EMBEDDED as u16;

/// What came of asking a document.
enum Found {
    Text(TextBefore),
    Secret,
    /// Windows helps programs that know nothing of text services with a document that holds only
    /// what is being composed. Empty, it says nothing about the text on the screen. But there are
    /// programs with real documents that call them transitory as well, and theirs are empty after
    /// every message sent in a chat, so this is not held against them.
    Nothing,
}

/// How a document has done.
#[derive(Clone, Copy)]
enum Verdict {
    Fine,
    Empty,
    /// No answer, or a slow one.
    Bad,
}

/// Documents not to be asked for the time being, and those that are secrets.
#[derive(Default)]
pub struct Pauses(RefCell<Vec<Pause>>);
#[derive(Clone, Copy)]
struct Pause {
    /// Tells contexts apart, nothing else: the context may be gone.
    context: *mut c_void,
    until: Instant,
    length: Duration,
    /// What it said the last time that it said anything.
    secret: bool,
}
impl Pauses {
    fn is_over(&self, context: *mut c_void, now: Instant) -> bool {
        !self.0.borrow().iter().any(|p| p.context == context && now < p.until)
    }
    fn is_secret(&self, context: *mut c_void) -> bool {
        self.0.borrow().iter().any(|p| p.context == context && p.secret)
    }
    /// The document has been asked, up to now. `secret`: whether it is one, if there was an answer.
    fn note(&self, context: *mut c_void, verdict: Verdict, secret: Option<bool>, now: Instant) {
        let mut all = self.0.borrow_mut();
        let last = all.iter().position(|p| p.context == context).map(|i| all.remove(i));
        let secret = secret.unwrap_or(last.is_some_and(|p| p.secret));
        let length = match (verdict, last) {
            (Verdict::Fine, _) if !secret => return,
            (Verdict::Fine, _) => Duration::ZERO,
            (Verdict::Bad, Some(p)) => (p.length * 2).clamp(FIRST_PAUSE, LONGEST_PAUSE),
            _ => FIRST_PAUSE,
        };
        if all.len() == MOST {
            all.remove(0);
        }
        all.push(Pause { context, until: now + length, length, secret });
    }
    /// The focus has changed. Even in the same document another place may have it now: browsers have one document for all
    /// their windows, the private ones too. A pause would hide that.
    pub(crate) fn look_again(&self) {
        let now = Instant::now();
        self.0.borrow_mut().iter_mut().for_each(|p| p.until = p.until.min(now));
    }
    /// The context is about to go, and its address may be given to another one.
    pub(crate) fn forget(&self, context: &ITfContext) {
        self.0.borrow_mut().retain(|p| p.context != context.as_raw());
    }
}

impl Service {
    /// The text a word would come after that begins with this key. `None`: the key begins none, or
    /// the program does not tell.
    pub(crate) fn text_before(&self, context: &ITfContext, key: KeyEvent) -> Option<TextBefore> {
        if !self.may_begin(key) {
            return None;
        }
        let now = Instant::now();
        let text = if self.pauses.is_over(context.as_raw(), now) { self.read_text(context, now) } else { None };
        // without an answer, what it said before still holds
        text.or_else(|| self.pauses.is_secret(context.as_raw()).then(TextBefore::secret))
    }

    /// Which keys begin a composition is up to the schema, so all that print something count.
    fn may_begin(&self, key: KeyEvent) -> bool {
        let status = self.status.borrow();
        (0x21..0x7f).contains(&key.keycode)
            && key.mask & (mask::RELEASE | mask::CONTROL | mask::ALT) == 0
            && !status.composing
            && !status.ascii_mode
            // Otherwise the program is behind: the last word is not in its document yet, and what
            // was typed for it still is.
            && !self.has_composition()
            && !self.link.has_commit()
    }

    fn read_text(&self, context: &ITfContext, begin: Instant) -> Option<TextBefore> {
        let found = Rc::new(Cell::new(None));
        let (doc, result) = (context.clone(), found.clone());
        let asked = self.request_edit(context, TF_ES_SYNC | TF_ES_READ, move |_, ec| result.set(read(&doc, ec).ok()));
        let found = asked.ok().and_then(|_| found.take());
        let end = Instant::now();
        let quick = end - begin <= self.env.patience();
        let verdict = match &found {
            Some(Found::Nothing) if quick => Verdict::Empty,
            Some(_) if quick => Verdict::Fine,
            _ => Verdict::Bad,
        };
        let secret = found.as_ref().map(|f| matches!(f, Found::Secret));
        self.pauses.note(context.as_raw(), verdict, secret, end);
        match found {
            Some(Found::Text(text)) => Some(text),
            Some(Found::Secret) => Some(TextBefore::secret()),
            _ => None,
        }
    }
}

fn read(context: &ITfContext, ec: u32) -> Result<Found> {
    unsafe {
        let selection = get_selection(context, ec)?;
        if is_secret(context, ec, &selection) {
            return Ok(Found::Secret);
        }
        let range = selection.Clone()?;
        let mut moved = 0;
        range.ShiftStart(ec, -(TextBefore::MAX as i32), &mut moved, std::ptr::null())?;
        range.ShiftEndToRange(ec, &selection, TF_ANCHOR_START)?;
        // room for more than was asked for: if that is used up, the end is missing
        let mut buffer = [0; 2 * TextBefore::MAX];
        let mut n = 0;
        range.GetText(ec, 0, &mut buffer, &mut n)?;
        let text = buffer[..buffer.len() - 1].get(..n as usize).ok_or(Error::from(E_UNEXPECTED))?;
        if text.is_empty() && context.GetStatus()?.dwStaticFlags & TS_SS_TRANSITORY != 0 {
            return Ok(Found::Nothing);
        }
        Ok(Found::Text(TextBefore::new(after_last_object(text))))
    }
}

fn after_last_object(text: &[u16]) -> &[u16] {
    text.rsplit(|c| *c == OBJECT).next().unwrap_or_default()
}

/// Does the program say that this is a password or something else nobody should know? Most say
/// nothing about their text, and their password boxes switch the keyboard off.
unsafe fn is_secret(context: &ITfContext, ec: u32, at: &ITfRange) -> bool {
    unsafe {
        let scope = context
            .GetAppProperty(&GUID_PROP_INPUTSCOPE)
            .and_then(|p| p.GetValue(ec, at))
            .and_then(|v| IUnknown::try_from(&v)?.cast::<ITfInputScope>());
        let Ok(scope) = scope else { return false };
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        if scope.GetInputScopes(&mut list, &mut n).is_err() {
            return true; // there is something to know about this text, but not what
        }
        if list.is_null() {
            return false;
        }
        let secret = std::slice::from_raw_parts(list, n as usize).iter().any(|s| SECRETS.contains(s));
        CoTaskMemFree(Some(list.cast()));
        secret
    }
}
const SECRETS: [InputScope; 6] =
    [IS_PASSWORD, IS_NUMERIC_PASSWORD, IS_NUMERIC_PIN, IS_ALPHANUMERIC_PIN, IS_ALPHANUMERIC_PIN_SET, IS_PRIVATE];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_from_before_a_picture() {
        let after = |s: &str| String::from_utf16(after_last_object(&s.encode_utf16().collect::<Vec<_>>())).unwrap();
        assert_eq!(after("今天天气"), "今天天气");
        assert_eq!(after("图\u{fffc}今天\u{fffc}天气"), "天气");
        assert_eq!(after("图\u{fffc}"), "");
        assert_eq!(after(""), "");
    }

    #[test]
    fn pauses_grow_until_the_program_is_quick_again() {
        let pauses = Pauses::default();
        let (a, b) = (0x1000 as *mut c_void, 0x2000 as *mut c_void);
        let seconds = Duration::from_secs;
        let mut now = Instant::now();
        assert!(pauses.is_over(a, now));
        for length in [2, 4, 8, 16, 32, 64, 128, 128, 128] {
            pauses.note(a, Verdict::Bad, None, now);
            assert!(!pauses.is_over(a, now) && pauses.is_over(b, now), "every document for itself");
            assert!(!pauses.is_over(a, now + seconds(length) - Duration::from_millis(1)));
            now += seconds(length);
            assert!(pauses.is_over(a, now), "after {length} s");
        }
        pauses.note(a, Verdict::Fine, Some(false), now);
        assert!(pauses.is_over(a, now));
        pauses.note(a, Verdict::Bad, None, now);
        assert!(pauses.is_over(a, now + FIRST_PAUSE), "it begins again with a short one");
        // an empty text is nobody's fault, however often it happens
        for _ in 0..5 {
            pauses.note(b, Verdict::Empty, Some(false), now);
            assert!(!pauses.is_over(b, now) && pauses.is_over(b, now + FIRST_PAUSE));
        }
        // however many documents a program opens
        (1..1000).for_each(|i| pauses.note((i * 16) as *mut c_void, Verdict::Bad, None, now));
        assert_eq!(pauses.0.borrow().len(), MOST);
        assert!(!pauses.is_over((999 * 16) as *mut c_void, now));
    }

    #[test]
    fn a_secret_stays_one_until_the_document_says_otherwise() {
        let pauses = Pauses::default();
        let (a, now) = (0x1000 as *mut c_void, Instant::now());
        assert!(!pauses.is_secret(a));
        pauses.note(a, Verdict::Fine, Some(true), now);
        assert!(pauses.is_secret(a) && pauses.is_over(a, now), "a quick one is asked every time");
        pauses.note(a, Verdict::Bad, None, now);
        assert!(pauses.is_secret(a) && !pauses.is_over(a, now) && pauses.is_over(a, now + FIRST_PAUSE), "no answer changes nothing");
        pauses.look_again();
        assert!(pauses.is_secret(a) && pauses.is_over(a, Instant::now()));
        pauses.note(a, Verdict::Bad, Some(false), now);
        assert!(!pauses.is_secret(a));
        assert!(!pauses.is_over(a, now + FIRST_PAUSE) && pauses.is_over(a, now + 2 * FIRST_PAUSE), "the pauses go on growing");
    }
}
