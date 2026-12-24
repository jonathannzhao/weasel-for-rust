// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! 字体设置: fonts for candidates, labels and comments. Port of FontSettingDialog.cpp.
use crate::dialog::*;
use crate::font_face::{self, Attribute, STYLES, WEIGHTS};
use crate::font_preview::{FontPreview, family_names};
use crate::style_settings::{Fonts, TEXT_FONT};
use crate::text::{self, ui_lang};
use std::cell::{Cell, RefCell};
use weasel_style::UiLang;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const FONT_PICKER: u16 = 2000;
pub const RANGE_ENABLED: u16 = 2001;
pub const RANGE_START: u16 = 2002;
pub const RANGE_END: u16 = 2003;
pub const ADD_FONT: u16 = 2004;
pub const FACE_NAME: u16 = 2005;
pub const FONT_FACE: u16 = 2006;
pub const FONT_STYLE: u16 = 2007;
pub const FONT_WEIGHT: u16 = 2008;
pub const PREVIEW_TEXT: u16 = 2009;
pub const FONT_POINT: u16 = 2010;
pub const PREVIEW: u16 = 2011;

/// In the order of `Fonts`.
const FACE_NAMES: [&str; 3] = ["label_font_face", "font_face", "comment_font_face"];
const FIRST_CODE_POINT: &str = "0";
const LAST_CODE_POINT: &str = "10ffff";
const SAMPLE: &str = "Weasel Powered by Rime 聰明的輸入法懂我心意🎉🎉🎉";

pub fn template(lang: UiLang) -> Template {
    Template::new(text::FONT_CAPTION.get(lang), lang, 424, 250)
        .label(text::FONT_NAME.get(lang), STATIC, [12, 17, 60, 10])
        .drop_down(FONT_PICKER, [76, 15, 87, 200])
        .check_box(text::FONT_RANGE.get(lang), RANGE_ENABLED, [171, 17, 66, 10])
        .disabled_edit(RANGE_START, [240, 16, 50, 12])
        .label("~", STATIC, [295, 17, 6, 10])
        .disabled_edit(RANGE_END, [306, 16, 50, 12])
        .button(text::FONT_APPEND.get(lang), ADD_FONT, [361, 15, 51, 14])
        .drop_down(FACE_NAME, [12, 35, 60, 100])
        .edit(FONT_FACE, [76, 36, 225, 12])
        .drop_down(FONT_STYLE, [306, 35, 50, 100])
        .drop_down(FONT_WEIGHT, [361, 35, 51, 200])
        .label(text::FONT_PREVIEW.get(lang), STATIC, [12, 59, 60, 10])
        .edit(PREVIEW_TEXT, [76, 57, 280, 12])
        .drop_down(FONT_POINT, [361, 56, 51, 200])
        .canvas(PREVIEW, [12, 80, 400, 140])
        .default_button(text::CONFIRM.get(lang), OK_BUTTON, [306, 229, 50, 14])
        .button(text::CANCEL.get(lang), CANCEL_BUTTON, [361, 229, 51, 14])
}

pub struct FontDialog {
    pub fonts: RefCell<Fonts>,
    /// Which of the three is being edited.
    current: Cell<usize>,
    preview: Option<FontPreview>,
    /// Filling the controls reports changes, too; they mean nothing before all are filled.
    ready: Cell<bool>,
}

/// `None` when cancelled.
pub fn show(owner: HWND, fonts: Fonts) -> Option<Fonts> {
    let dialog = FontDialog::new(fonts);
    let accepted = modal(Some(owner), &template(ui_lang()), &dialog) == OK_BUTTON as isize;
    accepted.then(|| dialog.fonts.into_inner())
}

impl FontDialog {
    pub fn new(fonts: Fonts) -> FontDialog {
        FontDialog {
            fonts: RefCell::new(fonts),
            current: Cell::new(TEXT_FONT),
            preview: FontPreview::new().ok(),
            ready: Cell::new(false),
        }
    }

    /// Takes the edited font over and redraws the sample.
    fn update(&self, dlg: HWND) {
        if !self.ready.get() {
            return;
        }
        let face = font_face::tidy(&get_text(dlg, FONT_FACE));
        let point = combo_sel(dlg, FONT_POINT).map(|i| i as i32);
        let i = self.current.get();
        {
            let mut fonts = self.fonts.borrow_mut();
            fonts.face[i] = face;
            // sizes beyond the end of the list stay as they were
            if let Some(point) = point {
                fonts.point[i] = point;
            }
        }
        let _ = unsafe { InvalidateRect(Some(item(dlg, PREVIEW)), None, false) };
    }

    /// Shows the font chosen in the first list.
    fn show_font(&self, dlg: HWND) {
        let (face, point) = {
            let fonts = self.fonts.borrow();
            (fonts.face[self.current.get()].clone(), fonts.point[self.current.get()])
        };
        set_combo_sel(dlg, FONT_POINT, usize::try_from(point).ok());
        let style = font_face::attribute(&face, Attribute::Style);
        set_combo_sel(dlg, FONT_STYLE, STYLES.iter().position(|s| s.0 == style));
        let weight = font_face::attribute(&face, Attribute::Weight);
        set_combo_sel(dlg, FONT_WEIGHT, WEIGHTS.iter().position(|w| w.0 == weight));
        set_text(dlg, FONT_FACE, &face); // this reports a change, which updates the preview
    }

    fn add_font(&self, dlg: HWND) {
        let Some(name) = combo_sel(dlg, FONT_PICKER).and_then(|i| combo_text(dlg, FONT_PICKER, i)) else { return };
        let (start, end) = (get_text(dlg, RANGE_START), get_text(dlg, RANGE_END));
        let range = checked(dlg, RANGE_ENABLED).then_some((start.as_str(), end.as_str()));
        let face = font_face::append_font(&get_text(dlg, FONT_FACE), &name, range);
        set_text(dlg, FONT_FACE, &face);
        self.reset_range(dlg);
    }

    fn reset_range(&self, dlg: HWND) {
        set_checked(dlg, RANGE_ENABLED, false);
        set_text(dlg, RANGE_START, FIRST_CODE_POINT);
        set_text(dlg, RANGE_END, LAST_CODE_POINT);
        self.enable_range(dlg);
    }
    fn enable_range(&self, dlg: HWND) {
        let on = checked(dlg, RANGE_ENABLED);
        enable(dlg, RANGE_START, on);
        enable(dlg, RANGE_END, on);
    }

    /// Anything that is no hexadecimal number falls back to the full range at once, even
    /// while typing.
    fn check_range(&self, dlg: HWND, id: u16, default: &str) {
        let text = get_text(dlg, id);
        if text.is_empty() || !text.chars().take(9).all(|c| c.is_ascii_hexdigit()) {
            set_text(dlg, id, default);
        }
    }

    fn change_attribute(&self, dlg: HWND, attr: Attribute) {
        let word = match attr {
            Attribute::Style => combo_sel(dlg, FONT_STYLE).and_then(|i| STYLES.get(i)).map(|s| s.0),
            Attribute::Weight => combo_sel(dlg, FONT_WEIGHT).and_then(|i| WEIGHTS.get(i)).map(|w| w.0),
        };
        if let Some(word) = word {
            let face = font_face::with_attribute(&get_text(dlg, FONT_FACE), attr, word);
            set_text(dlg, FONT_FACE, &face);
        }
    }

    fn draw(&self, dlg: HWND, d: &DRAWITEMSTRUCT) {
        let Some(preview) = &self.preview else { return };
        let (face, point) = {
            let fonts = self.fonts.borrow();
            (fonts.face[self.current.get()].clone(), fonts.point[self.current.get()])
        };
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(dlg) }.max(96);
        let _ = preview.draw(d.hDC, &d.rcItem, dpi, &face, point, &get_text(dlg, PREVIEW_TEXT));
    }
}

impl Dialog for FontDialog {
    fn init(&self, dlg: HWND) {
        for name in family_names().unwrap_or_default() {
            send_text(dlg, FONT_PICKER, CB_ADDSTRING, 0, &name);
        }
        set_combo_sel(dlg, FONT_PICKER, Some(0));
        for name in FACE_NAMES {
            send_text(dlg, FACE_NAME, CB_ADDSTRING, 0, name);
        }
        set_combo_sel(dlg, FACE_NAME, Some(TEXT_FONT));
        for point in 0..100 {
            send_text(dlg, FONT_POINT, CB_ADDSTRING, 0, &point.to_string());
        }
        for (name, _) in STYLES {
            send_text(dlg, FONT_STYLE, CB_ADDSTRING, 0, name);
        }
        for (name, _) in WEIGHTS {
            send_text(dlg, FONT_WEIGHT, CB_ADDSTRING, 0, name);
        }
        for id in [FONT_PICKER, FACE_NAME, FONT_POINT, FONT_STYLE, FONT_WEIGHT] {
            fit_drop_down(dlg, id);
        }
        set_text(dlg, PREVIEW_TEXT, SAMPLE);
        self.reset_range(dlg);
        self.ready.set(true);
        self.show_font(dlg);
    }

    fn command(&self, dlg: HWND, id: u16, code: u32) {
        match (id, code) {
            (OK_BUTTON | CANCEL_BUTTON, _) => end(dlg, id),
            (ADD_FONT, _) => self.add_font(dlg),
            (RANGE_ENABLED, BN_CLICKED) => self.enable_range(dlg),
            (FACE_NAME, CBN_SELCHANGE) => {
                if let Some(i) = combo_sel(dlg, FACE_NAME).filter(|i| *i < FACE_NAMES.len()) {
                    self.current.set(i);
                    self.show_font(dlg);
                }
            }
            (FONT_POINT, CBN_SELCHANGE) | (FONT_FACE | PREVIEW_TEXT, EN_CHANGE) => self.update(dlg),
            (RANGE_START, _) => self.check_range(dlg, id, FIRST_CODE_POINT),
            (RANGE_END, _) => self.check_range(dlg, id, LAST_CODE_POINT),
            (FONT_STYLE, CBN_SELCHANGE) => self.change_attribute(dlg, Attribute::Style),
            (FONT_WEIGHT, CBN_SELCHANGE) => self.change_attribute(dlg, Attribute::Weight),
            (FONT_PICKER, CBN_SELCHANGE) => self.reset_range(dlg),
            _ => {}
        }
    }

    fn message(&self, dlg: HWND, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<isize> {
        match msg {
            WM_DRAWITEM => {
                self.draw(dlg, unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) });
                Some(1)
            }
            WM_CLOSE => {
                end(dlg, CANCEL_BUTTON);
                Some(0)
            }
            _ => None,
        }
    }
}
