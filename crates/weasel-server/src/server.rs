// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The engine thread's side of the server: port of `RimeWithWeasel.cpp` and of the message
//! dispatch in `WeaselServerImpl.cpp`. It lives on the thread that waits at the pipe, so a key
//! press needs no lock. Whatever concerns windows is an order to the `Desk`.
//!
//! The original keeps the look and the state that tips and tray icon show inside its window
//! object (`m_ui->style()`, `m_ui->status()`); here they are the fields `style` and `status`.
use crate::answer::{self, utf16};
use crate::log::Log;
use crate::days::Days;
use crate::maintenance::Maintenance;
use crate::place::Place;
use rime_core::engine::Engine;
use rime_core::env::Env;
use rime_core::gear::switches::state_label_by_name;
use rime_core::key;
use rime_core::schema::Schema;
use rime_core::session::Session;
use rime_core::sym;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};
use weasel_ipc::server::{ConnId, Handler};
use weasel_ipc::*;
use weasel_style::{AppOptions, Config, Label, Notifications};

/// Menu commands, numbered as in the original's `resource.h`.
pub mod command {
    pub const QUIT: u32 = 40001;
    pub const DEPLOY: u32 = 40002;
    pub const CHECK_UPDATE: u32 = 40003;
    pub const FORUM: u32 = 40004;
    pub const HOMEPAGE: u32 = 40005;
    pub const INSTALL_DIR: u32 = 40006;
    pub const USER_CONFIG: u32 = 40007;
    pub const SETTINGS: u32 = 40008;
    pub const WIKI: u32 = 40009;
    pub const DICT_MANAGEMENT: u32 = 40010;
    pub const SYNC: u32 = 40012;
    pub const ENABLE_ASCII: u32 = 40013;
    pub const DISABLE_ASCII: u32 = 40014;
    pub const LOG_DIR: u32 = 40016;
    /// Not in the original: what the user has typed wrong.
    pub const TYPING_ERRORS: u32 = 40101;
    /// Nor is this: texts of the user to learn from.
    pub const LEARN_TEXTS: u32 = 40102;
    /// What the network does.
    pub const MIND: u32 = 40103;
    pub const FULL_SHAPE: u32 = 40104;
    pub const HALF_SHAPE: u32 = 40105;
    pub const TRADITIONAL: u32 = 40106;
    pub const SIMPLIFIED: u32 = 40107;
    pub const RESTART: u32 = 40108;
    /// Opens the menu itself.
    pub const MENU: u32 = 40109;
}

/// Sessions nobody has asked for that long are given up, like `Session::kLifeSpan` in librime.
/// The user sees it: a program he returns to starts with fresh options.
const SESSION_LIFE_SPAN: Duration = Duration::from_secs(5 * 60);

/// A message next to the caret that goes away by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    pub context: Context,
    pub status: Status,
    pub style: UIStyle,
    /// The caret, if any program has reported one.
    pub position: Option<Rect>,
    pub milliseconds: u32,
}

/// What the tray icon depends on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    pub display: bool,
    pub disabled: bool,
    pub ascii_mode: bool,
    /// Icon files of the schema; empty for the built-in icons.
    pub chinese_icon: WString,
    pub ascii_icon: WString,
}

/// Where the menu is wanted, and what its switches show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuState {
    pub at: (i32, i32),
    pub ascii_mode: bool,
    pub full_shape: bool,
    pub traditional: bool,
}

/// The thread with the windows. No call may wait for it.
pub trait Desk {
    fn show_tip(&mut self, tip: Tip);
    fn hide_tip(&mut self);
    /// The caret has moved while a tip is on show.
    fn move_tip(&mut self, position: Rect);
    fn set_tray(&mut self, state: TrayState);
    /// A menu command that is not about the engine.
    fn command(&mut self, id: u32);
    /// Shows our menu next to this point of the screen.
    fn menu(&mut self, _state: MenuState) {}
}

/// One text service instance in some program.
struct Client {
    conn: ConnId,
    session: Session,
    style: UIStyle,
    /// The client has got `style`.
    synced: bool,
    /// As of the last answer.
    ascii_mode: bool,
    last_used: Instant,
    /// UTF-16 of the schema id, so that it is converted once.
    schema: (*const Schema, WString),
    /// It has been asked something since `Session::prepare`.
    unprepared: bool,
    /// The engine learns nothing, because the program has asked for that.
    secret: bool,
}
impl Client {
    /// The engine whose context counts: while the schema menu is open, that is the menu's.
    fn engine(&self) -> Rc<Engine> {
        self.session.active()
    }
}

/// `m_message_*`: the last thing an engine announced since the user interface was updated.
#[derive(Default)]
struct Note {
    kind: String,
    value: String,
    /// Survives later messages without a label: choosing one option of a group announces all
    /// of them, and only the chosen one has a label.
    label: String,
    option: String,
}

/// The look of sessions under one schema, computed once.
struct Look {
    style: UIStyle,
    notifications: Notifications,
}

pub struct Server {
    place: Arc<Place>,
    log: Arc<Log>,
    desk: Box<dyn Desk>,
    maintenance: Box<dyn Maintenance>,

    env: Option<Rc<Env>>,
    /// Input is suspended: files are being rebuilt.
    disabled: bool,
    /// Windows is about to end the process: nothing is opened any more.
    closed: bool,
    /// How many times in a row `initialize` has found files to rebuild.
    deployments: u32,
    clients: BTreeMap<u32, Client>,
    next_id: u32,
    /// Who typed last or has the focus; 0 for nobody.
    active: u32,
    /// Keeps dictionaries loaded and the user dictionary open between programs, and has typed
    /// something, so that the first key of the user finds everything in memory.
    _warm: Option<Session>,

    weasel: Config,
    app_options: AppOptions,
    base_style: UIStyle,
    looks: HashMap<String, Look>,
    dark: bool,
    global_ascii: bool,
    last_schema_id: String,
    notifications: Notifications,
    /// Milliseconds, 0 for no tips.
    tip_time: i32,

    note: Rc<RefCell<Note>>,
    adding_session: bool,
    style: UIStyle,
    status: Status,
    /// The schema that `status` names.
    status_schema: *const Schema,
    /// When the tip on show will be gone.
    tip_until: Option<Instant>,
    position: Option<Rect>,
    tray: Option<TrayState>,
    /// `style` has changed since `tray` was computed.
    style_is_new: bool,
    /// How many keys there have been, and how many microseconds they have taken.
    pub(crate) keys: (u64, u64),
    /// How much was typed on each day.
    pub(crate) days: Days,
    /// The mark of the network is shown beside words that it has brought to the first place.
    pub(crate) mark: bool,
}

impl Server {
    /// Does nothing yet; `initialize` opens the engine.
    pub fn new(place: Arc<Place>, log: Arc<Log>, desk: Box<dyn Desk>, maintenance: Box<dyn Maintenance>) -> Server {
        // Like the original: ids start at a value that depends on the process, so that a client
        // of an earlier server does not pass for one of ours.
        let pid = std::process::id().max(1);
        Server {
            place,
            log,
            desk,
            maintenance,
            env: None,
            disabled: true,
            closed: false,
            deployments: 0,
            clients: BTreeMap::new(),
            next_id: (pid << pid.leading_zeros()) + 1,
            active: 0,
            _warm: None,
            weasel: Config::default(),
            app_options: AppOptions::new(),
            base_style: UIStyle::default(),
            looks: HashMap::new(),
            dark: false,
            global_ascii: false,
            last_schema_id: String::new(),
            notifications: Notifications::default(),
            tip_time: 1200,
            note: Rc::default(),
            adding_session: false,
            style: UIStyle::default(),
            status: Status::default(),
            status_schema: std::ptr::null(),
            tip_until: None,
            position: None,
            tray: None,
            style_is_new: true,
            keys: (0, 0),
            days: Days::default(),
            mark: true,
        }
    }

    // ---- engine and configuration -----------------------------------------------------

    pub fn initialize(&mut self) {
        self.disabled = true; // until everything has worked out
        if self.closed || self.place.is_deployer_running() {
            return;
        }
        // files that are in use cannot be replaced
        self.release();
        self.days = Days::open(&self.place.dirs.user);
        let note = self.note.clone();
        let mut notify = |kind: &str, value: &str| note.borrow_mut().set(kind, value);
        let run = AssertUnwindSafe(|| self.maintenance.run(&self.place, &self.log, &mut notify));
        let deployed = catch_unwind(run).unwrap_or_else(|_| {
            // whatever it was, the files of the last deployment are still there
            self.log.write("internal error during maintenance");
            note.borrow_mut().set("deploy", "failure");
            true
        });
        // As in the original, a deployment leaves input disabled until a program asks for a
        // session, which gets here again and normally finds nothing left to do. With a file
        // dated in the future there is always something, so twice in a row is enough: the
        // original would refuse to work until that time has come.
        self.deployments = if deployed { self.deployments.saturating_add(1) } else { 0 };
        let ready = self.deployments != 1;
        self.weasel = rime_config::load_deployed(&self.place.dirs, "weasel").unwrap_or_default();
        self.notifications = Notifications::load(&self.weasel);
        self.dark = self.place.is_dark_mode();
        self.load_base_style();
        if let Some(global) = self.weasel.get_bool("global_ascii") {
            self.global_ascii = global;
        }
        self.tip_time = weasel_style::show_notifications_time(&self.weasel);
        self.mark = self.weasel.get_bool("show_network").unwrap_or(true);
        self.app_options = weasel_style::load_app_options(&self.weasel);
        self.last_schema_id.clear();

        let log = self.log.clone();
        let env = Env::new(self.place.dirs.clone(), move |m| log.write(m));
        if ready {
            let warm = self.new_session(&env);
            if catch_unwind(AssertUnwindSafe(|| warm.warm_up())).is_err() {
                self.log.write("internal error while warming up");
            }
            // the memory of a program that is asleep most of the time is the first to be taken away
            if !env.choosers().iter().all(|c| c.borrow().stay_in_memory()) {
                self.log.write("the language model may be moved out of memory");
            }
            self._warm = Some(warm);
        }
        self.env = Some(env);
        self.disabled = !ready;
    }

    /// Ends all sessions and lets go of every file.
    pub fn finalize(&mut self) {
        self.active = 0;
        self.disabled = true;
        self.release();
    }

    fn release(&mut self) {
        self.save_days(true);
        self.clients.clear();
        self._warm = None;
        self.looks.clear();
        self.status_schema = std::ptr::null();
        self.env = None;
    }

    fn save_days(&mut self, now: bool) {
        let done = if now { self.days.save() } else { self.days.save_sometimes() };
        if let Err(e) = done {
            self.log.write(&format!("cannot write down how much was typed: {e}"));
        }
    }

    /// For good: Windows shuts down and saving must not be undone by a program that still types.
    pub fn close(&mut self) {
        self.closed = true;
        self.finalize();
    }

    /// Works on the style of the last session, as in the original: a number that weasel.yaml
    /// does not mention keeps what that session's schema had set.
    fn load_base_style(&mut self) {
        weasel_style::load_ui_style(&self.weasel, &mut self.style, true, None);
        if self.dark
            && let Some(name) = self.weasel.get_string("style/color_scheme_dark")
        {
            weasel_style::update_ui_style_color(&self.weasel, &mut self.style, Some(&name));
        }
        self.base_style = self.style.clone();
        self.style_is_new = true;
        self.looks.clear();
    }

    /// Windows has switched between light and dark.
    pub fn update_color_theme(&mut self, dark: bool) {
        if self.env.is_none() {
            return;
        }
        self.dark = dark;
        self.load_base_style();
        let ids: Vec<u32> = self.clients.keys().copied().collect();
        for id in ids {
            self.load_schema_settings(id);
            self.load_app_inline_preedit(id);
            self.update_inline_preedit_status(id);
            if let Some(c) = self.clients.get_mut(&id) {
                c.ascii_mode = c.engine().get_option(sym!("ascii_mode"));
                c.synced = false;
            }
        }
        // The original takes an empty style when no program has the focus: tips without colors
        // and no tray icon until the next session starts. We stay with the look just loaded.
        self.style = self.clients.get(&self.active).map_or_else(|| self.base_style.clone(), |c| c.style.clone());
        self.style_is_new = true;
    }

    /// The settings program has written another look: takes it over without closing the engine.
    pub(crate) fn reload_look(&mut self) {
        let Some(weasel) = rime_config::load_deployed(&self.place.dirs, "weasel") else { return };
        self.weasel = weasel;
        self.notifications = Notifications::load(&self.weasel);
        self.tip_time = weasel_style::show_notifications_time(&self.weasel);
        self.mark = self.weasel.get_bool("show_network").unwrap_or(true);
        self.style = UIStyle::default();
        self.update_color_theme(self.place.is_dark_mode());
        self.refresh_tray();
    }
    pub(crate) fn env(&self) -> Option<&Rc<Env>> {
        self.env.as_ref()
    }
    /// 0: the program that was used last.
    pub(crate) fn engine_of(&self, id: u32) -> Option<Rc<Engine>> {
        self.clients.get(&if id == 0 { self.active } else { id }).map(|c| c.engine())
    }
    pub(crate) fn show_menu(&mut self, state: MenuState) {
        self.desk.menu(state);
    }

    fn new_session(&self, env: &Rc<Env>) -> Session {
        // Set when the session is complete: what an engine says while it is being made is
        // heard by nobody in the original either.
        let engine: Rc<OnceCell<Weak<Engine>>> = Rc::default();
        let (source, note) = (engine.clone(), self.note.clone());
        let session = Session::new(
            env,
            Rc::new(move |kind, value| {
                let Some(engine) = source.get().and_then(Weak::upgrade) else { return };
                let mut note = note.borrow_mut();
                note.set(kind, value);
                if kind == "option" {
                    let (name, state) = match value.strip_prefix('!') {
                        Some(name) => (name, 0),
                        None => (value, 1),
                    };
                    note.option = name.to_string();
                    let schema = engine.active_engine().schema();
                    if let Some(label) = state_label_by_name(&schema.config, name, state, false) {
                        note.label = label;
                    }
                }
            }),
        );
        let _ = engine.set(session.engine.weak());
        session
    }

    // ---- sessions ---------------------------------------------------------------------

    fn add_session(&mut self, conn: ConnId, app: &str) -> Response {
        if self.disabled {
            // try to resume service
            self.end_maintenance();
        }
        let Some(env) = self.env.clone().filter(|_| !self.disabled) else { return Response::default() };
        let session = self.new_session(&env);
        if self.global_ascii
            && let Some(first) = self.clients.values().next()
        {
            session.active().set_option("ascii_mode", first.ascii_mode);
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.clients.insert(id, Client {
            conn,
            session,
            style: self.base_style.clone(),
            synced: false,
            ascii_mode: false,
            last_used: Instant::now(),
            schema: (std::ptr::null(), WString::new()),
            unprepared: true,
            secret: false,
        });
        self.set_app_options(id, app);
        self.load_schema_settings(id);
        self.load_app_inline_preedit(id);
        self.update_inline_preedit_status(id);
        if let Some(c) = self.clients.get_mut(&id) {
            let e = c.engine();
            self.last_schema_id = e.schema().id.clone();
            c.ascii_mode = e.get_option(sym!("ascii_mode"));
            self.style = c.style.clone();
            self.style_is_new = true;
        }
        let mut answer = self.respond(id);
        self.adding_session = true;
        self.update_ui(id);
        self.adding_session = false;
        self.activate(id);
        answer.result = id;
        answer
    }

    /// Port of `_ReadClientInfo`: options for certain programs, e.g. ASCII mode in cmd.exe.
    fn set_app_options(&mut self, id: u32, app: &str) {
        let Some(c) = self.clients.get(&id) else { return };
        if !app.is_empty() {
            c.engine().set_property("client_app", app);
            for (name, value) in self.app_options.get(app).into_iter().flatten() {
                c.engine().set_option(name, *value);
            }
        }
        self.update_inline_preedit_status(id);
    }

    fn remove_session(&mut self, id: u32) {
        self.desk.hide_tip();
        if self.disabled {
            return;
        }
        self.clients.remove(&id);
        self.active = 0;
    }

    /// Port of `_LoadSchemaSpecificSettings`: a schema may bring its own look, icons and choice
    /// of notifications.
    fn load_schema_settings(&mut self, id: u32) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        let schema = c.engine().schema();
        let look = self.looks.entry(schema.id.clone()).or_insert_with(|| {
            let mut notifications = self.notifications.clone();
            notifications.load_schema(&schema.config);
            let dirs = &self.place.dirs;
            let icons: [&std::path::Path; 2] = [&dirs.user, &dirs.shared];
            let (weasel, base) = (Some(&self.weasel), &self.base_style);
            Look { style: weasel_style::load_schema_style(&schema.config, weasel, base, self.dark, &icons), notifications }
        });
        self.notifications = look.notifications.clone();
        self.style = look.style.clone();
        self.style_is_new = true;
        c.style = look.style.clone();
    }

    /// Port of `_LoadAppInlinePreeditSet`: the program's setting, else the schema's, else the
    /// general one.
    fn load_app_inline_preedit(&mut self, id: u32) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        let before = c.style.inline_preedit;
        let e = c.engine();
        let app = e.get_property("client_app");
        if let Some(&v) = self.app_options.get(&app).and_then(|o| o.get("inline_preedit")) {
            e.set_option("inline_preedit", v);
            c.style.inline_preedit = v;
        } else {
            let schema = e.schema();
            c.style.inline_preedit =
                schema.config.get_bool("style/inline_preedit").unwrap_or(self.base_style.inline_preedit);
        }
        if c.style.inline_preedit != before {
            self.update_inline_preedit_status(id);
        }
    }

    /// The caret is drawn either by the program or into the text, not twice.
    fn update_inline_preedit_status(&mut self, id: u32) {
        let Some(c) = self.clients.get(&id) else { return };
        let inline = c.style.inline_preedit;
        c.engine().set_option("inline_preedit", inline);
        c.engine().set_option("soft_cursor", !inline);
    }

    // ---- requests ---------------------------------------------------------------------

    /// Nothing is learned from what is typed into a password box or a private window of a browser. The original does not
    /// care, though its engine has an option for that. If the user has chosen that option himself, it stays as it is.
    fn keep_secret(&mut self, id: u32, secret: bool) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        let engine = &c.session.engine;
        if secret != c.secret && (c.secret || !engine.get_option(sym!("private_mode"))) {
            // nobody has to be told
            let note = self.note.take();
            engine.set_option("private_mode", secret);
            self.note.replace(note);
            c.secret = secret;
        }
    }

    /// `before` is what the document has before the caret, if the program tells.
    fn process_key(&mut self, id: u32, k: KeyEvent, before: Option<&str>) -> Response {
        let Some(c) = self.clients.get_mut(&id) else { return Response::default() };
        let modifier = expand_modifiers(k.mask);
        // Between two words the user may have gone anywhere, so what was known before the last one
        // does not count for the next one. Letting go of a key and pressing Shift move nothing.
        let moves_nothing = modifier & key::RELEASE != 0 || matches!(k.keycode, 0 | 0xffe1..=0xffee);
        if before.is_some() || !(moves_nothing || c.engine().is_composing()) {
            c.session.set_text_before(before);
        }
        let types_ascii = c.engine().get_option(sym!("ascii_mode"));
        let handled = c.session.process_key(key::KeyEvent::new(k.keycode, modifier));
        // no words are needed in ASCII mode, but the key that begins or ends it counts
        c.unprepared |= !(types_ascii && c.engine().get_option(sym!("ascii_mode")));
        if !handled && modifier & key::RELEASE == 0 {
            let back_to_commands = k.keycode == key::XK_Escape
                || (modifier & key::CONTROL != 0 && matches!(k.keycode, 0x63 /* c */ | 0x43 /* C */ | 0x5b /* [ */));
            if back_to_commands {
                let e = c.engine();
                if e.get_option(sym!("vim_mode")) && !e.get_option(sym!("ascii_mode")) {
                    e.set_option("ascii_mode", true);
                }
            }
        }
        let mut answer = self.respond(id);
        self.update_ui(id);
        self.activate(id);
        answer.result = handled as u32;
        answer
    }

    fn edit(&mut self, id: u32, f: impl FnOnce(&Session)) -> Response {
        let Some(c) = self.clients.get_mut(&id) else { return Response::default() };
        f(&c.session);
        c.unprepared = true;
        self.update_ui(id);
        self.activate(id);
        self.state(id)
    }

    /// A click or the wheel. The original answers a selection with nothing, and its text
    /// service then presses a key without meaning to fetch the result; ours takes it from here.
    fn pick(&mut self, id: u32, f: impl FnOnce(&Session) -> bool) -> Response {
        let Some(c) = self.clients.get_mut(&id) else { return Response::default() };
        let done = f(&c.session);
        c.unprepared = true;
        let mut answer = self.respond(id);
        self.update_ui(id);
        answer.result = done as u32;
        answer
    }

    /// Whose turn it is. Nobody else keeps what its user had on the screen.
    fn activate(&mut self, id: u32) {
        if self.active != id {
            self.clients.iter().filter(|c| *c.0 != id).for_each(|(_, c)| c.session.set_text_before(None));
            self.active = id;
        }
    }

    /// `id` has lost the focus. Somebody else may have got it already.
    fn focus_out(&mut self, id: u32) {
        self.desk.hide_tip();
        if let Some(c) = self.clients.get(&id) {
            c.session.set_text_before(None);
        }
        self.active = 0;
        if !self.disabled {
            self.clients.retain(|_, c| c.last_used.elapsed() < SESSION_LIFE_SPAN);
        }
    }

    fn update_position(&mut self, id: u32, rc: Rect) {
        // the original's message has no room for the width
        let rc = Rect { right: rc.left.saturating_add(6), ..rc };
        self.position = Some(rc);
        if self.is_tip_on_show() {
            self.desk.move_tip(rc);
        }
        if !self.disabled && self.active != id && self.clients.contains_key(&id) {
            self.update_ui(id);
            self.activate(id);
        }
    }

    pub fn start_maintenance(&mut self) {
        self.finalize();
        self.update_ui(0);
    }

    pub fn end_maintenance(&mut self) {
        if self.disabled {
            self.initialize();
            self.update_ui(0);
        }
        self.clients.clear();
    }

    /// What the engine has noted about typing errors is in the file after this.
    pub fn write_down_errors(&self) {
        self.env.iter().flat_map(|e| e.choosers()).for_each(|c| c.borrow_mut().write_down());
    }

    /// `id` = 0: not from a program with a session, e.g. from the tray menu.
    pub fn set_option(&mut self, id: u32, name: &str, value: bool) {
        if id == 0 && self.global_ascii && name == "ascii_mode" {
            for c in self.clients.values_mut() {
                c.last_used = Instant::now();
                c.engine().set_option(name, value);
            }
        } else if let Some(c) = self.clients.get(&if id == 0 { self.active } else { id }) {
            c.engine().set_option(name, value);
        }
        self.update_ui(if id == 0 { self.active } else { id });
    }

    fn tray_command(&mut self, id: u32, command: u32) -> Response {
        match command {
            command::ENABLE_ASCII | command::DISABLE_ASCII => {
                self.set_option(id, "ascii_mode", command == command::ENABLE_ASCII);
                return self.state(id);
            }
            _ => self.desk.command(command),
        }
        Response::default()
    }

    // ---- answers ----------------------------------------------------------------------

    fn status_of(c: &mut Client) -> Status {
        let e = c.engine();
        let schema = e.schema();
        if c.schema.0 != Rc::as_ptr(&schema) {
            c.schema = (Rc::as_ptr(&schema), utf16(&schema.id));
        }
        Status {
            // The original does not tell the name; nobody at the other end shows it.
            schema_name: WString::new(),
            schema_id: c.schema.1.clone(),
            ascii_mode: e.get_option(sym!("ascii_mode")),
            composing: e.is_composing(),
            disabled: false,
            full_shape: e.get_option(sym!("full_shape")),
            ty: IconType::Schema,
        }
    }

    /// Everything there is to know about a session, including text to insert.
    fn respond(&mut self, id: u32) -> Response {
        let Some(c) = self.clients.get_mut(&id) else { return Response::default() };
        let mut answer = Response::default();
        let (days, secret) = (&mut self.days, c.secret);
        c.session.take_commit_with(|text| {
            answer.commit = Some(utf16(text));
            if !secret {
                days.add(crate::days::today(), text);
            }
        });
        let status = Self::status_of(c);
        let ascii_mode = status.ascii_mode;
        let spread = self.global_ascii && c.ascii_mode != ascii_mode;
        c.ascii_mode = ascii_mode;
        let view = c.session.context();
        answer.cinfo = view.menu.as_ref().filter(|m| !m.candidates.is_empty()).map(answer::candidate_info);
        if self.mark
            && let (Some(info), Some(env)) = (&mut answer.cinfo, &self.env)
        {
            crate::calls::mark_lifted(info, view.menu.as_ref(), env);
        }
        if status.composing {
            answer.preedit = Some(answer::preedit(&view, answer.cinfo.as_ref(), &c.style));
        }
        answer.status = Some(status);
        answer.inline_preedit = c.style.inline_preedit;
        if !c.synced {
            answer.style = Some(Box::new(c.style.clone()));
            c.synced = true;
        }
        if spread {
            for (_, c) in self.clients.iter_mut().filter(|c| *c.0 != id) {
                c.last_used = Instant::now();
                c.engine().set_option("ascii_mode", ascii_mode);
            }
        }
        answer
    }

    /// For requests the original answers without any content: the state only. A pending commit
    /// stays for the next real answer.
    fn state(&mut self, id: u32) -> Response {
        Response { status: self.clients.get_mut(&id).map(Self::status_of), ..Default::default() }
    }

    // ---- tips and tray icon -----------------------------------------------------------

    /// Port of `_UpdateUI`. Without news, the original empties and hides its window at every
    /// key; ours is hidden already unless a tip is on show, and that one stays.
    fn update_ui(&mut self, id: u32) {
        if id == 0 {
            self.status.disabled = self.disabled;
        }
        let mut context = Context::default();
        self.read_status(id, &mut context);
        if let Some(c) = self.clients.get_mut(&id) {
            if c.engine().get_option(sym!("inline_preedit")) {
                c.style.client_caps |= INLINE_PREEDIT_CAPABLE;
            } else {
                c.style.client_caps &= !INLINE_PREEDIT_CAPABLE;
            }
        }
        if !self.note.borrow().kind.is_empty() {
            let note = self.note.take();
            self.announce(note, context);
        }
        self.refresh_tray();
    }

    /// Port of `_GetStatus`; notices when another schema has become current.
    fn read_status(&mut self, id: u32, context: &mut Context) {
        let Some(c) = self.clients.get_mut(&id) else { return };
        let e = c.engine();
        let schema = e.schema();
        self.status.ascii_mode = e.get_option(sym!("ascii_mode"));
        self.status.composing = e.is_composing();
        self.status.disabled = false;
        self.status.full_shape = e.get_option(sym!("full_shape"));
        if self.status_schema != Rc::as_ptr(&schema) {
            self.status_schema = Rc::as_ptr(&schema);
            self.status.schema_name = utf16(&schema.name);
            self.status.schema_id = utf16(&schema.id);
        }
        if schema.id == self.last_schema_id {
            return;
        }
        c.synced = false;
        self.last_schema_id = schema.id.clone();
        if schema.id == ".default" {
            return; // the schema menu
        }
        let before = c.style.inline_preedit;
        self.load_schema_settings(id);
        self.load_app_inline_preedit(id);
        if self.clients.get(&id).is_some_and(|c| c.style.inline_preedit != before) {
            self.update_inline_preedit_status(id);
        }
        if let Some(c) = self.clients.get(&id) {
            self.style = c.style.clone();
            self.style_is_new = true;
        }
        if self.notifications.lists("schema") && self.tip_time > 0 {
            context.aux.str = self.status.schema_name.clone();
            self.show_tip(context.clone());
        }
    }

    /// Port of `_ShowMessage`: shows what an engine has announced, if the user wants to know.
    fn announce(&mut self, note: Note, mut context: Context) {
        if note.value.is_empty() {
            return;
        }
        let mut icon_only = false;
        match note.kind.as_str() {
            "deploy" => {
                if let Some(text) = deployment_text(&note.value) {
                    context.aux.str = w(text.get(self.place.lang));
                }
            }
            "schema" => context.aux.str = self.status.schema_name.clone(),
            "option" => {
                self.status.ty = IconType::Schema;
                match note.value.as_str() {
                    "ascii_mode" | "!ascii_mode" => icon_only = true,
                    _ => context.aux.str = utf16(&note.label),
                }
                if matches!(note.value.as_str(), "full_shape" | "!full_shape") {
                    self.status.ty = IconType::FullShape;
                }
            }
            _ => {}
        }
        if !icon_only && self.is_tip_on_show() {
            return;
        }
        if (!self.adding_session && self.notifications.shows(&note.option)) || note.kind == "deploy" {
            self.show_tip(context);
        }
    }

    fn show_tip(&mut self, context: Context) {
        if self.tip_time == 0 {
            return;
        }
        let milliseconds = self.tip_time as u32;
        self.tip_until = Some(Instant::now() + Duration::from_millis(milliseconds as u64));
        self.desk.show_tip(Tip {
            context,
            status: self.status.clone(),
            style: self.style.clone(),
            position: self.position,
            milliseconds,
        });
    }

    /// `IsCountingDown`, without asking the other thread. Like there, a tip that was hidden
    /// early still counts until its time is over.
    fn is_tip_on_show(&mut self) -> bool {
        match self.tip_until {
            Some(t) if Instant::now() < t => true,
            Some(_) => {
                self.tip_until = None;
                false
            }
            None => false,
        }
    }

    fn refresh_tray(&mut self) {
        let same = self.tray.as_ref().is_some_and(|t| {
            t.disabled == self.status.disabled && t.ascii_mode == self.status.ascii_mode && !self.style_is_new
        });
        if same {
            return;
        }
        self.style_is_new = false;
        let state = TrayState {
            display: self.style.display_tray_icon,
            disabled: self.status.disabled,
            ascii_mode: self.status.ascii_mode,
            chinese_icon: self.style.current_zhung_icon.clone(),
            ascii_icon: self.style.current_ascii_icon.clone(),
        };
        if self.tray.as_ref() != Some(&state) {
            self.tray = Some(state.clone());
            self.desk.set_tray(state);
        }
    }

    /// For tests: what the engine of a session takes for the text before the caret, and whether it
    /// has still to get ready for the next key.
    #[doc(hidden)]
    pub fn inspect(&self, id: u32) -> Option<(String, bool)> {
        self.clients.get(&id).map(|c| (c.session.engine.text_before(0, TextBefore::MAX), c.unprepared))
    }

    /// The tray icon as it is after start, before any program has shown up.
    pub fn show_initial_state(&mut self) {
        self.refresh_tray();
    }

    // ---- dispatch ---------------------------------------------------------------------

    fn dispatch(&mut self, conn: ConnId, m: Message) -> Response {
        // A session belongs to the connection it was started on: no program can listen to
        // another one's by guessing a number.
        let known = self.clients.get_mut(&m.session).filter(|c| c.conn == conn).map(|c| c.last_used = Instant::now());
        let id = if known.is_some() { m.session } else { 0 };
        // left over from before a deployment; 0 stands for the command line and the like
        let stranger = m.session != id;
        match m.request {
            Request::Echo => Response { result: if self.disabled { 0 } else { id }, ..Default::default() },
            Request::StartSession { client_app } => self.add_session(conn, &client_app.to_lowercase()),
            Request::EndSession => {
                self.remove_session(id);
                Response::default()
            }
            Request::ProcessKeyEvent(k) => self.timed(|s| s.process_key(id, k, None)),
            Request::ProcessKeyEventAfter { key, before } => {
                self.keep_secret(id, before.is_secret());
                self.timed(|s| s.process_key(id, key, (!before.is_secret()).then_some(&*before)))
            }
            Request::ShutdownServer => {
                self.desk.command(command::QUIT);
                Response::default()
            }
            Request::FocusIn { .. } => self.edit(id, |_| {}),
            Request::FocusOut => {
                self.focus_out(id);
                Response::default()
            }
            Request::UpdateInputPosition(rc) => {
                self.update_position(id, rc);
                Response::default()
            }
            Request::StartMaintenance => {
                self.start_maintenance();
                Response::default()
            }
            Request::EndMaintenance => {
                self.end_maintenance();
                Response::default()
            }
            Request::CommitComposition => self.edit(id, |s| _ = s.commit_composition()),
            Request::ClearComposition => self.edit(id, |s| s.clear_composition()),
            Request::TrayCommand(command::ENABLE_ASCII | command::DISABLE_ASCII) | Request::SetOption { .. }
                if stranger =>
            {
                Response::default()
            }
            Request::TrayCommand(command) => self.tray_command(id, command),
            Request::SelectCandidateOnCurrentPage(i) => {
                self.pick(id, |s| s.select_candidate_on_current_page(i as usize))
            }
            Request::HighlightCandidateOnCurrentPage(i) => {
                self.pick(id, |s| s.highlight_candidate_on_current_page(i as usize))
            }
            Request::ChangePage { backward } => self.pick(id, |s| s.change_page(backward)),
            Request::SetOption { name, value } => {
                self.set_option(id, &name, value);
                self.state(id)
            }
            Request::Call(text) => {
                let answer = self.call(id, &text);
                Response { result: answer.is_some() as u32, commit: answer.map(|t| utf16(&t)), ..Default::default() }
            }
        }
    }

    /// One broken session must not take the input method away from all programs. It is not
    /// dropped, since its parts may be in the middle of something. 0: it happened while the session
    /// was being made.
    fn give_up(&mut self, conn: ConnId, session: u32) {
        self.log.write("internal error; the session is given up");
        self.adding_session = false;
        let id = match session {
            0 => self.clients.iter().rev().find(|c| c.1.conn == conn).map(|c| *c.0),
            id => Some(id),
        };
        if let Some(c) = id.and_then(|id| self.clients.remove(&id)) {
            std::mem::forget(c);
        }
    }
}

impl Note {
    fn set(&mut self, kind: &str, value: &str) {
        self.kind.clear();
        self.kind.push_str(kind);
        self.value.clear();
        self.value.push_str(value);
    }
}

fn deployment_text(value: &str) -> Option<Label> {
    Some(match value {
        "start" => Label::new("正在部署 RIME", "正在部署 RIME", "Deploying RIME"),
        "success" => Label::new("部署完成", "部署完成", "Deployed"),
        "failure" => Label::new(
            r"有错误，请查看日志 %TEMP%\rime.weasel-rs\rime.weasel-rs.INFO.*",
            r"有錯誤，請查看日誌 %TEMP%\rime.weasel-rs\rime.weasel-rs.INFO.*",
            r"There is an error, please check the logs %TEMP%\rime.weasel-rs\rime.weasel-rs.INFO.*",
        ),
        _ => return None,
    })
}

impl Handler for Server {
    fn on_message(&mut self, conn: ConnId, m: Message) -> Response {
        let session = m.session;
        catch_unwind(AssertUnwindSafe(|| self.dispatch(conn, m))).unwrap_or_else(|_| {
            self.give_up(conn, session);
            Response::default()
        })
    }

    fn after_answer(&mut self, conn: ConnId) -> bool {
        let Some((&id, c)) = self.clients.iter_mut().find(|(_, c)| c.conn == conn && c.unprepared) else {
            self.save_days(false);
            return false;
        };
        match catch_unwind(AssertUnwindSafe(|| c.session.prepare())) {
            Ok(more) => {
                c.unprepared = more;
                more
            }
            Err(_) => {
                self.give_up(conn, id);
                false
            }
        }
    }

    /// The original keeps the sessions of programs that crashed until they are stale.
    fn on_disconnect(&mut self, conn: ConnId) {
        let active = self.active;
        self.clients.retain(|_, c| c.conn != conn);
        if active != 0 && !self.clients.contains_key(&active) {
            self.desk.hide_tip();
            self.active = 0;
        }
    }
}
