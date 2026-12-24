// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Dialogs without a user: they run on a desktop of their own, which is never shown, so they
//! can neither appear nor take the focus. Their pictures go to `out/`.
#![allow(dead_code)]
use rime_config::{DataDirs, DistributionInfo};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use weasel_deployer::context::Context;
use weasel_deployer::dialog::{Icon, Shell};
use weasel_deployer::levers::Levers;
use weasel_deployer::windows_setup;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// `Some(true)`: as on a 100% monitor. Otherwise the real scaling of this machine.
pub fn on_hidden_desktop<R: Send>(lang: u16, unscaled: bool, f: impl FnOnce() -> R + Send) -> R {
    let name = format!("weasel-rs-test-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    std::thread::scope(|s| {
        s.spawn(move || unsafe {
            const ALL_ACCESS: u32 = 0x1ff;
            let flags = DESKTOP_CONTROL_FLAGS(0);
            let desktop = CreateDesktopW(&HSTRING::from(name), None, None, flags, ALL_ACCESS, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
            let awareness = if unscaled {
                DPI_AWARENESS_CONTEXT_UNAWARE
            } else {
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
            };
            SetThreadDpiAwarenessContext(awareness);
            windows_setup::prepare_thread(lang);
            f()
        })
        .join()
        .unwrap()
    })
}

/// Tests are started in the folder of their crate, by cargo and by hand.
pub fn testdata() -> PathBuf {
    let here = std::env::current_dir().unwrap();
    here.ancestors().map(|d| d.join("testdata")).find(|d| d.join("shared19").is_dir()).expect("testdata")
}
/// A program built together with the test, or lying next to it.
pub fn built(program: &str) -> PathBuf {
    let built = PathBuf::from(program);
    if built.is_file() { built } else { std::env::current_exe().unwrap().with_file_name(built.file_name().unwrap()) }
}

/// A fresh user folder; shared data are the official ones.
pub fn context(name: &str) -> Context {
    let user = std::env::temp_dir().join(format!("weasel-deployer-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&user);
    std::fs::create_dir_all(&user).unwrap();
    let shared = testdata().join("shared19");
    Context {
        dirs: DataDirs { prebuilt: shared.clone(), staging: user.join("build"), shared, user },
        info: DistributionInfo { name: "小狼毫".into(), code_name: "Weasel".into(), version: "0.1.0".into() },
        pipe: format!(r"\\.\pipe\weasel-rs-test-{}-{name}", std::process::id()),
        deployer_mutex: format!("weasel-rs-test-{}-{name}", std::process::id()),
    }
}
pub fn clean_up(ctx: &Context) {
    std::fs::remove_dir_all(&ctx.dirs.user).unwrap();
}

/// The shared data of an installation with one tiny input schema.
pub fn small_shared_data(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    for (file, text) in [
        ("default.yaml", "config_version: '1'\nschema_list:\n  - schema: mini\nmenu: {page_size: 5}\n"),
        ("weasel.yaml", "config_version: '1'\nstyle: {color_scheme: aqua, font_point: 14}\n"),
        (
            "mini.schema.yaml",
            "schema: {schema_id: mini, name: 小, version: '1'}\nengine:\n  \
             segmentors: [abc_segmentor, fallback_segmentor]\n  translators: [script_translator]\n\
             translator: {dictionary: mini}\n",
        ),
        ("mini.dict.yaml", "---\nname: mini\nversion: '1'\nsort: by_weight\n...\n天\ttian\n地\tdi\n天地\ttian di\n"),
    ] {
        std::fs::write(folder.join(file), text).unwrap();
    }
}

/// What a click, a selection or typing in a control sends to its dialog.
pub fn notify(dlg: HWND, id: u16, code: u32) {
    let control = weasel_deployer::dialog::item(dlg, id);
    let wp = WPARAM(id as usize | (code as usize) << 16);
    unsafe { SendMessageW(dlg, WM_COMMAND, Some(wp), Some(LPARAM(control.0 as isize))) };
}

// ---- pictures ----

pub struct Image {
    pub width: i32,
    pub height: i32,
    pub bgr: Vec<u8>,
}

/// Lets the window and all its children paint into a bitmap.
pub fn capture(window: HWND) -> Image {
    unsafe {
        let mut msg = MSG::default();
        for _ in 0..5000 {
            // not "until there are none": a window that cannot paint is told to for ever
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                break;
            }
            DispatchMessageW(&msg);
        }
        let mut rc = RECT::default();
        GetWindowRect(window, &mut rc).unwrap();
        let (width, height) = (rc.right - rc.left, rc.bottom - rc.top);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, bitmap.into());
        assert!(PrintWindow(window, dc, PRINT_WINDOW_FLAGS(0)).as_bool());
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
        let bgr = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        Image { width, height, bgr }
    }
}

impl Image {
    pub fn pixel(&self, x: i32, y: i32) -> (u8, u8, u8) {
        let i = ((y * self.width + x) * 3) as usize;
        (self.bgr[i + 2], self.bgr[i + 1], self.bgr[i])
    }
    pub fn save(&self, name: &str) {
        std::fs::create_dir_all("out").unwrap();
        self.write_png(&std::env::current_dir().unwrap().join("out").join(name)).unwrap();
    }
    fn write_png(&self, file: &Path) -> Result<()> {
        unsafe {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(file.as_os_str()), GENERIC_WRITE.0)?;
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.ok_or(E_FAIL)?;
            frame.Initialize(None)?;
            frame.SetSize(self.width as u32, self.height as u32)?;
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            frame.WritePixels(self.height as u32, self.width as u32 * 3, &self.bgr)?;
            frame.Commit()?;
            encoder.Commit()
        }
    }
}

// ---- stand-ins ----

/// Answers file dialogs with prepared paths and records every message.
#[derive(Default)]
pub struct FakeShell {
    pub log: RefCell<Vec<String>>,
    pub next_file: RefCell<Option<PathBuf>>,
}
impl FakeShell {
    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
}
impl Shell for FakeShell {
    fn message(&self, _: HWND, text: &str, caption: &str, icon: Icon) {
        self.log.borrow_mut().push(format!("{icon:?} {caption} {text}"));
    }
    fn open_file(&self, _: HWND, title: &str, filters: &[(String, &str)], name: &str, ext: &str) -> Option<PathBuf> {
        self.log.borrow_mut().push(format!("open {title} {} [{name}] {ext}", filters[0].0));
        self.next_file.borrow_mut().take()
    }
    fn save_file(&self, _: HWND, title: &str, filters: &[(String, &str)], name: &str, ext: &str) -> Option<PathBuf> {
        self.log.borrow_mut().push(format!("save {title} {} [{name}] {ext}", filters[0].0));
        self.next_file.borrow_mut().take()
    }
    fn open_files(&self, _: HWND, title: &str, filters: &[(String, &str)]) -> Vec<PathBuf> {
        self.log.borrow_mut().push(format!("open {title} {}", filters[0].0));
        self.next_file.borrow_mut().take().into_iter().collect()
    }
    fn recycle(&self, file: &Path) -> bool {
        self.log.borrow_mut().push(format!("recycle {}", file.file_name().unwrap().to_string_lossy()));
        std::fs::remove_file(file).is_ok()
    }
    fn reveal(&self, file: &Path) {
        self.log.borrow_mut().push(format!("reveal {}", file.file_name().unwrap().to_string_lossy()));
    }
}

/// Records calls. Files are really written, because the dialogs look for them.
pub struct FakeLevers {
    pub log: Vec<String>,
    pub sync_dir: PathBuf,
    pub dicts: Vec<String>,
    pub texts: Option<PathBuf>,
    pub fail: bool,
}
impl FakeLevers {
    pub fn new(sync_dir: PathBuf) -> FakeLevers {
        FakeLevers { log: vec![], sync_dir, dicts: vec!["luna_pinyin".into(), "stroke".into()], texts: None, fail: false }
    }
    fn did(&mut self, what: String) -> bool {
        self.log.push(what);
        !self.fail
    }
}
impl Levers for FakeLevers {
    fn installation_update(&mut self) -> bool {
        self.did("installation_update".into())
    }
    fn deploy(&mut self) -> bool {
        self.did("deploy".into())
    }
    fn deploy_config_file(&mut self, file_name: &str, version_key: &str) -> bool {
        self.did(format!("deploy_config_file {file_name} {version_key}"))
    }
    fn sync_user_data(&mut self) -> bool {
        self.did("sync".into())
    }
    fn user_data_sync_dir(&self) -> PathBuf {
        self.sync_dir.clone()
    }
    fn user_dict_list(&mut self) -> Vec<String> {
        self.dicts.clone()
    }
    fn backup_user_dict(&mut self, dict: &str) -> bool {
        let _ = std::fs::write(self.sync_dir.join(format!("{dict}.userdb.txt")), "");
        self.did(format!("backup {dict}"))
    }
    fn restore_user_dict(&mut self, snapshot: &Path) -> bool {
        self.did(format!("restore {}", snapshot.display()))
    }
    fn export_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize> {
        let _ = std::fs::write(file, "");
        self.did(format!("export {dict} {}", file.display())).then_some(12)
    }
    fn import_user_dict(&mut self, dict: &str, file: &Path) -> Option<usize> {
        self.did(format!("import {dict} {}", file.display())).then_some(34)
    }
    fn texts_folder(&self) -> Option<PathBuf> {
        self.texts.clone()
    }
    fn learn_texts(&mut self) -> Option<rime_levers::Learned> {
        let texts = weasel_deployer::texts_dialog::names(self.texts.as_ref()?).len();
        self.did(format!("learn {texts}")).then(|| sample_learned(texts))
    }
}

pub fn sample_learned(texts: usize) -> rime_levers::Learned {
    rime_levers::Learned { texts, characters: 5342 * texts, words: 210, terms: 45, examples: vec!["蓝莓压路机".into(), "云朵邮局".into()], ..Default::default() }
}
