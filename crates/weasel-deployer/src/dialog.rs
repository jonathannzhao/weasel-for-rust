// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A thin layer over the Win32 dialog manager: templates are built in memory, so the texts
//! can live next to the code, and one trait receives the messages.
//!
//! Positions are dialog units. The dialog manager turns them into pixels for the monitor the
//! dialog opens on, and in a per-monitor-v2 process rescales everything when it moves.
use std::cell::Cell;
use weasel_style::UiLang;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const OK_BUTTON: u16 = 1;
pub const CANCEL_BUTTON: u16 = 2;
/// Labels nobody needs to address.
pub const STATIC: u16 = 0xffff;
/// Posted to a dialog after Windows has rescaled it for another monitor.
pub const WM_RESCALED: u32 = WM_APP + 1;

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_GROUP: u32 = 0x0002_0000;
const WS_TABSTOP: u32 = 0x0001_0000;

#[derive(Clone)]
enum Class {
    Button,
    Edit,
    Static,
    ListBox,
    ComboBox,
    Named(&'static str),
}

struct Item {
    class: Class,
    text: String,
    id: u16,
    rect: [i16; 4],
    style: u32,
    ex_style: u32,
}

/// Position and size in dialog units.
pub type Rc = [i16; 4];

pub struct Template {
    title: String,
    font: &'static str,
    size: [i16; 2],
    items: Vec<Item>,
}

impl Template {
    pub fn new(title: &str, lang: UiLang, cx: i16, cy: i16) -> Self {
        // The shell's own font of each language; the "MS Shell Dlg" of the original has no
        // Chinese glyphs and falls back to a bitmap font on some systems.
        let font = match lang {
            UiLang::Hans => "Microsoft YaHei UI",
            UiLang::Hant => "Microsoft JhengHei UI",
            UiLang::English => "Segoe UI",
        };
        Template { title: title.to_string(), font, size: [cx, cy], items: Vec::new() }
    }
    fn add(mut self, class: Class, text: &str, id: u16, rect: Rc, style: u32) -> Self {
        let style = style | WS_CHILD | WS_VISIBLE;
        let ex_style = match class {
            // the sunken edge themed edit boxes and lists are drawn with
            Class::Edit | Class::ListBox => WS_EX_CLIENTEDGE.0,
            _ => 0,
        };
        self.items.push(Item { class, text: text.to_string(), id, rect, style, ex_style });
        self
    }
    pub fn label(self, text: &str, id: u16, rect: Rc) -> Self {
        if text.is_empty() {
            return self;
        }
        const SS_NOPREFIX: u32 = 0x80;
        self.add(Class::Static, text, id, rect, SS_NOPREFIX | WS_GROUP)
    }
    pub fn canvas(self, id: u16, rect: Rc) -> Self {
        const SS_OWNERDRAW: u32 = 0x0d;
        self.add(Class::Static, "", id, rect, SS_OWNERDRAW)
    }
    pub fn button(self, text: &str, id: u16, rect: Rc) -> Self {
        self.add(Class::Button, text, id, rect, WS_TABSTOP)
    }
    pub fn default_button(self, text: &str, id: u16, rect: Rc) -> Self {
        self.add(Class::Button, text, id, rect, BS_DEFPUSHBUTTON as u32 | WS_TABSTOP)
    }
    pub fn check_box(self, text: &str, id: u16, rect: Rc) -> Self {
        self.add(Class::Button, text, id, rect, BS_AUTOCHECKBOX as u32 | WS_TABSTOP)
    }
    pub fn radio(self, text: &str, id: u16, rect: Rc, first: bool) -> Self {
        let group = if first { WS_GROUP | WS_TABSTOP } else { 0 };
        self.add(Class::Button, text, id, rect, BS_AUTORADIOBUTTON as u32 | group)
    }
    pub fn group_box(self, text: &str, rect: Rc) -> Self {
        self.add(Class::Button, text, STATIC, rect, BS_GROUPBOX as u32)
    }
    pub fn edit(self, id: u16, rect: Rc) -> Self {
        self.add(Class::Edit, "", id, rect, ES_AUTOHSCROLL as u32 | WS_TABSTOP)
    }
    pub fn disabled_edit(self, id: u16, rect: Rc) -> Self {
        self.add(Class::Edit, "", id, rect, ES_AUTOHSCROLL as u32 | WS_TABSTOP | WS_DISABLED)
    }
    /// `rect` includes the height of the opened list.
    pub fn drop_down(self, id: u16, rect: Rc) -> Self {
        let style = CBS_DROPDOWNLIST as u32 | CBS_AUTOHSCROLL as u32 | WS_VSCROLL | WS_TABSTOP;
        self.add(Class::ComboBox, "", id, rect, style)
    }
    pub fn list_box(self, id: u16, rect: Rc, extra: i32) -> Self {
        let style = (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | extra) as u32 | WS_VSCROLL | WS_TABSTOP;
        self.add(Class::ListBox, "", id, rect, style)
    }
    /// Runs back and forth.
    pub fn progress_bar(self, id: u16, rect: Rc) -> Self {
        const PBS_MARQUEE: u32 = 8;
        self.add(Class::Named("msctls_progress32"), "", id, rect, PBS_MARQUEE)
    }
    pub fn check_list(self, id: u16, rect: Rc) -> Self {
        let style = LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS;
        self.add(Class::Named("SysListView32"), "", id, rect, style | WS_BORDER | WS_TABSTOP)
    }

    /// DLGTEMPLATEEX followed by its items, each aligned to four bytes.
    fn build(&self) -> Vec<u32> {
        struct Out(Vec<u16>);
        impl Out {
            fn dword(&mut self, v: u32) {
                self.0.extend([v as u16, (v >> 16) as u16]);
            }
            fn shorts(&mut self, v: &[i16]) {
                self.0.extend(v.iter().map(|&v| v as u16));
            }
            fn text(&mut self, s: &str) {
                self.0.extend(s.encode_utf16().filter(|&c| c != 0).chain([0]));
            }
        }
        const FONT_POINTS: u16 = 9;
        const NORMAL_WEIGHT: u16 = 400;
        const DEFAULT_CHARSET: u16 = 1;
        // Clipping avoids flicker, but nobody would paint the inside of a group box.
        let is_group_box = |i: &Item| matches!(i.class, Class::Button) && i.style & 0xf == BS_GROUPBOX as u32;
        let group_box = self.items.iter().any(is_group_box);
        let style = DS_SETFONT as u32
            | DS_FIXEDSYS as u32
            | DS_MODALFRAME as u32
            | WS_POPUP.0
            | WS_CAPTION.0
            | WS_SYSMENU.0
            | if group_box { 0 } else { WS_CLIPCHILDREN.0 };
        let mut o = Out(Vec::with_capacity(1024));
        o.0.extend([1, 0xffff]); // version, signature
        o.dword(0); // help id
        o.dword(0); // extended style
        o.dword(style);
        o.0.push(self.items.len() as u16);
        o.shorts(&[0, 0, self.size[0], self.size[1]]);
        o.0.extend([0, 0]); // no menu, the standard dialog class
        o.text(&self.title);
        o.0.extend([FONT_POINTS, NORMAL_WEIGHT, DEFAULT_CHARSET << 8]);
        o.text(self.font);
        for i in &self.items {
            if !o.0.len().is_multiple_of(2) {
                o.0.push(0);
            }
            o.dword(0); // help id
            o.dword(i.ex_style);
            o.dword(i.style);
            o.shorts(&i.rect);
            o.dword(if i.id == STATIC { u32::MAX } else { i.id as u32 });
            match i.class {
                Class::Button => o.0.extend([0xffff, 0x80]),
                Class::Edit => o.0.extend([0xffff, 0x81]),
                Class::Static => o.0.extend([0xffff, 0x82]),
                Class::ListBox => o.0.extend([0xffff, 0x83]),
                Class::ComboBox => o.0.extend([0xffff, 0x85]),
                Class::Named(n) => o.text(n),
            }
            o.text(&i.text);
            o.0.push(0); // no creation data
        }
        if !o.0.len().is_multiple_of(2) {
            o.0.push(0);
        }
        // the system demands four-byte alignment of the whole template
        o.0.as_chunks::<2>().0.iter().map(|c| c[0] as u32 | (c[1] as u32) << 16).collect()
    }
}

/// Handlers take `&self`: Windows re-enters them (setting the text of an edit box reports a
/// change before the call returns), so state lives in cells and is never borrowed across a
/// call into Windows.
pub trait Dialog {
    /// All controls exist. Not visible yet.
    fn init(&self, dlg: HWND);
    fn command(&self, _dlg: HWND, _id: u16, _code: u32) {}
    /// Everything else. `Some(r)` ends the processing with that result.
    fn message(&self, _dlg: HWND, _msg: u32, _wp: WPARAM, _lp: LPARAM) -> Option<isize> {
        None
    }
}

struct Entry<'a> {
    dialog: &'a dyn Dialog,
    /// Test windows live outside the visible desktop, never touch the focus and only record
    /// how they would have ended.
    hidden: Option<Cell<Option<u16>>>,
}

unsafe extern "system" fn dialog_proc(dlg: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        if msg == WM_INITDIALOG {
            SetWindowLongPtrW(dlg, GWLP_USERDATA, lp.0);
            let entry = &*(lp.0 as *const Entry);
            if let Ok(icon) = LoadIconW(GetModuleHandleW(None).ok().map(Into::into), PCWSTR(1 as _)) {
                SendMessageW(dlg, WM_SETICON, Some(WPARAM(ICON_BIG as _)), Some(LPARAM(icon.0 as _)));
                SendMessageW(dlg, WM_SETICON, Some(WPARAM(ICON_SMALL as _)), Some(LPARAM(icon.0 as _)));
            }
            entry.dialog.init(dlg);
            let visible = entry.hidden.is_none();
            if visible {
                center(dlg);
            }
            // TRUE lets the dialog manager focus the first control
            return visible as isize;
        }
        let entry = GetWindowLongPtrW(dlg, GWLP_USERDATA) as *const Entry;
        if entry.is_null() {
            return 0;
        }
        let dialog = (*entry).dialog;
        match msg {
            WM_COMMAND => {
                dialog.command(dlg, wp.0 as u16, (wp.0 as u32) >> 16);
                1
            }
            WM_DPICHANGED => {
                let _ = PostMessageW(Some(dlg), WM_RESCALED, WPARAM(0), LPARAM(0));
                0
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
                0
            }
            _ => match dialog.message(dlg, msg, wp, lp) {
                Some(r) => {
                    SetWindowLongPtrW(dlg, WINDOW_LONG_PTR_INDEX(0 /* DWLP_MSGRESULT */), r);
                    1
                }
                None => 0,
            },
        }
    }
}

fn instance() -> Option<HINSTANCE> {
    unsafe { GetModuleHandleW(None) }.ok().map(Into::into)
}

/// Shows the dialog and returns what it passed to `EndDialog`, or -1.
pub fn modal(parent: Option<HWND>, template: &Template, dialog: &dyn Dialog) -> isize {
    let data = template.build();
    let entry = Entry { dialog, hidden: None };
    unsafe {
        DialogBoxIndirectParamW(
            instance(),
            data.as_ptr() as *const DLGTEMPLATE,
            parent,
            Some(dialog_proc),
            LPARAM(&entry as *const Entry as isize),
        )
    }
}

/// Runs `f` with the dialog open but outside the visible desktop and never activated: for
/// drawing it into an image and for tests that operate the real controls.
pub fn with_hidden<R>(
    template: &Template,
    dialog: &dyn Dialog,
    f: impl FnOnce(HWND) -> R,
) -> Result<(R, Option<u16>)> {
    let data = template.build();
    let entry = Entry { dialog, hidden: Some(Cell::new(None)) };
    unsafe {
        let dlg = CreateDialogIndirectParamW(
            instance(),
            data.as_ptr() as *const DLGTEMPLATE,
            None,
            Some(dialog_proc),
            LPARAM(&entry as *const Entry as isize),
        )?;
        let ex = GetWindowLongPtrW(dlg, GWL_EXSTYLE);
        SetWindowLongPtrW(dlg, GWL_EXSTYLE, ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize);
        const AWAY: i32 = -32000;
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(dlg, None, AWAY, AWAY, 0, 0, flags)?;
        let r = f(dlg);
        DestroyWindow(dlg)?;
        Ok((r, entry.hidden.and_then(|h| h.get())))
    }
}

pub fn end(dlg: HWND, result: u16) {
    unsafe {
        let entry = GetWindowLongPtrW(dlg, GWLP_USERDATA) as *const Entry;
        match entry.as_ref().and_then(|e| e.hidden.as_ref()) {
            Some(ended) => ended.set(Some(result)),
            None => {
                let _ = EndDialog(dlg, result as isize);
            }
        }
    }
}

/// Over its owner, or in the middle of the work area.
fn center(dlg: HWND) {
    unsafe {
        let mut rc = RECT::default();
        if GetWindowRect(dlg, &mut rc).is_err() {
            return;
        }
        let owner = GetWindow(dlg, GW_OWNER).ok();
        let monitor = MonitorFromWindow(owner.unwrap_or(dlg), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;
        let mut around = work;
        if let Some(o) = owner {
            let _ = GetWindowRect(o, &mut around);
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let fit = |from: i32, to: i32, size: i32, min: i32, max: i32| {
            (from + (to - from - size) / 2).min(max - size).max(min)
        };
        let x = fit(around.left, around.right, w, work.left, work.right);
        let y = fit(around.top, around.bottom, h, work.top, work.bottom);
        let _ = SetWindowPos(dlg, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

// ---- small helpers for controls ----

pub fn item(dlg: HWND, id: u16) -> HWND {
    unsafe { GetDlgItem(Some(dlg), id as i32) }.unwrap_or_default()
}
pub fn send(dlg: HWND, id: u16, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(item(dlg, id), msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}
pub fn send_text(dlg: HWND, id: u16, msg: u32, wp: usize, text: &str) -> isize {
    let text = HSTRING::from(text);
    send(dlg, id, msg, wp, text.as_ptr() as isize)
}
pub fn enable(dlg: HWND, id: u16, on: bool) {
    let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(item(dlg, id), on) };
}
pub fn show(dlg: HWND, id: u16, on: bool) {
    let _ = unsafe { ShowWindow(item(dlg, id), if on { SW_SHOWNA } else { SW_HIDE }) };
}
pub fn set_text(dlg: HWND, id: u16, text: &str) {
    let _ = unsafe { SetWindowTextW(item(dlg, id), &HSTRING::from(text)) };
}
pub fn get_text(dlg: HWND, id: u16) -> String {
    let w = item(dlg, id);
    unsafe {
        let n = GetWindowTextLengthW(w).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let n = GetWindowTextW(w, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n.min(buf.len())])
    }
}
/// The selected index of a list box or drop-down list.
pub fn combo_sel(dlg: HWND, id: u16) -> Option<usize> {
    usize::try_from(send(dlg, id, CB_GETCURSEL, 0, 0)).ok()
}
pub fn list_sel(dlg: HWND, id: u16) -> Option<usize> {
    usize::try_from(send(dlg, id, LB_GETCURSEL, 0, 0)).ok()
}
/// `None` clears the selection.
pub fn set_combo_sel(dlg: HWND, id: u16, index: Option<usize>) {
    send(dlg, id, CB_SETCURSEL, index.unwrap_or(usize::MAX), 0);
}
pub fn set_list_sel(dlg: HWND, id: u16, index: Option<usize>) {
    send(dlg, id, LB_SETCURSEL, index.unwrap_or(usize::MAX), 0);
}
fn entry_text(dlg: HWND, id: u16, index: usize, len_msg: u32, text_msg: u32) -> Option<String> {
    let n = usize::try_from(send(dlg, id, len_msg, index, 0)).ok()?;
    let mut buf = vec![0u16; n + 1];
    let n = usize::try_from(send(dlg, id, text_msg, index, buf.as_mut_ptr() as isize)).ok()?;
    Some(String::from_utf16_lossy(buf.get(..n)?))
}
pub fn combo_text(dlg: HWND, id: u16, index: usize) -> Option<String> {
    entry_text(dlg, id, index, CB_GETLBTEXTLEN, CB_GETLBTEXT)
}
pub fn list_text(dlg: HWND, id: u16, index: usize) -> Option<String> {
    entry_text(dlg, id, index, LB_GETTEXTLEN, LB_GETTEXT)
}
pub fn checked(dlg: HWND, id: u16) -> bool {
    send(dlg, id, BM_GETCHECK, 0, 0) == 1
}
pub fn set_checked(dlg: HWND, id: u16, on: bool) {
    send(dlg, id, BM_SETCHECK, on as usize, 0);
}
/// Draws it now, and not when the messages are looked at again.
pub fn redraw(dlg: HWND, id: u16) {
    let _ = unsafe { UpdateWindow(item(dlg, id)) };
}
/// Shows that something takes a while.
pub fn waiting<R>(work: impl FnOnce() -> R) -> R {
    unsafe {
        let before = SetCursor(LoadCursorW(None, IDC_WAIT).ok());
        let result = work();
        SetCursor(Some(before));
        result
    }
}
/// Pixels for a length given at 100% scaling.
pub fn scale(dlg: HWND, v: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(dlg) }.max(96) as i32;
    (v * dpi + 48) / 96
}

/// Drop-down lists as wide as their longest entry, opened as tall as needed.
pub fn fit_drop_down(dlg: HWND, id: u16) {
    let combo = item(dlg, id);
    let count = send(dlg, id, CB_GETCOUNT, 0, 0).max(0) as usize;
    let mut widest = 0;
    unsafe {
        let hdc = GetDC(Some(combo));
        let font = SendMessageW(combo, WM_GETFONT, None, None).0;
        let old = SelectObject(hdc, HGDIOBJ(font as *mut _));
        for i in 0..count {
            let Some(t) = combo_text(dlg, id, i) else { continue };
            let t: Vec<u16> = t.encode_utf16().collect();
            let mut size = SIZE::default();
            if !t.is_empty() && GetTextExtentPoint32W(hdc, &t, &mut size).as_bool() {
                widest = widest.max(size.cx);
            }
        }
        SelectObject(hdc, old);
        ReleaseDC(Some(combo), hdc);
    }
    send(dlg, id, CB_SETDROPPEDWIDTH, (widest + scale(dlg, 28)).max(0) as usize, 0);
    send(dlg, id, CB_SETMINVISIBLE, count.clamp(1, 20), 0);
}

/// What a dialog needs from the outside: message boxes, file dialogs, Explorer. A test
/// supplies its own answers.
pub trait Shell {
    fn message(&self, owner: HWND, text: &str, caption: &str, icon: Icon);
    fn open_file(&self, owner: HWND, title: &str, filters: &[(String, &str)], name: &str, ext: &str)
    -> Option<std::path::PathBuf>;
    fn save_file(&self, owner: HWND, title: &str, filters: &[(String, &str)], name: &str, ext: &str)
    -> Option<std::path::PathBuf>;
    /// Any number of files.
    fn open_files(&self, owner: HWND, title: &str, filters: &[(String, &str)]) -> Vec<std::path::PathBuf>;
    /// Throws a file away so that the user can still take it back.
    fn recycle(&self, file: &std::path::Path) -> bool;
    fn reveal(&self, file: &std::path::Path);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Information,
    Warning,
    Error,
}

pub fn message_box(owner: Option<HWND>, text: &str, caption: &str, icon: Icon) {
    let icon = match icon {
        Icon::Information => MB_ICONINFORMATION,
        Icon::Warning => MB_ICONWARNING,
        Icon::Error => MB_ICONERROR,
    };
    let owner = owner.filter(|o| !o.is_invalid());
    unsafe {
        let lang = windows::Win32::Globalization::GetThreadUILanguage();
        MessageBoxExW(owner, &HSTRING::from(text), &HSTRING::from(caption), MB_OK | icon, lang);
    }
}
