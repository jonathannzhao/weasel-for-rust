// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The mode button in the taskbar and its menu. Port of `LanguageBar.cpp`.
use crate::env::chosen_language;
use crate::ids::*;
use crate::service::Service;
use crate::sta::{Alive, Sta, guard};
use std::cell::{Cell, RefCell};
use std::rc::Weak;
use std::time::{Duration, Instant};
use weasel_ipc::{Client, Request, WString};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Ole::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_core::ComObject;

/// There is one sink at most, so one cookie will do.
const COOKIE: u32 = 0x4242_4242;
const DESCRIPTION: &str = "WeaselRS TSF Button";

const ICON_ASCII: &[u8] = include_bytes!("../res/en.ico");
const ICON_CHINESE: &[u8] = include_bytes!("../res/zh.ico");

#[implement(ITfLangBarItemButton, ITfSource, Agile = false)]
pub struct Button {
    state: Sta<State>,
    _alive: Alive,
}
struct State {
    service: Weak<Service>,
    sink: RefCell<Option<ITfLangBarItemSink>>,
    status: Cell<u32>,
    ascii: Cell<bool>,
    /// The icon files shown last, to tell whether anything changed.
    icons: RefCell<(WString, WString)>,
}

impl Button {
    fn changed(&self) {
        let sink = self.state.get().ok().and_then(|s| s.sink.borrow().clone());
        if let Some(sink) = sink {
            let _ = unsafe { sink.OnUpdate(TF_LBI_STATUS | TF_LBI_ICON) };
        }
    }
    fn set_status(&self, flag: u32, on: bool) {
        let Ok(s) = self.state.get() else { return };
        let old = s.status.get();
        let new = if on { old | flag } else { old & !flag };
        if s.status.replace(new) != new {
            self.changed();
        }
    }
    /// The original announces a change after every key; redrawing the taskbar button is
    /// expensive, so only real changes are announced here.
    fn show_mode(&self, ascii: bool, chinese_icon: &[u16], ascii_icon: &[u16]) {
        let Ok(s) = self.state.get() else { return };
        let same_icons = {
            let i = s.icons.borrow();
            i.0 == chinese_icon && i.1 == ascii_icon
        };
        if s.ascii.replace(ascii) == ascii && same_icons {
            return;
        }
        if !same_icons {
            *s.icons.borrow_mut() = (chinese_icon.to_vec(), ascii_icon.to_vec());
        }
        self.changed();
    }
}

impl Service {
    pub(crate) fn add_button(&self) -> Result<()> {
        let tm = self.thread_mgr().ok_or(Error::from(E_FAIL))?;
        let button = ComObject::new(Button {
            state: Sta::new(State {
                service: self.me.clone(),
                sink: RefCell::default(),
                status: Cell::new(0),
                ascii: Cell::new(false),
                icons: RefCell::default(),
            }),
            _alive: Alive::new(),
        });
        let item: ITfLangBarItemButton = button.to_interface();
        unsafe { tm.cast::<ITfLangBarItemMgr>()?.AddItem(&item.cast::<ITfLangBarItem>()?)? };
        drop(self.button.replace(Some(button)));
        Ok(())
    }

    pub(crate) fn remove_button(&self) {
        let Some(button) = self.button.take() else { return };
        let item: ITfLangBarItemButton = button.to_interface();
        if let Some(tm) = self.thread_mgr()
            && let (Ok(m), Ok(item)) = (tm.cast::<ITfLangBarItemMgr>(), item.cast::<ITfLangBarItem>())
        {
            let _ = unsafe { m.RemoveItem(&item) };
        }
    }

    pub(crate) fn enable_button(&self, on: bool) {
        let button = self.button.borrow().clone();
        if let Some(b) = button {
            b.get().set_status(TF_LBI_STATUS_DISABLED, !on);
        }
    }

    /// Port of `_UpdateLanguageBar`.
    pub(crate) fn update_language_bar(&self) {
        let (ascii, full) = {
            let s = self.status.borrow();
            (s.ascii_mode, s.full_shape)
        };
        self.publish_mode(ascii, full); // the system's own indicator does not depend on our button
        let button = self.button.borrow().clone();
        let Some(b) = button else { return };
        let (chinese_icon, ascii_icon) = {
            let s = self.style.borrow();
            (s.current_zhung_icon.clone(), s.current_ascii_icon.clone())
        };
        b.get().show_mode(ascii, &chinese_icon, &ascii_icon);
    }

    /// Asks the server for something that its menu could do as well.
    pub(crate) fn menu_command(&self, id: u32) {
        match self.ask(Request::TrayCommand(id)) {
            Some(r) => self.receive_state(r),
            // nobody to ask: next time there is
            None if !self.is_secure_mode() => self.env.launch_server(),
            None => {}
        }
    }

    /// There is one menu, and the server draws it. Nothing here may show another one: this code stays in each program until
    /// that is closed, whatever newer version has been installed meanwhile (see `leftovers.rs` in weasel-server).
    fn show_menu(&self) {
        // what is chosen there may come to the front
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        if self.ask(Request::Call(MENU.into())).is_some_and(|r| r.result != 0) {
            return;
        }
        // nobody has typed into this program yet, or there is no server
        let pipe = self.env.pipe_name();
        self.env.launch_server();
        // The module is pinned (see `dll.rs`), so the code cannot vanish under the thread.
        let _ = std::thread::Builder::new().name("weasel-menu".into()).spawn(move || {
            let began = Instant::now();
            while began.elapsed() < START {
                let mut c = Client::with_pipe_name(&pipe);
                if c.connect(None) {
                    // once, whatever the answer is: each time opens a menu
                    let _ = c.send(Request::Call(MENU.into()));
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        });
    }
}
const MENU: &str = "menu";
/// A server that has not come up by then will not show a menu that somebody still expects.
const START: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Language {
    Simplified,
    Traditional,
    English,
}

/// Port of `get_language_id`: the user's choice, else the language of Windows.
pub fn menu_language() -> Language {
    match chosen_language().as_deref() {
        Some("chs") => Language::Simplified,
        Some("cht") => Language::Traditional,
        Some("eng") => Language::English,
        _ => match unsafe { GetUserDefaultUILanguage() } {
            LANG_HANS | LANG_SINGAPORE => Language::Simplified,
            LANG_HANT | LANG_HONGKONG | LANG_MACAU => Language::Traditional,
            _ => Language::English,
        },
    }
}

impl Button_Impl {
    fn with<R>(&self, f: impl FnOnce(&State) -> Result<R>) -> Result<R> {
        guard(|| f(self.state.get()?))
    }
}

impl ITfLangBarItem_Impl for Button_Impl {
    fn GetInfo(&self, out: *mut TF_LANGBARITEMINFO) -> Result<()> {
        if out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut info = TF_LANGBARITEMINFO {
            clsidService: CLSID_TEXT_SERVICE,
            // the only id the taskbar shows since Windows 8
            guidItem: GUID_LBI_INPUTMODE,
            dwStyle: TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_BTN_MENU | TF_LBI_STYLE_SHOWNINTRAY,
            ulSort: 1,
            szDescription: [0; 32],
        };
        for (to, c) in info.szDescription.iter_mut().zip(DESCRIPTION.encode_utf16()) {
            *to = c;
        }
        unsafe { out.write(info) };
        Ok(())
    }
    fn GetStatus(&self) -> Result<u32> {
        self.with(|s| Ok(s.status.get()))
    }
    fn Show(&self, show: BOOL) -> Result<()> {
        guard(|| {
            self.set_status(TF_LBI_STATUS_HIDDEN, !show.as_bool());
            Ok(())
        })
    }
    fn GetTooltipString(&self) -> Result<BSTR> {
        guard(|| {
            Ok(BSTR::from(match menu_language() {
                Language::Simplified => "左键切换模式，右键打开菜单",
                Language::Traditional => "左鍵切換模式，右鍵打開菜單",
                Language::English => "Left-click to switch modes\n\nRight-click for more options",
            }))
        })
    }
}

impl ITfLangBarItemButton_Impl for Button_Impl {
    fn OnClick(&self, click: TfLBIClick, _: &POINT, _: *const RECT) -> Result<()> {
        self.with(|state| {
            let Some(s) = state.service.upgrade() else { return Ok(()) };
            if click == TF_LBI_CLK_LEFT {
                let ascii = !state.ascii.get();
                s.menu_command(if ascii { menu::ENABLE_ASCII } else { menu::DISABLE_ASCII });
                state.ascii.set(ascii);
                self.changed();
            } else if click == TF_LBI_CLK_RIGHT
                && !s.is_secure_mode()
            {
                s.show_menu();
            }
            Ok(())
        })
    }
    /// For the classic floating/docked language bar of Windows 7, which may open its menu
    /// through `InitMenu` instead of right-click `OnClick`: show our unified server menu instead
    /// of maintaining a duplicate menu inside the DLL.
    fn InitMenu(&self, _: Ref<ITfMenu>) -> Result<()> {
        let _ = self.with(|state| {
            if let Some(s) = state.service.upgrade()
                && !s.is_secure_mode()
            {
                s.show_menu();
            }
            Ok(())
        });
        Err(E_NOTIMPL.into())
    }
    fn OnMenuSelect(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetIcon(&self) -> Result<HICON> {
        self.with(|s| {
            let icons = s.icons.borrow();
            let (file, built_in) = if s.ascii.get() { (&icons.1, ICON_ASCII) } else { (&icons.0, ICON_CHINESE) };
            unsafe {
                let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
                if file.is_empty() {
                    return icon_from_memory(built_in, cx, cy);
                }
                LoadImageW(None, &HSTRING::from_wide(file), IMAGE_ICON, cx, cy, LR_LOADFROMFILE).map(|h| HICON(h.0))
            }
        })
    }
    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from(DESCRIPTION))
    }
}

impl ITfSource_Impl for Button_Impl {
    fn AdviseSink(&self, iid: *const GUID, sink: Ref<IUnknown>) -> Result<u32> {
        self.with(|s| {
            if unsafe { iid.as_ref() } != Some(&ITfLangBarItemSink::IID) {
                return Err(CONNECT_E_CANNOTCONNECT.into());
            }
            if s.sink.borrow().is_some() {
                return Err(CONNECT_E_ADVISELIMIT.into());
            }
            let sink = sink.ok()?.cast()?;
            drop(s.sink.replace(Some(sink)));
            Ok(COOKIE)
        })
    }
    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        self.with(|s| {
            if cookie != COOKIE {
                return Err(CONNECT_E_NOCONNECTION.into());
            }
            // take it out first: releasing it may call back
            let old = s.sink.take();
            old.map(drop).ok_or(CONNECT_E_NOCONNECTION.into())
        })
    }
}

/// Builds an icon of the wanted size from the contents of an .ico file. The caller owns it.
pub fn icon_from_memory(ico: &[u8], cx: i32, cy: i32) -> Result<HICON> {
    let word = |at: usize| ico.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let long = |at: usize| ico.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let count = word(4).unwrap_or(0) as usize;
    let image = (0..count)
        .filter_map(|i| {
            let entry = 6 + 16 * i;
            let width = match *ico.get(entry)? {
                0 => 256,
                w => w as i32,
            };
            let bits = ico.get(long(entry + 12)?..)?.get(..long(entry + 8)?)?;
            // the smallest one that is large enough, else the largest; then the deepest
            let distance = if width >= cx { width - cx } else { 1000 + cx - width };
            Some((distance, u16::MAX - word(entry + 6)?, bits))
        })
        .min_by_key(|e| (e.0, e.1));
    let Some((_, _, bits)) = image else { return Err(E_FAIL.into()) };
    unsafe { CreateIconFromResourceEx(bits, true, 0x0003_0000, cx, cy, LR_DEFAULTCOLOR) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_icons_load_in_every_usual_size() {
        for ico in [ICON_ASCII, ICON_CHINESE] {
            for size in [16, 20, 24, 32, 48] {
                let icon = icon_from_memory(ico, size, size).unwrap();
                unsafe { DestroyIcon(icon).unwrap() };
            }
            assert!(icon_from_memory(&ico[..40], 16, 16).is_err());
        }
    }
}
