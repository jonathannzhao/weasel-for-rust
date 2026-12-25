// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The settings window. Rules for whoever changes it:
//!
//! * Show what a choice does: a picture of it, drawn by the same code that draws the real candidate window. Say what it is as
//!   well: each page and each box has a name and a few words, and whatever can be clicked explains itself when the mouse rests
//!   on it (`Ui::hint`). A window without words is too bare. A test looks after both.
//! * What moves by itself is drawn within `Ui::part`, so that a window that is open does not keep the computer busy.
//! * Nothing has to be confirmed. What is clicked is so at once, on the page and in every program.
//! * Nothing fails silently. What did not work says so where the user looks.
//! * Nothing is loaded before it is looked at: the window has to be there when the finger leaves the mouse.
mod backup;
mod learn;
mod look;
mod mind;
mod parts;
mod typing;

use crate::context::Context;
use crate::control::Control;
use crate::work::{Job, Work};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use weasel_ipc::Client;
use weasel_ipc::types::{Context as Shown, Status, Text, TextAttribute, TextAttributeType, TextRange, UIStyle, w};
use weasel_style::{Label, UiLang};
use weasel_ui::kit::*;
use weasel_ui::offscreen::{Offscreen, Picture, View};
use windows::Win32::Foundation::HWND;

pub const SIZE: (f32, f32) = (940.0, 724.0);
const SIDE: f32 = 88.0;
/// The name of the page is above it.
const HEAD: f32 = 100.0;
/// Where a page is.
pub(crate) const PAGE: Area = Area::new(SIDE + 26.0, HEAD, SIZE.0 - SIDE - 52.0, SIZE.1 - HEAD - 24.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Look,
    Type,
    Learn,
    Mind,
    Backup,
}
impl Page {
    pub const ALL: [Page; 5] = [Page::Look, Page::Type, Page::Learn, Page::Mind, Page::Backup];
    /// As the command line says it.
    pub fn from_name(name: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))
    }
    pub fn name(self) -> &'static str {
        ["look", "type", "learn", "mind", "backup"][self as usize]
    }
    const fn sign(self) -> (Icon, Label) {
        match self {
            Page::Look => (Icon::Palette, Label::new("外观", "外觀", "Look")),
            Page::Type => (Icon::Keyboard, Label::new("输入", "輸入", "Typing")),
            Page::Learn => (Icon::GraduationCap, Label::new("学习", "學習", "Learn")),
            Page::Mind => (Icon::Brain, Label::new("AI", "AI", "AI")),
            Page::Backup => (Icon::Archive, Label::new("备份", "備份", "Backup")),
        }
    }
    const fn about(self) -> Label {
        match self {
            Page::Look => Label::new("候选窗的样子，点一下马上换，所有程序都跟着变", "候選窗的樣子，點一下馬上換，所有程式都跟著變", "How the candidate window looks. A click changes it at once, in every program"),
            Page::Type => Label::new("用哪种方案打字，按哪个键切换中英文", "用哪種方案打字，按哪個鍵切換中英文", "The way to type, and the keys that switch between Chinese and English"),
            Page::Learn => Label::new("学你写过的文章，里面的词和术语以后更好打。文章只留在这台电脑上", "學你寫過的文章，裏面的詞和術語以後更好打。文章只留在這台電腦上", "Words of your own documents become easier to type. The documents stay on this computer"),
            Page::Mind => Label::new("AI 先看光标前面的字，再决定哪个词排第一。全在这台电脑上算，不上网", "AI 先看游標前面的字，再決定哪個詞排第一。全在這台電腦上算，不上網", "AI reads what is before the caret and decides which word comes first. All on this computer"),
            Page::Backup => Label::new("词库、习惯和设置存成一个文件夹，换电脑时带走", "詞庫、習慣和設置存成一個資料夾，換電腦時帶走", "Your words, habits and settings as one folder, for the next computer"),
        }
    }
}

/// What the server says about its work.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub keys: u64,
    pub microseconds: u64,
    pub chosen: u64,
    pub lifted: u64,
    /// Characters typed today, ever, and on each of the last seven days.
    pub today: u64,
    pub all: u64,
    pub week: [u64; 7],
}

/// Something that lies above the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Above {
    Fonts,
    Schemes,
}

pub struct App {
    pub(crate) lang: UiLang,
    ctx: Context,
    pub(crate) control: Control,
    pub(crate) work: Work,
    pub(crate) page: Page,
    /// When the page was opened, in seconds of the window.
    since: f64,
    above: Option<Above>,
    scroll: f32,
    offscreen: Offscreen,
    previews: HashMap<String, Rc<Picture>>,
    fonts: Option<Vec<(String, String)>>,
    pub stats: Option<Stats>,
    client: Client,
    asked: Option<Instant>,
    /// When the last keys were typed somewhere, in seconds of the window.
    pulse: f64,
    now: f64,
    busy: bool,
    pub(crate) mind: mind::Mind,
    pub(crate) learn: learn::Learn,
    pub(crate) dragging: bool,
    pub(crate) window: HWND,
    /// Something was changed that has not been written yet, because the mouse is still on it.
    held: bool,
    /// For tests: light or dark, whatever Windows is.
    pub dark: Option<bool>,
}

impl App {
    pub fn new(ctx: &Context, lang: UiLang, page: Page) -> App {
        App {
            lang,
            control: Control::open(ctx),
            work: Work::start(ctx.clone()),
            ctx: ctx.clone(),
            page,
            since: 0.0,
            above: None,
            scroll: 0.0,
            offscreen: Offscreen::new(),
            previews: HashMap::new(),
            fonts: None,
            stats: None,
            client: Client::with_pipe_name(&ctx.pipe),
            asked: None,
            pulse: -10.0,
            now: 0.0,
            busy: false,
            mind: Default::default(),
            learn: Default::default(),
            dragging: false,
            window: HWND::default(),
            held: false,
            dark: None,
        }
    }
    pub fn open_page(&mut self, page: Page) {
        (self.page, self.since, self.above, self.scroll) = (page, -1.0, None, 0.0);
    }
    pub(crate) fn dark(&self) -> bool {
        self.dark.unwrap_or_else(crate::context::uses_dark_theme)
    }
    /// Is the candidate window dark now?
    fn dark_window(&self) -> bool {
        match self.control.get("look.theme").as_deref() {
            Some("dark") => true,
            Some("light") => false,
            _ => self.dark(),
        }
    }
    pub(crate) fn accent(&self) -> Color {
        let style = self.control.style(self.dark_window(), &[]);
        from_style(style.hilited_candidate_back_color)
    }
    /// Changes a setting for the user: at once here, a moment later everywhere.
    pub(crate) fn change(&mut self, name: &str, value: &str) {
        if self.control.set(name, value).is_ok() {
            self.commit();
        }
    }
    /// The same while the mouse is still moving it.
    pub(crate) fn try_out(&mut self, name: &str, value: &str) {
        self.held |= self.control.set(name, value).is_ok();
    }
    pub(crate) fn commit(&mut self) {
        self.held = false;
        self.control.save();
        if let Some(effect) = self.control.waiting.take() {
            self.work.add(Job::Apply(effect));
        }
    }
    /// A candidate window as it really looks. `name`: tells it from others with the same settings.
    pub(crate) fn preview(&mut self, name: &str, other: &[(&str, &str)], shown: &Shown, dpi: f32) -> Rc<Picture> {
        let c = &self.control;
        let mut key = format!("{name}|{dpi:.0}|{}|{other:?}", self.dark());
        for s in ["look.layout", "look.theme", "look.color", "look.size", "look.font", "look.inline"] {
            key.push('|');
            key.push_str(&c.get(s).unwrap_or_default());
        }
        if let Some(p) = self.previews.get(&key) {
            return p.clone();
        }
        let dark = match other.iter().find(|o| o.0 == "look.theme").map(|o| o.1) {
            Some("dark") => true,
            Some("light") => false,
            _ => self.dark_window(),
        };
        let mut style = c.style(dark, other);
        // beside the stage the letters are always shown, so that there is something to see
        style.inline_preedit &= name.starts_with("stage");
        let p = Rc::new(self.draw_window(&style, shown, dpi));
        if self.previews.len() > 120 {
            self.previews.clear();
        }
        self.previews.insert(key, p.clone());
        p
    }
    fn draw_window(&mut self, style: &UIStyle, shown: &Shown, dpi: f32) -> Picture {
        let status = Status { composing: true, ..Default::default() };
        self.offscreen.render(style, shown, &status, &View { dpi: (dpi as u32).max(24), ..Default::default() })
    }

    /// Asks the server how it goes, as long as somebody looks at that.
    fn ask(&mut self, now: f64) {
        const EVERY: Duration = Duration::from_millis(120);
        if self.asked.is_some_and(|a| a.elapsed() < EVERY) {
            return;
        }
        self.asked = Some(Instant::now());
        if !self.client.connected() && !self.client.connect(None) {
            self.stats = None;
            return;
        }
        let answer = self.client.call("stats");
        let new = answer.map(|a| {
            let n = |key: &str| a.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('\t')?.parse().ok()).unwrap_or(0);
            let mut week = [0; 7];
            let days = a.lines().find_map(|l| l.strip_prefix("week\t")).unwrap_or_default();
            week.iter_mut().zip(days.split(' ')).for_each(|(w, d)| *w = d.parse().unwrap_or(0));
            Stats { keys: n("keys"), microseconds: n("microseconds"), chosen: n("chosen"), lifted: n("lifted"), today: n("today"), all: n("all"), week }
        });
        if let (Some(old), Some(new)) = (self.stats, new)
            && new.keys != old.keys
        {
            self.pulse = now;
        }
        self.stats = new;
    }
    pub(crate) fn think(&mut self, before: &str, letters: &str) -> Option<Vec<(String, f32, f32)>> {
        if !self.client.connected() && !self.client.connect(None) {
            return None;
        }
        let answer = self.client.call(&format!("think\t{before}\t{letters}"))?;
        let one = |l: &str| {
            let mut f = l.split('\t');
            Some((f.next()?.to_string(), f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        };
        Some(answer.lines().skip(1).filter_map(one).collect())
    }

    fn side(&mut self, ui: &mut Ui) {
        let t = ui.theme;
        ui.p.fill(Area::new(0.0, 0.0, SIDE, SIZE.1), 0.0, t.side);
        // the sign of the program
        let badge = Area::new(SIDE / 2.0 - 17.0, 20.0, 34.0, 34.0);
        ui.p.fill(badge, 10.0, Fill::Slant(t.mind.0, t.mind.1));
        ui.p.text(badge, "毫", Type::bold(18.0), Align::Center, Color::rgb(0xffffff));
        let at = Page::ALL.iter().position(|p| *p == self.page).unwrap_or(0);
        let y = ui.ease(id("side", 0), at as f32, 16.0);
        let row = |i: f32| Area::new(12.0, 82.0 + i * 74.0, SIDE - 24.0, 64.0);
        ui.p.fill(row(y), 14.0, t.card);
        for (i, page) in Page::ALL.into_iter().enumerate() {
            let (icon, name) = page.sign();
            let a = row(i as f32);
            let touch = ui.touch(id("page", i), a);
            let on = page == self.page;
            let color = if on { t.accent } else { t.dim.mix(t.text, touch.warm) };
            ui.p.icon(icon, a.x + a.w / 2.0, a.y + 25.0, 23.0, color);
            ui.say(Area::new(a.x, a.y + 40.0, a.w, 18.0), name.get(self.lang), Type::new(12.0), Align::Center, color);
            if touch.clicked && !on {
                self.open_page(page);
            }
        }
        // a sign that something is being built, where it disturbs nobody
        if self.work.is_busy() {
            let (x, y) = (SIDE / 2.0, SIZE.1 - 40.0);
            ui.part(Area::new(x - 14.0, y - 14.0, 28.0, 28.0), |ui| {
                ui.p.ring(x, y, 9.0, 2.5, ui.now as f32 * 1.4, 0.3, t.accent);
                ui.after(0.04);
            });
            const BUSY: Label = Label::new("正在生效", "正在生效", "Applying");
            ui.say(Area::new(0.0, y + 14.0, SIDE, 16.0), BUSY.get(self.lang), Type::new(11.0), Align::Center, t.dim);
        }
    }
    /// The name of the page and what it is for.
    fn head(&mut self, ui: &mut Ui) {
        let t = ui.theme;
        ui.say(Area::new(PAGE.x + 2.0, 26.0, 400.0, 32.0), self.page.sign().1.get(self.lang), Type::bold(22.0), Align::Left, t.text);
        ui.say(Area::new(PAGE.x + 2.0, 60.0, PAGE.w, 20.0), self.page.about().get(self.lang), Type::new(13.0), Align::Left, t.dim);
    }
    fn buttons(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let t = ui.theme;
        for (i, (icon, command)) in [(Icon::Minus, Command::Minimize), (Icon::X, Command::Close)].into_iter().enumerate() {
            let a = Area::new(SIZE.0 - 88.0 + i as f32 * 42.0, 6.0, 38.0, 30.0);
            let touch = ui.touch(id("window", i), a);
            let back = if i == 1 { t.bad } else { t.line };
            ui.p.fill(a, 8.0, back.fade(touch.warm));
            let (x, y) = a.center();
            let color = if i == 1 { t.dim.mix(Color::rgb(0xffffff), touch.warm) } else { t.dim };
            ui.p.icon(icon, x, y, 16.0, color);
            if touch.clicked {
                commands.push(command);
            }
        }
    }
    /// How far a page has come in, 0 to 1.
    fn arrive(&mut self, ui: &mut Ui) -> f32 {
        if self.since < 0.0 {
            self.since = ui.now;
        }
        let t = ((ui.now - self.since) / 0.16).clamp(0.0, 1.0) as f32;
        if t < 1.0 {
            ui.more();
        }
        if self.since == 0.0 { 1.0 } else { 1.0 - (1.0 - t).powi(3) }
    }
}

impl Scene for App {
    fn theme(&self) -> Theme {
        let base = if self.dark() { Theme::DARK } else { Theme::LIGHT };
        let accent = self.accent();
        // a scheme may have a color that cannot be read on this background
        let far = (accent.light() - base.card.light()).abs();
        let accent = if far > 0.25 { accent } else { base.accent };
        Theme { accent, soft: base.card.mix(accent, if base.dark { 0.24 } else { 0.1 }), ..base }
    }
    fn size(&self) -> (f32, f32) {
        SIZE
    }
    fn draw(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let t = ui.theme;
        ui.p.fill(Area::new(0.0, 0.0, SIZE.0, SIZE.1), 0.0, t.back);
        ui.deaf = self.above.is_some();
        self.side(ui);
        let here = self.arrive(ui);
        ui.p.opacity = here;
        self.head(ui);
        match self.page {
            Page::Look => self.look_page(ui),
            Page::Type => self.type_page(ui),
            Page::Learn => self.learn_page(ui),
            Page::Mind => self.mind_page(ui),
            Page::Backup => self.backup_page(ui),
        }
        ui.p.opacity = 1.0;
        if self.held && !ui.input.down {
            self.commit();
        }
        ui.deaf = false;
        if self.above.is_some() {
            self.draw_above(ui);
        }
        self.buttons(ui, commands);
        if ui.input.keys.contains(&Key::Escape) {
            match self.above.take() {
                Some(_) => ui.more(),
                None => commands.push(Command::Close),
            }
        }
        ui.show_hint();
        self.now = ui.now;
    }
    fn is_handle(&self, x: f32, y: f32) -> bool {
        (y < 40.0 || y < HEAD - 10.0 && x > SIDE) && !(y < 40.0 && x > SIZE.0 - 96.0) && self.above.is_none()
    }
    fn dragging(&mut self, on: bool) {
        self.dragging = on;
        if on && self.page != Page::Learn {
            self.open_page(Page::Learn);
        }
    }
    fn dropped(&mut self, files: Vec<PathBuf>) {
        if !files.is_empty() {
            self.open_page(Page::Learn);
            self.work.add(Job::Import(files));
        }
    }
    fn told(&mut self, text: &str) {
        match Page::from_name(text) {
            Some(p) => self.open_page(p),
            // somebody else has changed a setting
            None => self.control = Control::open(&self.ctx),
        }
    }
    fn settings_changed(&mut self) {
        self.previews.clear();
    }
    fn wait(&self) -> Option<Duration> {
        let often = self.page == Page::Mind || self.work.is_busy();
        often.then_some(Duration::from_millis(60))
    }
    fn tick(&mut self) -> bool {
        let busy = self.work.is_busy();
        let before = self.stats;
        if self.page == Page::Mind {
            self.ask(self.now);
        }
        // once more when it is done
        std::mem::replace(&mut self.busy, busy) || busy || self.stats != before
    }
    fn opened(&mut self, window: HWND) {
        self.window = window;
    }
}

/// 0xAABBGGRR, as a style has it.
pub(crate) fn from_style(c: i32) -> Color {
    let c = c as u32;
    Color(c & 0xff00_ff00 | c >> 16 & 0xff | (c & 0xff) << 16)
}

/// Letters that have been typed, and candidates; a mark of the network beside the first one if `lifted`.
pub(crate) fn shown(letters: &str, words: &[&str], lifted: bool) -> Shown {
    let mut c = Shown { preedit: Text::new(w(letters)), ..Default::default() };
    let n = c.preedit.str.len() as i32;
    let range = TextRange { start: 0, end: n, cursor: n };
    c.preedit.attributes = vec![TextAttribute { range, ty: TextAttributeType::Highlighted }];
    c.cinfo.candies = words.iter().map(|t| Text::new(w(t))).collect();
    c.cinfo.labels = (1..=words.len()).map(|i| Text::new(w(&i.to_string()))).collect();
    c.cinfo.comments = (0..words.len()).map(|i| Text::new(w(if i == 0 && lifted { "✦" } else { "" }))).collect();
    c.cinfo.is_last_page = true;
    c
}

/// The other windows of Windows that belong to a page: choosing files and folders.
impl App {
    pub(crate) fn choose_files(&mut self) {
        let endings: Vec<String> = doc_text::FORMATS.iter().flat_map(|f| f.endings).map(|e| format!("*.{e}")).collect();
        let all = endings.join(";");
        const NAME: Label = Label::new("文档", "文檔", "Documents");
        const ANY: Label = Label::new("所有文件", "所有檔案", "All files");
        let filters = [(NAME.get(self.lang).to_string(), all.as_str()), (ANY.get(self.lang).to_string(), "*.*")];
        let files = crate::shell::choose_files(self.window, &filters);
        if !files.is_empty() {
            self.work.add(Job::Import(files));
        }
    }
    pub(crate) fn user_folder(&self) -> PathBuf {
        self.ctx.dirs.user.clone()
    }
}

/// Says something to the window if there is one: the name of a page, or "reload" when somebody else has changed a setting.
pub fn tell_window(ctx: &Context, text: &str) -> bool {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::HSTRING;
    unsafe {
        let Ok(window) = FindWindowW(&HSTRING::from(ctx.window.as_str()), None) else { return false };
        // this process has been started by the user, so it may bring a window to the front, and may pass that on
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
        let data = COPYDATASTRUCT { dwData: 1, cbData: text.len() as u32, lpData: text.as_ptr() as *mut _ };
        SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), LPARAM(&raw const data as isize), SMTO_ABORTIFHUNG, 3000, None).0 != 0
    }
}

/// Opens the window, or brings the one that is open to the front. False if neither works.
pub fn show(ctx: &Context, page: Page, files: Vec<PathBuf>) -> bool {
    let began = Instant::now();
    let _only = loop {
        match crate::program::NamedMutex::create(&format!("{}Mutex", ctx.window)) {
            Some(mine) => break mine,
            None if tell_window(ctx, page.name()) => return true,
            // it is just opening or closing
            None if began.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(30)),
            None => return false,
        }
    };
    let lang = crate::text::ui_lang();
    let mut app = App::new(ctx, lang, page);
    app.dropped(files);
    const TITLE: Label = Label::new("Rust 小狼毫", "Rust 小狼毫", "Weasel for Rust");
    let locale = if lang == UiLang::Hant { "zh-tw" } else { "zh-cn" };
    run(&mut app, Frame::Window, &ctx.window, TITLE.get(lang), locale)
}
