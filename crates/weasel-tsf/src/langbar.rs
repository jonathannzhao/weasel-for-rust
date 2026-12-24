// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The mode button in the taskbar and its menu. Port of `LanguageBar.cpp`.
use crate::env::{chosen_language, expand};
use crate::ids::*;
use crate::service::Service;
use crate::sta::{Alive, Sta, guard};
use std::cell::{Cell, RefCell};
use std::rc::Weak;
use weasel_ipc::{Request, WString};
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

    /// Port of `_HandleLangBarMenuSelect`.
    pub(crate) fn menu_command(&self, id: u32) {
        match id {
            menu::RERUN_SERVICE | menu::INSTALL_DIR | menu::USER_CONFIG | menu::LOG_DIR | menu::TYPING_ERRORS | menu::WIKI | menu::FORUM
                if self.is_secure_mode() => {}
            menu::RERUN_SERVICE => self.env.launch_server(),
            menu::INSTALL_DIR => {
                if let Some(dir) = self.env.install_dir() {
                    self.env.open(&dir.to_string_lossy());
                }
            }
            menu::USER_CONFIG => {
                let dir = self.env.user_dir();
                if dir.exists() {
                    self.env.open(&dir.to_string_lossy());
                } else {
                    self.env.complain(&format!("Not found: {}", dir.display()));
                }
            }
            menu::LOG_DIR => {
                let dir = expand(LOG_DIR);
                let _ = std::fs::create_dir_all(&dir);
                self.env.open(&dir);
            }
            menu::WIKI => self.env.open("https://rime.im/docs/"),
            menu::FORUM => self.env.open("https://github.com/jonathannzhao/weasel-for-rust/issues"),
            _ => {
                if let Some(r) = self.ask(Request::TrayCommand(id)) {
                    self.receive_state(r);
                }
            }
        }
    }

    /// Port of `_GetFocusedContextWindow`.
    fn focused_window(&self) -> Option<HWND> {
        unsafe {
            let view = self.focused_document().and_then(|d| d.GetTop().ok()?.GetActiveView().ok());
            view.and_then(|v| v.GetWnd().ok()).filter(|w| !w.is_invalid()).or_else(|| {
                let w = GetForegroundWindow();
                let mine = GetWindowThreadProcessId(w, None) == windows::Win32::System::Threading::GetCurrentThreadId();
                (mine && !w.is_invalid()).then_some(w)
            })
        }
    }
}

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

/// The menus of `WeaselTSF.rc`, and two more commands: simplified, traditional, English. Id 0 is a separator.
const MENU: [(u32, [&str; 3]); 18] = [
    (menu::SETTINGS, ["输入法设定 (&S)", "輸入法設定 (&S)", "Settings (&S)"]),
    (menu::DICT_MANAGEMENT, ["用户词典管理 (&D)", "用戶詞典管理 (&D)", "Dictionary manager (&D)"]),
    (menu::LEARN_TEXTS, ["从文章里学 (&A)", "從文章裏學 (&A)", "Learn from texts (&A)"]),
    (menu::SYNC, ["用户资料同步 (&N)", "用戶資料同步 (&N)", "User data sync (&N)"]),
    (0, [""; 3]),
    (menu::USER_CONFIG, ["用户文件夹 (&C)", "用戶文件夾 (&C)", "User folder (&C)"]),
    (menu::INSTALL_DIR, ["程序文件夹 (&P)", "程序文件夾 (&P)", "Program folder (&P)"]),
    (menu::LOG_DIR, ["日志文件夹 (&L)", "日誌文件夾 (&L)", "Log folder (&L)"]),
    (menu::TYPING_ERRORS, ["打错记录 (&T)", "打錯記錄 (&T)", "Typing errors (&T)"]),
    (0, [""; 3]),
    (menu::WIKI, ["帮助文档 (&H)", "幫助文檔 (&H)", "Help (&H)"]),
    (menu::FORUM, ["参加讨论 (&J)", "參加討論 (&J)", "Forum (&J)"]),
    (0, [""; 3]),
    (menu::CHECK_UPDATE, ["检查新版本 (&U)", "檢查新版本 (&U)", "Check for updates (&U)"]),
    (menu::DEPLOY, ["重新部署 (&R)", "重新部署 (&R)", "Deploy (&R)"]),
    (0, [""; 3]),
    (menu::RERUN_SERVICE, ["重启算法服务 (&E)", "重啓算法服務 (&E)", "Restart (&E)"]),
    (menu::QUIT, ["退出算法服务 (&Q)", "退出算法服務 (&Q)", "Exit (&Q)"]),
];

fn menu_rows(language: Language) -> impl Iterator<Item = (u32, &'static str)> {
    MENU.iter().map(move |(id, names)| (*id, names[language as usize]))
}

/// Shows the menu and waits for the choice.
unsafe fn track_menu(at: POINT, owner: HWND) -> Option<u32> {
    unsafe {
        let popup = CreatePopupMenu().ok()?;
        for (id, name) in menu_rows(menu_language()) {
            let _ = match id {
                0 => AppendMenuW(popup, MF_SEPARATOR, 0, None),
                _ => AppendMenuW(popup, MF_STRING, id as usize, &HSTRING::from(name)),
            };
        }
        let flags = (TPM_NONOTIFY | TPM_RETURNCMD | TPM_HORPOSANIMATION).0;
        let chosen = TrackPopupMenuEx(popup, flags, at.x, at.y, owner, None).0 as u32;
        let _ = DestroyMenu(popup);
        (chosen != 0).then_some(chosen)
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
    fn OnClick(&self, click: TfLBIClick, at: &POINT, _: *const RECT) -> Result<()> {
        self.with(|state| {
            let Some(s) = state.service.upgrade() else { return Ok(()) };
            if click == TF_LBI_CLK_LEFT {
                let ascii = !state.ascii.get();
                s.menu_command(if ascii { menu::ENABLE_ASCII } else { menu::DISABLE_ASCII });
                state.ascii.set(ascii);
                self.changed();
            } else if click == TF_LBI_CLK_RIGHT
                && !s.is_secure_mode()
                && let Some(owner) = s.focused_window()
                && let Some(id) = unsafe { track_menu(*at, owner) }
            {
                s.menu_command(id);
            }
            Ok(())
        })
    }
    fn InitMenu(&self, to: Ref<ITfMenu>) -> Result<()> {
        guard(|| {
            let to = to.ok()?;
            // the old floating language bar gets English in the original, whatever the system
            for (id, name) in menu_rows(Language::English) {
                let flags = if id == 0 { TF_LBMENUF_SEPARATOR } else { 0 };
                let name: Vec<u16> = name.encode_utf16().collect();
                unsafe { to.AddMenuItem(id, flags, Default::default(), Default::default(), &name, std::ptr::null_mut())? };
            }
            Ok(())
        })
    }
    fn OnMenuSelect(&self, id: u32) -> Result<()> {
        self.with(|state| {
            if let Some(s) = state.service.upgrade() {
                s.menu_command(id);
            }
            Ok(())
        })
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

    /// Reads the original resource script, so that no entry can be missing or misspelt.
    #[test]
    fn menus_equal_the_original_resource_script() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../upstream/weasel/");
        let ids = std::fs::read_to_string(format!("{root}include/resource.h")).unwrap();
        let rc = std::fs::read(format!("{root}WeaselTSF/WeaselTSF.rc")).unwrap();
        let words: Vec<u16> = rc.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let rc = String::from_utf16(&words).unwrap();
        for (language, header) in [
            (Language::English, "IDR_MENU_POPUP MENU"),
            (Language::Traditional, "IDR_MENU_POPUP_HANT MENU"),
            (Language::Simplified, "IDR_MENU_POPUP_HANS MENU"),
        ] {
            let body = rc.split(header).nth(1).unwrap().split("END").next().unwrap();
            let expected: Vec<(u32, String)> = body
                .lines()
                .filter_map(|l| l.trim().strip_prefix("MENUITEM "))
                .map(|l| match l.strip_prefix('"') {
                    None => (0, String::new()),
                    Some(l) => {
                        let (name, rest) = l.split_once('"').unwrap();
                        let symbol = rest.trim_start_matches([',', ' ']).trim();
                        let line = ids.lines().find(|l| l.split_whitespace().nth(1) == Some(symbol)).unwrap();
                        (line.split_whitespace().nth(2).unwrap().parse().unwrap(), name.to_string())
                    }
                })
                .collect();
            let ours = menu_rows(language).filter(|r| ![menu::TYPING_ERRORS, menu::LEARN_TEXTS].contains(&r.0));
            let ours: Vec<(u32, String)> = ours.map(|(i, n)| (i, n.to_string())).collect();
            assert_eq!(expected.len(), 16);
            assert_eq!(ours, expected, "{language:?}");
        }
    }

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
