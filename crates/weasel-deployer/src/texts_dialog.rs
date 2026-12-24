// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! 从文章里学: which texts of the user the engine learns from. The original does not have this.
//!
//! The texts are copies in a folder of the user, so the engine does not depend on where he keeps them. To take one away is
//! to forget it.
use crate::dialog::*;
use crate::text::{self, ui_lang};
use rime_levers::Learned;
use std::path::{Path, PathBuf};
use weasel_style::{Label, UiLang};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const TEXT_LIST: u16 = 1020;
pub const ADD: u16 = 1021;
pub const FORGET: u16 = 1022;
pub const STATE: u16 = 1023;

pub fn template(lang: UiLang) -> Template {
    let (cx, cy) = if lang == UiLang::English { (360, 200) } else { (316, 205) };
    let (left, right) = (cx / 2 - 16, cx / 2 + 4);
    let wide = cx - right - 7;
    Template::new(text::TEXTS_CAPTION.get(lang), lang, cx, cy)
        .label(text::TEXTS_LIST.get(lang), STATIC, [7, 7, left, 10])
        .list_box(TEXT_LIST, [7, 20, left, cy - 27], 0)
        .label(text::TEXTS_HELP.get(lang), STATIC, [right, 20, wide, cy - 116])
        .button(text::TEXTS_ADD.get(lang), ADD, [right, cy - 92, wide / 2 - 3, 14])
        .button(text::TEXTS_FORGET.get(lang), FORGET, [right + wide / 2 + 3, cy - 92, wide / 2 - 3, 14])
        .label(" ", STATE, [right, cy - 70, wide, 63])
}

/// The folder with the texts, and who learns them.
pub trait Texts {
    fn folder(&self) -> &Path;
    /// `None` on failure.
    fn learn(&self) -> Option<Learned>;
}

/// The names of the texts, in order.
pub fn names(folder: &Path) -> Vec<String> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    let mut names: Vec<String> =
        files.filter(|f| rime_levers::is_plain_text(f)).filter_map(|f| Some(f.file_name()?.to_string_lossy().into_owned())).collect();
    names.sort();
    names
}
/// Puts a copy into the folder. A text of the same name is replaced: that is how a new version of it is learned.
pub fn add(folder: &Path, file: &Path) -> Result<(), Label> {
    let bytes = std::fs::read(file).map_err(|_| text::TEXTS_UNREADABLE)?;
    rime_levers::read_text(&bytes).ok_or(text::TEXTS_NOT_PLAIN)?;
    let mut name = file.file_name().ok_or(text::TEXTS_UNREADABLE)?.to_os_string();
    if !rime_levers::is_plain_text(file) {
        name.push(".txt");
    }
    // not a copy with the time and the attributes of the original: the latest one that was added counts most
    std::fs::create_dir_all(folder).and_then(|_| std::fs::write(folder.join(name), bytes)).map_err(|_| text::TEXTS_NOT_WRITTEN)
}
/// What has been learned, in one or two sentences.
pub fn report(l: &Learned, lang: UiLang) -> String {
    if l.texts == 0 {
        return text::TEXTS_NONE.get(lang).to_string();
    }
    let numbers = [l.texts, l.characters, l.words, l.terms];
    let mut out = numbers.iter().fold(text::TEXTS_LEARNED.get(lang).to_string(), |s, n| s.replacen("{}", &n.to_string(), 1));
    let (comma, stop) = if lang == UiLang::English { (", ", ".") } else { ("、", "。") };
    if !l.examples.is_empty() {
        out += &text::TEXTS_EXAMPLES.get(lang).replace("{}", &l.examples.join(comma));
    }
    out += stop;
    if l.left_out > 0 {
        out += &text::TEXTS_LEFT_OUT.get(lang).replace("{}", &l.left_out.to_string());
    }
    out
}

pub struct TextsDialog<'a> {
    texts: &'a dyn Texts,
    shell: &'a dyn Shell,
}

pub fn show(texts: &dyn Texts, shell: &dyn Shell) -> isize {
    modal(None, &template(ui_lang()), &TextsDialog::new(texts, shell))
}

impl<'a> TextsDialog<'a> {
    pub fn new(texts: &'a dyn Texts, shell: &'a dyn Shell) -> Self {
        TextsDialog { texts, shell }
    }
    fn list(&self, dlg: HWND) {
        send(dlg, TEXT_LIST, LB_RESETCONTENT, 0, 0);
        for n in names(self.texts.folder()) {
            send_text(dlg, TEXT_LIST, LB_ADDSTRING, 0, &n);
        }
        set_list_sel(dlg, TEXT_LIST, None);
        enable(dlg, FORGET, false);
    }
    fn say(&self, dlg: HWND, text: &str) {
        set_text(dlg, STATE, text);
        // it may take a while until the messages are looked at again
        redraw(dlg, STATE);
    }
    fn learn(&self, dlg: HWND) {
        let lang = ui_lang();
        self.list(dlg);
        self.say(dlg, text::TEXTS_LEARNING.get(lang));
        for id in [ADD, FORGET] {
            enable(dlg, id, false);
        }
        let done = waiting(|| self.texts.learn());
        enable(dlg, ADD, true);
        self.say(dlg, &done.map_or_else(|| text::TEXTS_FAILED.get(lang).to_string(), |l| report(&l, lang)));
    }
    fn add(&self, dlg: HWND) {
        let lang = ui_lang();
        let endings = rime_levers::PLAIN_TEXTS.map(|e| format!("*.{e}")).join(";");
        let filters = [(format!("{} ({endings})", text::TXT_FILES.get(lang)), endings.as_str()), (text::ALL_FILES.get(lang).to_string(), "*.*")];
        let files = self.shell.open_files(dlg, text::TEXTS_ADD.get(lang), &filters);
        let mut added = false;
        for f in &files {
            match add(self.texts.folder(), f) {
                Ok(()) => added = true,
                Err(why) => {
                    let name = f.file_name().unwrap_or_default().to_string_lossy();
                    self.shell.message(dlg, &format!("{name}\n\n{}", why.get(lang)), text::SAD.get(lang), Icon::Information);
                }
            }
        }
        if added {
            self.learn(dlg);
        }
    }
    fn forget(&self, dlg: HWND) {
        let Some(name) = list_sel(dlg, TEXT_LIST).and_then(|i| list_text(dlg, TEXT_LIST, i)) else { return };
        if self.shell.recycle(&self.texts.folder().join(name)) {
            self.learn(dlg);
        } else {
            self.shell.message(dlg, text::ERR_UNKNOWN.get(ui_lang()), text::SAD.get(ui_lang()), Icon::Error);
        }
    }
}

impl Dialog for TextsDialog<'_> {
    fn init(&self, dlg: HWND) {
        self.list(dlg);
    }
    fn command(&self, dlg: HWND, id: u16, code: u32) {
        match id {
            TEXT_LIST if code == LBN_SELCHANGE => enable(dlg, FORGET, list_sel(dlg, TEXT_LIST).is_some()),
            ADD => self.add(dlg),
            FORGET => self.forget(dlg),
            _ => {}
        }
    }
    fn message(&self, dlg: HWND, msg: u32, _: WPARAM, _: LPARAM) -> Option<isize> {
        if msg == WM_CLOSE {
            end(dlg, CANCEL_BUTTON);
            return Some(0);
        }
        None
    }
}

/// Files that are given on the command line, by the folder and the names they have there.
pub fn add_all(folder: &Path, files: &[String]) -> Result<(), String> {
    for f in files {
        let f = PathBuf::from(f);
        add(folder, &f).map_err(|why| format!("{}: {}", f.display(), why.get(ui_lang())))?;
    }
    Ok(())
}
