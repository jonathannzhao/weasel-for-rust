// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! 界面风格设定: color schemes, single colors, layout and fonts, with the real candidate
//! window as a live preview above the dialog. Port of UIStyleSettingsDialog.cpp.
use crate::dialog::*;
use crate::font_dialog;
use crate::style_settings::{ColorSchemeInfo, ColorSetting, StyleSettings};
use crate::text::{self, ui_lang};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use weasel_ipc::*;
use weasel_style::*;
use weasel_ui::Ui;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const COLOR_SCHEME: u16 = 1004;
pub const SELECT_FONT: u16 = 1005;
pub const COLOR_LIST: u16 = 1012;
pub const COLOR_VALUE: u16 = 1013;
pub const SET_COLOR: u16 = 1014;
pub const STYLE_LIST: u16 = 1015;
pub const STYLE_VALUE_COMBO: u16 = 1016;
pub const STYLE_VALUE_EDIT: u16 = 1017;
pub const SET_STYLE: u16 = 1018;

const SCHEME_KEY: &str = "style/color_scheme";

pub fn template(lang: UiLang) -> Template {
    let owner_drawn = LBS_OWNERDRAWFIXED | LBS_HASSTRINGS;
    Template::new(text::STYLE_CAPTION.get(lang), lang, 500, 250)
        .label(text::STYLE_PROMPT.get(lang), STATIC, [7, 7, 190, 10])
        .drop_down(COLOR_SCHEME, [7, 20, 190, 160])
        .list_box(COLOR_LIST, [7, 43, 190, 160], owner_drawn)
        .edit(COLOR_VALUE, [7, 208, 140, 12])
        .button(text::SET_COLOR.get(lang), SET_COLOR, [152, 207, 45, 14])
        .button(text::SELECT_FONT.get(lang), SELECT_FONT, [7, 230, 60, 14])
        .label(text::STYLE_SETTINGS.get(lang), STATIC, [205, 7, 110, 10])
        .list_box(STYLE_LIST, [205, 20, 285, 183], owner_drawn)
        .drop_down(STYLE_VALUE_COMBO, [205, 207, 285, 200])
        .edit(STYLE_VALUE_EDIT, [205, 208, 230, 12])
        .button(text::SET_STYLE.get(lang), SET_STYLE, [440, 207, 50, 14])
        .default_button(text::OK_MARK.get(lang), OK_BUTTON, [440, 230, 50, 14])
}

pub struct StyleDialog<'a> {
    settings: &'a RefCell<StyleSettings>,
    shell: &'a dyn Shell,
    preset: RefCell<Vec<ColorSchemeInfo>>,
    colors: RefCell<Vec<ColorSetting>>,
    /// Schemes with edited colors, marked "+" in the list.
    modified: RefCell<BTreeSet<String>>,
    /// Colors of every scheme looked at, before any edit.
    original_colors: RefCell<BTreeMap<String, Vec<ColorSetting>>>,
    original_scheme: RefCell<String>,
    /// Style values when the dialog opened; a differing value is marked "+".
    original_values: RefCell<Vec<String>>,
    values: RefCell<Vec<String>>,
    /// Everything edited so far, applied.
    style: RefCell<UIStyle>,
    label_width: Cell<i32>,
    preview: RefCell<Option<Ui>>,
    show_preview: bool,
}

pub fn show(settings: &RefCell<StyleSettings>, shell: &dyn Shell) -> isize {
    modal(None, &template(ui_lang()), &StyleDialog::new(settings, shell, true))
}

impl<'a> StyleDialog<'a> {
    pub fn new(settings: &'a RefCell<StyleSettings>, shell: &'a dyn Shell, show_preview: bool) -> Self {
        StyleDialog {
            settings,
            shell,
            preset: RefCell::default(),
            colors: RefCell::default(),
            modified: RefCell::default(),
            original_colors: RefCell::default(),
            original_scheme: RefCell::default(),
            original_values: RefCell::default(),
            values: RefCell::default(),
            style: RefCell::default(),
            label_width: Cell::new(0),
            preview: RefCell::new(None),
            show_preview,
        }
    }

    fn populate(&self, dlg: HWND) {
        let (active, preset) = {
            let s = self.settings.borrow();
            (s.active_color_scheme(), s.preset_color_schemes())
        };
        for scheme in &preset {
            send_text(dlg, COLOR_SCHEME, CB_ADDSTRING, 0, &scheme.name);
        }
        fit_drop_down(dlg, COLOR_SCHEME);
        let index = preset.iter().position(|s| s.id == active);
        *self.preset.borrow_mut() = preset;
        *self.original_scheme.borrow_mut() = active;
        if index.is_some() {
            set_combo_sel(dlg, COLOR_SCHEME, index);
            self.populate_colors(dlg);
        }
        *self.original_values.borrow_mut() = self.current_values();
        for info in STYLE_KEYS {
            send_text(dlg, STYLE_LIST, LB_ADDSTRING, 0, info.label.get(ui_lang()));
        }
        self.refresh(dlg);
        set_list_sel(dlg, STYLE_LIST, Some(0));
        self.show_style_value(dlg);
    }

    fn current_values(&self) -> Vec<String> {
        let settings = self.settings.borrow();
        STYLE_KEYS.iter().map(|info| settings.style_value(info)).collect()
    }

    fn scheme_id(&self, index: usize) -> Option<String> {
        self.preset.borrow().get(index).map(|s| s.id.clone())
    }

    fn color_label(color: &ColorSetting) -> String {
        // a star marks colors the scheme leaves to their fallback
        if color.defined { color.key.to_string() } else { format!("{} *", color.key) }
    }

    fn populate_colors(&self, dlg: HWND) {
        send(dlg, COLOR_LIST, LB_RESETCONTENT, 0, 0);
        self.colors.borrow_mut().clear();
        let Some(id) = combo_sel(dlg, COLOR_SCHEME).and_then(|i| self.scheme_id(i)) else { return };
        let colors = self.settings.borrow().color_settings(&id);
        self.original_colors.borrow_mut().entry(id).or_insert_with(|| colors.clone());
        let labels: Vec<String> = colors.iter().map(Self::color_label).collect();
        *self.colors.borrow_mut() = colors;
        for label in &labels {
            send_text(dlg, COLOR_LIST, LB_ADDSTRING, 0, label);
        }
        set_list_sel(dlg, COLOR_LIST, Some(0));
        self.show_color_value(dlg);
    }

    fn show_color_value(&self, dlg: HWND) {
        let value = list_sel(dlg, COLOR_LIST).and_then(|i| self.colors.borrow().get(i).map(|c| c.value.clone()));
        enable(dlg, SET_COLOR, value.is_some());
        set_text(dlg, COLOR_VALUE, &value.unwrap_or_default());
    }

    /// Recomputes the look and redraws everything that shows it.
    fn refresh(&self, dlg: HWND) {
        let mut style = self.settings.borrow().preview_style();
        // the real frontend announces this per session
        style.client_caps |= INLINE_PREEDIT_CAPABLE;
        *self.values.borrow_mut() = self.current_values();
        *self.style.borrow_mut() = style.clone();
        for id in [COLOR_LIST, STYLE_LIST] {
            let _ = unsafe { InvalidateRect(Some(item(dlg, id)), None, false) };
        }
        if let Some(ui) = self.preview.borrow_mut().as_mut() {
            *ui.style_mut() = style;
            let (context, status) = sample_input();
            ui.update(&context, &status);
            ui.refresh();
            // a new layout changes the size, so center it again
            ui.reposition_preview();
            ui.show();
        }
    }

    fn select_scheme(&self, dlg: HWND, id: &str) {
        self.settings.borrow_mut().select_color_scheme(id);
        self.populate_colors(dlg);
        self.refresh(dlg);
    }

    fn set_color(&self, dlg: HWND) {
        let (Some(scheme_index), Some(index)) = (combo_sel(dlg, COLOR_SCHEME), list_sel(dlg, COLOR_LIST)) else {
            return;
        };
        let Some(id) = self.scheme_id(scheme_index) else { return };
        let Some(key) = self.colors.borrow().get(index).map(|c| c.key) else { return };
        let value = get_text(dlg, COLOR_VALUE);
        if !value.is_empty() && parse_color_value(&value, ColorFormat::Abgr).is_none() {
            let lang = ui_lang();
            let (text, caption) = (text::ERR_COLOR_VALUE.get(lang), text::COLOR_SETTINGS.get(lang));
            return self.shell.message(dlg, text, caption, Icon::Warning);
        }
        let colors = {
            let mut settings = self.settings.borrow_mut();
            settings.set_color(&id, key, &value);
            settings.color_settings(&id)
        };
        let modified = self.original_colors.borrow().get(&id).is_none_or(|o| *o != colors);
        let label = colors.get(index).map(Self::color_label).unwrap_or_default();
        *self.colors.borrow_mut() = colors;
        if modified {
            self.modified.borrow_mut().insert(id);
        } else {
            self.modified.borrow_mut().remove(&id);
        }
        send(dlg, COLOR_LIST, LB_DELETESTRING, index, 0);
        send_text(dlg, COLOR_LIST, LB_INSERTSTRING, index, &label);
        set_list_sel(dlg, COLOR_LIST, Some(index));
        self.show_color_value(dlg);

        let name = self.preset.borrow().get(scheme_index).map(|s| s.name.clone()).unwrap_or_default();
        let name = if modified { format!("{name} +") } else { name };
        send(dlg, COLOR_SCHEME, CB_DELETESTRING, scheme_index, 0);
        send_text(dlg, COLOR_SCHEME, CB_INSERTSTRING, scheme_index, &name);
        set_combo_sel(dlg, COLOR_SCHEME, Some(scheme_index));
        self.refresh(dlg);
    }

    fn selected_key(dlg: HWND) -> Option<(usize, &'static StyleKeyInfo)> {
        let i = list_sel(dlg, STYLE_LIST)?;
        Some((i, STYLE_KEYS.get(i)?))
    }

    /// Shows the editor that fits the selected key.
    fn show_style_value(&self, dlg: HWND) {
        let Some((index, info)) = Self::selected_key(dlg) else {
            show_control(dlg, STYLE_VALUE_COMBO, false);
            show_control(dlg, STYLE_VALUE_EDIT, false);
            enable(dlg, SET_STYLE, false);
            return;
        };
        let current = self.values.borrow().get(index).cloned().unwrap_or_default();
        let typed = matches!(info.ty, StyleValueType::Int | StyleValueType::Str);
        show_control(dlg, STYLE_VALUE_COMBO, !typed);
        show_control(dlg, STYLE_VALUE_EDIT, typed);
        show_control(dlg, SET_STYLE, typed);
        enable(dlg, SET_STYLE, typed);
        if typed {
            set_text(dlg, STYLE_VALUE_EDIT, &current);
            return;
        }
        let (labels, selected): (Vec<String>, Option<usize>) = match info.ty {
            StyleValueType::Theme => {
                let preset = self.preset.borrow();
                let names = preset.iter().map(|s| s.name.clone()).collect();
                (names, preset.iter().position(|s| s.id == current))
            }
            StyleValueType::Enum(choices) => {
                let names = choices.iter().map(|c| c.label.get(ui_lang()).to_string()).collect();
                (names, choices.iter().position(|c| c.value == current))
            }
            _ => (vec!["true".into(), "false".into()], Some((current != "true") as usize)),
        };
        send(dlg, STYLE_VALUE_COMBO, CB_RESETCONTENT, 0, 0);
        for label in &labels {
            send_text(dlg, STYLE_VALUE_COMBO, CB_ADDSTRING, 0, label);
        }
        fit_drop_down(dlg, STYLE_VALUE_COMBO);
        // an unset dark scheme shows the first entry, as if that were chosen
        set_combo_sel(dlg, STYLE_VALUE_COMBO, Some(selected.unwrap_or(0)));
    }

    fn apply_value(&self, dlg: HWND, index: usize, info: &StyleKeyInfo, value: &str) -> bool {
        let restored = self.original_values.borrow().get(index).is_some_and(|o| o == value);
        let ok = {
            let mut settings = self.settings.borrow_mut();
            if restored {
                settings.unset_style_value(info.key);
                true
            } else {
                settings.set_style_value(info, value)
            }
        };
        if ok {
            self.refresh(dlg);
        }
        ok
    }

    fn choose_value(&self, dlg: HWND) {
        let (Some((index, info)), Some(choice)) = (Self::selected_key(dlg), combo_sel(dlg, STYLE_VALUE_COMBO)) else {
            return;
        };
        match info.ty {
            StyleValueType::Theme => {
                let Some(id) = self.scheme_id(choice) else { return };
                if info.key == SCHEME_KEY {
                    set_combo_sel(dlg, COLOR_SCHEME, Some(choice));
                    self.select_scheme(dlg, &id);
                } else {
                    // the dark scheme does not change what the preview shows
                    self.apply_value(dlg, index, info, &id);
                }
            }
            StyleValueType::Enum(choices) => {
                if let Some(c) = choices.get(choice) {
                    self.apply_value(dlg, index, info, c.value);
                }
            }
            _ => {
                self.apply_value(dlg, index, info, if choice == 0 { "true" } else { "false" });
            }
        }
    }

    fn set_typed_value(&self, dlg: HWND) {
        let Some((index, info)) = Self::selected_key(dlg) else { return };
        if !matches!(info.ty, StyleValueType::Int | StyleValueType::Str) {
            return;
        }
        let value = get_text(dlg, STYLE_VALUE_EDIT);
        if !self.apply_value(dlg, index, info, &value) {
            let lang = ui_lang();
            let (text, caption) = (text::ERR_STYLE_VALUE.get(lang), text::STYLE_SETTINGS.get(lang));
            self.shell.message(dlg, text, caption, Icon::Warning);
        }
    }

    fn select_fonts(&self, dlg: HWND) {
        let fonts = self.settings.borrow().fonts().clone();
        if let Some(fonts) = font_dialog::show(dlg, fonts) {
            self.settings.borrow_mut().set_fonts(fonts);
            self.refresh(dlg);
        }
    }

    fn accept(&self, dlg: HWND) {
        let done = self.settings.borrow_mut().apply(&self.original_colors.borrow(), &self.original_scheme.borrow());
        if done {
            end(dlg, OK_BUTTON);
        } else {
            let lang = ui_lang();
            let (text, caption) = (text::ERR_SAVE_STYLE.get(lang), text::STYLE_SETTINGS.get(lang));
            self.shell.message(dlg, text, caption, Icon::Warning);
        }
    }

    fn set_item_heights(&self, dlg: HWND) {
        for id in [COLOR_LIST, STYLE_LIST] {
            send(dlg, id, LB_SETITEMHEIGHT, 0, scale(dlg, 20) as isize);
        }
        let widest = STYLE_KEYS.iter().map(|i| text_width(item(dlg, STYLE_LIST), i.label.get(ui_lang()))).max();
        self.label_width.set(widest.unwrap_or(0).max(scale(dlg, 114)));
    }

    fn draw_row(&self, dlg: HWND, d: &DRAWITEMSTRUCT) {
        let selected = d.itemState.0 & ODS_SELECTED.0 != 0;
        let (back, fore) =
            if selected { (COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT) } else { (COLOR_WINDOW, COLOR_WINDOWTEXT) };
        let row = d.itemID as usize;
        let pad = scale(dlg, 6);
        unsafe {
            FillRect(d.hDC, &d.rcItem, GetSysColorBrush(back));
            SetBkMode(d.hDC, TRANSPARENT);
            SetTextColor(d.hDC, COLORREF(GetSysColor(fore)));
        }
        let mut left = d.rcItem;
        let mut right = d.rcItem;
        left.left += pad;
        right.right -= pad;
        if d.CtlID == STYLE_LIST as u32 {
            let Some(info) = STYLE_KEYS.get(row) else { return };
            let value = self.values.borrow().get(row).cloned().unwrap_or_default();
            let modified = self.original_values.borrow().get(row).is_some_and(|o| *o != value);
            left.right = left.left + self.label_width.get();
            right.left = left.right + pad;
            draw_text(d.hDC, info.label.get(ui_lang()), &mut left, DT_LEFT);
            let detail = format!("{}: {value}{}", info.key, if modified { " +" } else { "" });
            draw_text(d.hDC, &detail, &mut right, DT_RIGHT | DT_END_ELLIPSIS);
        } else {
            let colors = self.colors.borrow();
            let Some(color) = colors.get(row) else { return };
            let (size, pad) = (scale(dlg, 16), scale(dlg, 4));
            left.left = d.rcItem.left + pad;
            right.right = d.rcItem.right - pad;
            right.left = right.right - size;
            right.top += (right.bottom - right.top - size) / 2;
            right.bottom = right.top + size;
            left.right = right.left - pad;
            draw_text(d.hDC, &Self::color_label(color), &mut left, DT_LEFT);
            let resolved = color_field(&self.style.borrow(), color.key).copied().unwrap_or(0);
            draw_swatch(d.hDC, &right, resolved as u32, scale(dlg, 4));
        }
        if d.itemState.0 & ODS_FOCUS.0 != 0 {
            let _ = unsafe { DrawFocusRect(d.hDC, &d.rcItem) };
        }
    }
}

fn show_control(dlg: HWND, id: u16, on: bool) {
    crate::dialog::show(dlg, id, on);
}

fn text_width(control: HWND, text: &str) -> i32 {
    let text = w(text);
    let mut size = SIZE::default();
    unsafe {
        let hdc = GetDC(Some(control));
        let font = SendMessageW(control, WM_GETFONT, None, None).0;
        let old = SelectObject(hdc, HGDIOBJ(font as *mut _));
        let _ = GetTextExtentPoint32W(hdc, &text, &mut size);
        SelectObject(hdc, old);
        ReleaseDC(Some(control), hdc);
    }
    size.cx
}

fn draw_text(hdc: HDC, text: &str, rc: &mut RECT, format: DRAW_TEXT_FORMAT) {
    let mut text = w(text);
    if rc.right > rc.left && !text.is_empty() {
        unsafe { DrawTextW(hdc, &mut text, rc, format | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX) };
    }
}

/// A color over a checkerboard, so that transparency shows.
fn draw_swatch(hdc: HDC, rc: &RECT, abgr: u32, cell: i32) {
    let alpha = abgr >> 24;
    let blend = |base: u32| -> COLORREF {
        let mix = |shift: u32| (((abgr >> shift & 0xff) * alpha + base * (255 - alpha)) / 255) << shift;
        COLORREF(mix(0) | mix(8) | mix(16))
    };
    unsafe {
        let brushes = [CreateSolidBrush(blend(255)), CreateSolidBrush(blend(198))];
        let cell = cell.max(1);
        for (row, y) in (rc.top..rc.bottom).step_by(cell as usize).enumerate() {
            for (col, x) in (rc.left..rc.right).step_by(cell as usize).enumerate() {
                let part = RECT { left: x, top: y, right: (x + cell).min(rc.right), bottom: (y + cell).min(rc.bottom) };
                FillRect(hdc, &part, brushes[(row + col) % 2]);
            }
        }
        for b in brushes {
            let _ = DeleteObject(b.into());
        }
        FrameRect(hdc, rc, HBRUSH(GetStockObject(BLACK_BRUSH).0));
    }
}

/// What the preview pretends the user is typing.
pub fn sample_input() -> (Context, Status) {
    let texts = |v: [&str; 5]| v.map(|s| Text::new(w(s))).to_vec();
    let range = TextRange { start: 3, end: 9, cursor: 9 };
    let context = Context {
        preedit: Text {
            str: w("小狼毫pei se\u{2038}"),
            attributes: vec![TextAttribute { range, ty: TextAttributeType::Highlighted }],
        },
        aux: Text::default(),
        cinfo: CandidateInfo {
            current_page: 0,
            total_pages: 2,
            is_last_page: false,
            highlighted: 0,
            labels: texts(["1", "2", "3", "4", "5"]),
            candies: texts(["配色", "陪", "配", "賠", "培"]),
            comments: texts(["pei se", "pei", "pei", "pei", "pei"]),
        },
    };
    let status =
        Status { composing: true, schema_name: w("朙月拼音"), schema_id: w("luna_pinyin"), ..Default::default() };
    (context, status)
}

impl Dialog for StyleDialog<'_> {
    fn init(&self, dlg: HWND) {
        self.set_item_heights(dlg);
        if self.show_preview {
            let mut ui = Ui::new(false);
            let mut style = self.settings.borrow().preview_style();
            style.client_caps |= INLINE_PREEDIT_CAPABLE;
            *ui.style_mut() = style;
            if ui.create(dlg, true) {
                *self.preview.borrow_mut() = Some(ui);
            }
        }
        self.populate(dlg);
    }

    fn command(&self, dlg: HWND, id: u16, code: u32) {
        match (id, code) {
            (OK_BUTTON, _) => self.accept(dlg),
            (SELECT_FONT, _) => self.select_fonts(dlg),
            (COLOR_SCHEME, CBN_SELCHANGE) => {
                if let Some(id) = combo_sel(dlg, COLOR_SCHEME).and_then(|i| self.scheme_id(i)) {
                    self.select_scheme(dlg, &id);
                }
            }
            (COLOR_LIST, LBN_SELCHANGE) => self.show_color_value(dlg),
            (SET_COLOR, BN_CLICKED) => self.set_color(dlg),
            (STYLE_LIST, LBN_SELCHANGE) => self.show_style_value(dlg),
            (STYLE_VALUE_COMBO, CBN_SELCHANGE) => self.choose_value(dlg),
            (SET_STYLE, BN_CLICKED) => self.set_typed_value(dlg),
            _ => {}
        }
    }

    fn message(&self, dlg: HWND, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<isize> {
        match msg {
            WM_DRAWITEM => {
                let d = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
                self.draw_row(dlg, d);
                Some(1)
            }
            WM_WINDOWPOSCHANGED => {
                // the preview follows the dialog
                if let Ok(mut preview) = self.preview.try_borrow_mut()
                    && let Some(ui) = preview.as_mut()
                {
                    ui.reposition_preview();
                }
                None
            }
            WM_RESCALED => {
                self.set_item_heights(dlg);
                Some(0)
            }
            WM_CLOSE => {
                end(dlg, CANCEL_BUTTON);
                Some(0)
            }
            WM_DESTROY => {
                if let Some(mut ui) = self.preview.take() {
                    ui.destroy(true);
                }
                None
            }
            _ => None,
        }
    }
}
