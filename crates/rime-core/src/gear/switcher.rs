// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of switcher.{h,cc}: the schema menu (Ctrl+` or F4) and the memory of the last schema.
//! It has an engine of its own that never commits anything.
use crate::composition::*;
use crate::engine::*;
use crate::gear;
use crate::key::{self, KeyEvent};
use crate::menu_builder::MenuBuilder;
use crate::schema::Schema;
use crate::sym;
use crate::translation::BoxTranslation;
use rime_config::{Config, Item};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};

pub struct Switcher {
    /// Holds the menu as a composition.
    pub engine: Rc<Engine>,
    attached: Weak<Engine>,
    user_config: Rc<RefCell<Config>>,
    caption: String,
    hotkeys: Vec<KeyEvent>,
    save_options: BTreeSet<String>,
    fold_options: bool,
    fix_schema_list_order: bool,
    processors: OnceCell<Vec<Rc<dyn Processor>>>,
    translators: OnceCell<Vec<Rc<dyn Translator>>>,
    active: Cell<bool>,
    listener: OnceCell<Rc<dyn Listener>>,
}

struct Quiet;
impl Sink for Quiet {
    fn commit(&self, _: &str) {}
    fn message(&self, _: &str, _: &str) {}
}
struct OnSelect(Weak<Switcher>);
impl Listener for OnSelect {
    fn on_event(&self, engine: &Engine, _: Event) {
        let Some(s) = self.0.upgrade() else { return };
        if let Some(c) = engine.selected_candidate().and_then(|c| c.command.clone()) {
            c.apply(&s);
        }
    }
}

/// Entries of `schema_list` whose `case` conditions are met, until `f` returns false. Returns
/// how many were seen.
pub fn for_each_schema_list_entry(config: &Config, mut f: impl FnMut(&str) -> bool) -> usize {
    let entry = |item: &Item| -> Option<String> {
        let schema = item.get("schema").as_str()?.to_string();
        for condition in item.get("case").as_list().unwrap_or_default() {
            if let Some(path) = condition.as_str()
                && config.get_bool(path) != Some(true)
            {
                return None;
            }
        }
        Some(schema)
    };
    let mut n = 0;
    for schema in config.get_list("schema_list").unwrap_or_default().iter().filter_map(entry) {
        n += 1;
        if !f(&schema) {
            break;
        }
    }
    n
}

impl Switcher {
    pub fn new(attached: &Rc<Engine>) -> Rc<Switcher> {
        let engine = Engine::new_passive(attached.env.clone(), Rc::new(Quiet));
        engine.set_option("dumb", true); // not going to commit anything
        let schema = engine.schema();
        let c = &schema.config;
        let s = Rc::new(Switcher {
            attached: Rc::downgrade(attached),
            user_config: attached.env.user_config(),
            caption: c.get_string("switcher/caption").filter(|s| !s.is_empty()).unwrap_or_else(|| ":-)".into()),
            hotkeys: gear::commons::strings(c.get_list("switcher/hotkeys"))
                .iter()
                .map(|k| KeyEvent::parse(k).unwrap_or_default())
                .collect(),
            save_options: gear::commons::strings(c.get_list("switcher/save_options")).into_iter().collect(),
            fold_options: c.get_bool("switcher/fold_options").unwrap_or(false),
            fix_schema_list_order: c.get_bool("switcher/fix_schema_list_order").unwrap_or(false),
            processors: OnceCell::new(),
            translators: OnceCell::new(),
            active: Cell::new(false),
            listener: OnceCell::new(),
            engine: engine.clone(),
        });
        engine.set_host(&s);
        let l: Rc<dyn Listener> = Rc::new(OnSelect(Rc::downgrade(&s)));
        engine.subscribe(EventKind::Select, Rc::downgrade(&l));
        let _ = s.listener.set(l);
        let processors = ["key_binder", "selector"].iter().filter_map(|k| gear::create_processor(&Ticket::new(&engine, "", k)));
        let _ = s.processors.set(processors.collect());
        let translators =
            ["schema_list_translator", "switch_translator"].iter().filter_map(|k| gear::create_translator(&Ticket::new(&engine, "", k)));
        let _ = s.translators.set(translators.collect());
        s
    }
    pub fn attached_engine(&self) -> Option<Rc<Engine>> {
        self.attached.upgrade()
    }
    /// user.yaml
    pub fn user_config(&self) -> &Rc<RefCell<Config>> {
        &self.user_config
    }
    pub fn active(&self) -> bool {
        self.active.get()
    }
    pub fn is_auto_save(&self, option: &str) -> bool {
        self.save_options.contains(option)
    }
    pub fn restore_saved_options(&self) {
        let Some(e) = self.attached_engine() else { return };
        for name in &self.save_options {
            let value = self.user_config.borrow().get_bool(&format!("var/option/{name}"));
            if let Some(v) = value {
                e.set_option(name, v);
            }
        }
    }
    pub fn set_active_schema(&self, schema_id: &str) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut c = self.user_config.borrow_mut();
        c.set_string("var/previously_selected_schema", schema_id);
        c.set_int(&format!("var/schema_access_time/{schema_id}"), now as i32);
        // persist recently used schema and options that have changed
        c.save();
    }
    /// The schema a new session starts with.
    pub fn create_schema(&self) -> Option<Rc<Schema>> {
        let previous = (!self.fix_schema_list_order)
            .then(|| self.user_config.borrow().get_string("var/previously_selected_schema"))
            .flatten()
            .unwrap_or_default();
        let mut recent = String::new();
        for_each_schema_list_entry(&self.engine.schema().config, |id| {
            if previous.is_empty() || previous == id {
                recent = id.to_string();
                return false;
            }
            if recent.is_empty() {
                recent = id.to_string();
            }
            true
        });
        (!recent.is_empty()).then(|| self.engine.env.schema(&recent))
    }
    pub fn select_next_schema(self: &Rc<Self>) {
        let Some(t) = self.translators.get().and_then(|t| t.first()) else { return };
        let mut m = MenuBuilder::new();
        if let Some(t) = t.query(&self.engine, "", &Segment::default()) {
            m.add_translation(t);
        }
        let menu = m.finish();
        if menu.prepare(2) < 2 {
            return;
        }
        if let Some(c) = menu.get(1).and_then(|c| c.command.clone()) {
            c.apply(self);
        }
    }
    pub fn refresh_menu(&self) {
        let segment = {
            let mut comp = self.engine.composition.borrow_mut();
            if comp.is_empty() {
                let mut seg = Segment::new(0, 0); // empty range
                seg.prompt = self.caption.as_str().into();
                comp.add_segment(seg);
            }
            comp.last().cloned().unwrap_or_default()
        };
        let mut m = MenuBuilder::new();
        for t in self.translators.get().into_iter().flatten() {
            let t: Option<BoxTranslation> = t.query(&self.engine, "", &segment);
            if let Some(t) = t {
                m.add_translation(t);
            }
        }
        let menu = m.finish();
        if let Some(s) = self.engine.composition.borrow_mut().last_mut() {
            s.menu = Some(menu);
        }
    }
    fn activate(&self) {
        self.engine.set_option("_fold_options", self.fold_options);
        self.refresh_menu();
        if let Some(e) = self.attached_engine() {
            e.set_active_engine(Some(self.engine.clone()));
        }
        self.active.set(true);
    }
    fn leave(&self) {
        self.active.set(false);
        if let Some(e) = self.attached_engine() {
            e.set_active_engine(None);
        }
    }
    pub fn deactivate(&self) {
        self.leave();
        self.engine.clear();
    }
    pub fn deactivate_and_apply(&self, apply: impl FnOnce()) {
        self.leave();
        apply();
        self.engine.clear();
    }
    fn highlight_next_schema(&self) {
        let Some((menu, mut index)) =
            self.engine.composition.borrow().last().and_then(|s| Some((s.menu.clone()?, s.selected_index)))
        else {
            return;
        };
        loop {
            index += 1;
            if menu.prepare(index + 1) <= index {
                index = 0; // passed the end; rewind
                break;
            }
            if menu.get(index).is_some_and(|c| c.ty.get() == sym!("schema")) {
                break;
            }
        }
        if let Some(s) = self.engine.composition.borrow_mut().last_mut() {
            s.selected_index = index;
            s.tags.insert(sym!("paging"));
        }
    }
}

impl Processor for Switcher {
    fn process_key_event(&self, _: &Engine, key: &KeyEvent) -> ProcessResult {
        if self.hotkeys.contains(key) {
            if !self.active() {
                self.activate();
            } else {
                self.highlight_next_schema();
            }
            return ProcessResult::Accepted;
        }
        if !self.active() {
            return ProcessResult::Noop;
        }
        for p in self.processors.get().into_iter().flatten() {
            match p.process_key_event(&self.engine, key) {
                ProcessResult::Noop => {}
                r => return r,
            }
        }
        if key.release() || key.ctrl() || key.alt() {
            return ProcessResult::Accepted;
        }
        match key.keycode {
            key::XK_space | key::XK_Return => _ = self.engine.confirm_current_selection(),
            key::XK_Escape => self.deactivate(),
            _ => {}
        }
        ProcessResult::Accepted
    }
}
