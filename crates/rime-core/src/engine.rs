// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of context.{h,cc}, engine.{h,cc} and ticket.
//!
//! The C++ `Context` and `Engine` point at each other and talk through signals. Here one
//! `Engine` owns the context data; everything is interior-mutable and single-threaded, so a
//! component may freely call back into the engine while it is being called (as in the C++).
//! Rule for components: never hold a `borrow()` of your own or the engine's cells across a
//! call that can trigger a notification.
use crate::candidate::*;
use crate::composition::*;
use crate::env::Env;
use crate::gear::switcher::Switcher;
use crate::key::KeyEvent;
use crate::menu_builder;
use crate::schema::Schema;
use crate::sym;
use crate::sym::Sym;
use crate::translation::BoxTranslation;
use rime_config::Item;
use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::{Rc, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessResult {
    /// Do the default thing; stop asking other processors.
    Rejected,
    /// Consumed.
    Accepted,
    /// Leave it to the next processor.
    Noop,
}

pub trait Processor {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult;
}
pub trait Segmentor {
    /// Returns false to end the round.
    fn proceed(&self, engine: &Engine, segmentation: &mut Composition) -> bool;
}
pub trait Translator {
    fn query(&self, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation>;
    /// Called when there is time, to get ready for the next key.
    fn prepare(&self, _engine: &Engine) -> bool {
        false
    }
}
pub trait Filter {
    /// `candidates` are the ones already in the menu.
    fn apply(&self, engine: &Engine, translation: BoxTranslation, candidates: &CandidateList) -> BoxTranslation;
    fn applies_to_segment(&self, _segment: &Segment) -> bool {
        true
    }
}
pub trait Formatter {
    fn format(&self, engine: &Engine, text: &mut String);
}

/// The signals of the C++ `Context`.
#[derive(Clone, Copy)]
pub enum Event<'a> {
    Commit,
    Select,
    Update,
    Delete,
    Abort,
    OptionUpdate(&'a str),
    PropertyUpdate(&'a str),
    UnhandledKey(&'a KeyEvent),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Commit,
    Select,
    Update,
    Delete,
    Abort,
    OptionUpdate,
    PropertyUpdate,
    UnhandledKey,
}
pub trait Listener {
    fn on_event(&self, engine: &Engine, event: Event);
}

/// What a component is created from: `klass@name_space`.
pub struct Ticket<'a> {
    pub engine: &'a Engine,
    pub schema: Rc<Schema>,
    pub name_space: String,
    pub klass: String,
}
impl<'a> Ticket<'a> {
    pub fn new(engine: &'a Engine, name_space: &str, prescription: &str) -> Ticket<'a> {
        let (klass, ns) = prescription.split_once('@').unwrap_or((prescription, name_space));
        Ticket { engine, schema: engine.schema(), name_space: ns.to_string(), klass: klass.to_string() }
    }
    /// "name_space/key"
    pub fn path(&self, key: &str) -> String {
        format!("{}/{}", self.name_space, key)
    }
}

enum Condition {
    Option { name: Sym, expected: bool },
    AllOf(Vec<Condition>),
    AnyOf(Vec<Condition>),
    NoneOf(Vec<Condition>),
}
impl Condition {
    fn parse(item: &Item, depth: usize) -> Option<Condition> {
        if depth > 32 {
            return None;
        }
        if let Some(s) = item.as_str() {
            let (name, expected) = match s.strip_prefix('!') {
                Some(rest) => (rest, false),
                None => (s, true),
            };
            return (!name.is_empty()).then(|| Condition::Option { name: Sym::new(name), expected });
        }
        let map = item.as_map()?;
        if map.has_key("option") {
            let name = item.get("option");
            let expected = item.get("value").as_bool()?;
            let name = name.as_str().filter(|s| !s.is_empty() && map.len() == 2)?;
            return Some(Condition::Option { name: Sym::new(name), expected });
        }
        let op = ["all_of", "any_of", "none_of"].into_iter().find(|k| map.has_key(*k))?;
        let list = item.get(op);
        let list = list.as_list().filter(|l| !l.is_empty() && map.len() == 1)?;
        let children = list.iter().map(|c| Condition::parse(c, depth + 1)).collect::<Option<Vec<_>>>()?;
        Some(match op {
            "all_of" => Condition::AllOf(children),
            "any_of" => Condition::AnyOf(children),
            _ => Condition::NoneOf(children),
        })
    }
    fn eval(&self, e: &Engine) -> bool {
        match self {
            Condition::Option { name, expected } => e.get_option(*name) == *expected,
            Condition::AllOf(c) => c.iter().all(|c| c.eval(e)),
            Condition::AnyOf(c) => c.iter().any(|c| c.eval(e)),
            Condition::NoneOf(c) => !c.iter().any(|c| c.eval(e)),
        }
    }
}

struct Entry<T: ?Sized> {
    component: Rc<T>,
    condition: Option<Condition>,
    enabled: Cell<bool>,
}
impl<T: ?Sized> Entry<T> {
    fn refresh(&self, e: &Engine) {
        if let Some(c) = &self.condition {
            self.enabled.set(c.eval(e));
        }
    }
}

#[derive(Default)]
struct Components {
    processors: Vec<Entry<dyn Processor>>,
    segmentors: Vec<Entry<dyn Segmentor>>,
    translators: Vec<Entry<dyn Translator>>,
    filters: Vec<Entry<dyn Filter>>,
    formatters: Vec<Rc<dyn Formatter>>,
    post_processors: Vec<Rc<dyn Processor>>,
}

#[derive(Clone, Debug)]
pub struct CommitRecord {
    pub ty: Sym,
    pub text: Str,
}
/// The last 20 things that went into the document.
#[derive(Default)]
pub struct CommitHistory(pub VecDeque<CommitRecord>);
impl CommitHistory {
    pub fn push(&mut self, ty: Sym, text: impl Into<Str>) {
        self.0.push_back(CommitRecord { ty, text: text.into() });
        if self.0.len() > 20 {
            self.0.pop_front();
        }
    }
    fn push_key(&mut self, key: &KeyEvent) {
        if key.modifier != 0 {
            return;
        }
        match key.keycode {
            crate::key::XK_BackSpace | crate::key::XK_Return => self.0.clear(),
            c @ 0x20..=0x7e => self.push(sym!("thru"), Str::from((c as u8 as char).to_string())),
            _ => {}
        }
    }
    fn push_composition(&mut self, comp: &Composition, input: &str) {
        // the type of the record that adjacent text may still join, and how many raw ones came after it
        let mut last: Option<(Sym, usize)> = None;
        let mut end = 0;
        for seg in comp.iter() {
            if let Some(c) = seg.selected_candidate() {
                match last {
                    Some((ty, after)) if ty == c.ty.get() => {
                        let i = self.0.len().checked_sub(after + 1);
                        if let Some(r) = i.and_then(|i| self.0.get_mut(i)) {
                            c.with_text(|t| r.text.push_str(t));
                        }
                    }
                    _ => {
                        self.push(c.ty.get(), c.text());
                        last = Some((c.ty.get(), 0));
                    }
                }
                if seg.status >= Status::Confirmed {
                    last = None; // a record ends with confirmation
                }
                end = c.end.get();
            } else {
                self.push(sym!("raw"), input.get(seg.start..seg.end).unwrap_or(""));
                last = last.map(|(ty, after)| (ty, after + 1));
                end = seg.end;
            }
        }
        if input.len() > end {
            self.push(sym!("raw"), &input[end..]);
        }
    }
    pub fn latest_text(&self) -> Str {
        self.0.back().map(|r| r.text.clone()).unwrap_or_default()
    }
}

/// Receives what an engine wants to tell the outside.
pub trait Sink {
    fn commit(&self, text: &str);
    fn message(&self, ty: &str, value: &str);
}

pub struct Engine {
    pub env: Rc<Env>,
    me: Weak<Engine>,
    // ---- context ----
    input: RefCell<String>,
    caret_pos: Cell<usize>,
    pub composition: RefCell<Composition>,
    pub commit_history: RefCell<CommitHistory>,
    /// The text before the caret, if the front end knows it.
    before: RefCell<Option<String>>,
    options: RefCell<Vec<(Sym, bool)>>,
    properties: RefCell<BTreeMap<String, String>>,
    listeners: [RefCell<Vec<Weak<dyn Listener>>>; 8],
    // ---- engine ----
    schema: RefCell<Rc<Schema>>,
    components: RefCell<Rc<Components>>,
    sink: Rc<dyn Sink>,
    /// The switcher owns a passive engine: a context without segmentation or translation.
    passive: bool,
    switcher: RefCell<Option<Rc<Switcher>>>,
    active_engine: RefCell<Option<Rc<Engine>>>,
    /// For a passive engine: the switcher it belongs to.
    host: RefCell<Weak<Switcher>>,
}

impl Engine {
    fn bare(env: Rc<Env>, sink: Rc<dyn Sink>, passive: bool) -> Rc<Engine> {
        let schema = env.schema(".default");
        Rc::new_cyclic(|me: &Weak<Engine>| Engine {
            env,
            me: me.clone(),
            input: Default::default(),
            caret_pos: Default::default(),
            composition: Default::default(),
            commit_history: Default::default(),
            before: Default::default(),
            options: Default::default(),
            properties: Default::default(),
            listeners: Default::default(),
            schema: RefCell::new(schema),
            components: Default::default(),
            sink,
            passive,
            switcher: Default::default(),
            active_engine: Default::default(),
            host: Default::default(),
        })
    }
    /// Engine::Create()
    pub fn new(env: Rc<Env>, sink: Rc<dyn Sink>) -> Rc<Engine> {
        let e = Self::bare(env, sink, false);
        let switcher = Switcher::new(&e);
        // saved options are loaded only once per input session
        switcher.restore_saved_options();
        *e.switcher.borrow_mut() = Some(switcher);
        e.initialize_components();
        e.initialize_options();
        e
    }
    /// The engine part of `Switcher`.
    pub fn new_passive(env: Rc<Env>, sink: Rc<dyn Sink>) -> Rc<Engine> {
        Self::bare(env, sink, true)
    }
    pub fn rc(&self) -> Rc<Engine> {
        self.me.upgrade().expect("engine is alive while it is being used")
    }
    pub fn weak(&self) -> Weak<Engine> {
        self.me.clone()
    }
    pub fn schema(&self) -> Rc<Schema> {
        self.schema.borrow().clone()
    }
    pub fn switcher(&self) -> Option<Rc<Switcher>> {
        self.switcher.borrow().clone()
    }
    pub fn active_engine(&self) -> Rc<Engine> {
        self.active_engine.borrow().clone().unwrap_or_else(|| self.rc())
    }
    pub fn set_active_engine(&self, e: Option<Rc<Engine>>) {
        *self.active_engine.borrow_mut() = e;
    }
    pub fn set_host(&self, s: &Rc<Switcher>) {
        *self.host.borrow_mut() = Rc::downgrade(s);
    }
    /// The switcher whose menu this engine holds, if that is what it is for.
    pub fn host(&self) -> Option<Rc<Switcher>> {
        self.host.borrow().upgrade()
    }
    /// Hands text to the application as it is: no formatting, no history.
    pub fn emit(&self, text: &str) {
        self.sink.commit(text);
    }
    pub fn message(&self, ty: &str, value: &str) {
        self.sink.message(ty, value);
    }

    // ---- notifications ----
    /// Listeners are called after the engine itself, in the order of subscription.
    pub fn subscribe(&self, kind: EventKind, l: Weak<dyn Listener>) {
        self.listeners[kind as usize].borrow_mut().push(l);
    }
    fn notify(&self, kind: EventKind, event: Event) {
        let mut i = 0;
        loop {
            // no borrow is held while a listener runs: it may subscribe or drop others
            let Some(l) = self.listeners[kind as usize].borrow().get(i).cloned() else { break };
            if let Some(l) = l.upgrade() {
                l.on_event(self, event);
            }
            i += 1;
        }
    }
    fn updated(&self) {
        if !self.passive {
            self.compose();
        }
        self.notify(EventKind::Update, Event::Update);
    }

    // ---- context: reading ----
    pub fn input(&self) -> Ref<'_, str> {
        Ref::map(self.input.borrow(), |s| s.as_str())
    }
    pub fn input_len(&self) -> usize {
        self.input.borrow().len()
    }
    pub fn caret_pos(&self) -> usize {
        self.caret_pos.get()
    }
    pub fn is_composing(&self) -> bool {
        !self.input.borrow().is_empty() || !self.composition.borrow().is_empty()
    }
    /// The menu of the last segment, if it has any candidate.
    pub fn menu(&self) -> Option<Rc<Menu>> {
        let m = self.composition.borrow().last()?.menu.clone()?;
        (!m.is_empty()).then_some(m)
    }
    pub fn has_menu(&self) -> bool {
        self.menu().is_some()
    }
    pub fn selected_candidate(&self) -> Option<CandRef> {
        let seg = self.composition.borrow().last().cloned()?;
        seg.selected_candidate()
    }
    pub fn commit_text(&self) -> String {
        if self.get_option(sym!("dumb")) { String::new() } else { self.composition.borrow().commit_text() }
    }
    pub fn script_text(&self) -> String {
        self.composition.borrow().script_text(true)
    }
    pub fn preedit(&self) -> Preedit {
        let caret = if self.get_option(sym!("soft_cursor")) { "\u{2038}" } else { "" };
        self.composition.borrow().preedit(&self.input.borrow(), self.caret_pos.get(), caret)
    }
    pub fn candidate_preview(&self) -> CandidatePreview {
        self.composition.borrow().candidate_preview(&self.input.borrow())
    }

    // ---- context: editing ----
    pub fn push_input(&self, s: &str) {
        {
            let mut input = self.input.borrow_mut();
            let at = self.caret_pos.get();
            if at >= input.len() {
                input.push_str(s);
                self.caret_pos.set(input.len());
            } else {
                input.insert_str(at, s);
                self.caret_pos.set(at + s.len());
            }
        }
        self.updated();
    }
    pub fn push_input_char(&self, c: char) {
        self.push_input(c.encode_utf8(&mut [0; 4]));
    }
    pub fn pop_input(&self, len: usize) -> bool {
        let at = self.caret_pos.get();
        if at < len {
            return false;
        }
        // librime counts bytes; never leave half a character
        let from = self.input.borrow().floor_char_boundary(at - len);
        self.caret_pos.set(from);
        self.input.borrow_mut().replace_range(from..at, "");
        self.updated();
        true
    }
    pub fn delete_input(&self, len: usize) -> bool {
        let at = self.caret_pos.get();
        if at + len > self.input.borrow().len() {
            return false;
        }
        let to = self.input.borrow().ceil_char_boundary(at + len);
        self.input.borrow_mut().replace_range(at..to, "");
        self.updated();
        true
    }
    pub fn clear(&self) {
        self.input.borrow_mut().clear();
        self.caret_pos.set(0);
        self.composition.borrow_mut().clear();
        self.updated();
    }
    pub fn abort_composition(&self) {
        self.clear();
        self.notify(EventKind::Abort, Event::Abort);
    }
    /// Context::Commit
    pub fn commit(&self) -> bool {
        if !self.is_composing() {
            return false;
        }
        if !self.passive {
            self.commit_history.borrow_mut().push_composition(&self.composition.borrow(), &self.input.borrow());
            let mut text = self.commit_text();
            self.format_text(&mut text);
            self.sink.commit(&text);
            self.notify(EventKind::Commit, Event::Commit);
            if let Some(b) = &mut *self.before.borrow_mut() {
                b.push_str(&text);
            }
        } else {
            self.notify(EventKind::Commit, Event::Commit);
        }
        self.clear();
        true
    }
    /// Gets ready for the next key, in steps that take a few milliseconds. True if there is more to do.
    pub fn prepare(&self) -> bool {
        let c = self.components.borrow().clone();
        let mut enabled = c.translators.iter().filter(|t| t.enabled.get());
        if enabled.any(|t| t.component.prepare(self)) {
            return true;
        }
        self.env.save_user_config();
        false
    }
    /// Tells what the document has before the caret; `None` if that cannot be found out.
    pub fn set_text_before(&self, text: Option<&str>) {
        *self.before.borrow_mut() = text.map(str::to_string);
    }
    /// The text that a candidate for a segment beginning at `start` would come after, at most
    /// `limit` characters. If the document has nothing there, as when the next message is begun,
    /// what was typed last comes first, with the end of a line after it.
    pub fn text_before(&self, start: usize, limit: usize) -> String {
        let typed = || self.commit_history.borrow().0.iter().map(|r| r.text.as_str()).collect::<String>();
        let mut text = match &*self.before.borrow() {
            Some(b) if b.trim().is_empty() => typed() + "\n",
            Some(b) => b.replace("\r\n", "\n").replace('\r', "\n"),
            None => typed(),
        };
        for s in self.composition.borrow().iter().take_while(|s| s.end <= start && s.start < start) {
            if let Some(c) = s.selected_candidate() {
                c.with_text(|t| text.push_str(t));
            }
        }
        let long = text.char_indices().rev().nth(limit.max(1) - 1).map_or(0, |c| c.0);
        text.drain(..long);
        text
    }
    pub fn select(&self, index: usize) -> bool {
        let Some(seg) = self.composition.borrow().last().cloned() else { return false };
        if seg.candidate_at(index).is_none() {
            return false;
        }
        if let Some(s) = self.composition.borrow_mut().last_mut() {
            s.selected_index = index;
            s.status = Status::Selected;
        }
        self.selected();
        true
    }
    pub fn highlight(&self, index: usize) -> bool {
        let Some(menu) = self.composition.borrow().last().and_then(|s| s.menu.clone()) else { return false };
        let count = menu.prepare(index + 1);
        let new_index = if count > 0 { index.min(count - 1) } else { 0 };
        {
            let mut comp = self.composition.borrow_mut();
            let Some(seg) = comp.last_mut() else { return false };
            if seg.selected_index == new_index {
                return false;
            }
            seg.selected_index = new_index;
        }
        self.updated();
        true
    }
    pub fn delete_candidate(&self, index: usize) -> bool {
        match self.composition.borrow_mut().last_mut() {
            Some(seg) => seg.selected_index = index,
            None => return false,
        }
        self.notify(EventKind::Delete, Event::Delete);
        true
    }
    pub fn delete_current_selection(&self) -> bool {
        let Some(i) = self.composition.borrow().last().map(|s| s.selected_index) else { return false };
        self.delete_candidate(i)
    }
    pub fn confirm_current_selection(&self) -> bool {
        let seg = {
            let mut comp = self.composition.borrow_mut();
            let Some(seg) = comp.last_mut() else { return false };
            seg.status = Status::Selected;
            seg.clone()
        };
        if seg.selected_candidate().is_none() && seg.start == seg.end {
            // fluid_editor will confirm the whole sentence
            return false;
        }
        self.selected();
        true
    }
    pub fn begin_editing(&self) {
        for seg in self.composition.borrow_mut().iter_mut().rev() {
            if seg.status > Status::Selected {
                return;
            }
            if seg.status == Status::Selected {
                seg.tags.insert(sym!("selected_before_editing"));
                return;
            }
        }
    }
    pub fn reopen_previous_segment(&self) -> bool {
        {
            let mut comp = self.composition.borrow_mut();
            if !comp.trim() {
                return false;
            }
            let caret = self.caret_pos.get();
            if let Some(last) = comp.last_mut()
                && last.status >= Status::Selected
            {
                last.reopen(caret);
            }
        }
        self.updated();
        true
    }
    pub fn clear_previous_segment(&self) -> bool {
        let Some(at) = self.composition.borrow().last().map(|s| s.start) else { return false };
        if at >= self.input_len() {
            return false;
        }
        let kept = self.input.borrow()[..at].to_string();
        self.set_input(&kept);
        true
    }
    pub fn reopen_previous_selection(&self) -> bool {
        {
            let mut comp = self.composition.borrow_mut();
            let Some(i) = comp.iter().rposition(|s| s.status >= Status::Selected) else { return false };
            // do not reopen the previous selection after editing the input
            if comp[i].status > Status::Selected || comp[i].has_tag(sym!("selected_before_editing")) {
                return false;
            }
            comp.truncate(i + 1);
            let caret = self.caret_pos.get();
            comp[i].reopen(caret);
        }
        self.updated();
        true
    }
    pub fn clear_non_confirmed_composition(&self) -> bool {
        let mut comp = self.composition.borrow_mut();
        let mut reverted = false;
        while comp.last().is_some_and(|s| s.status < Status::Selected) {
            comp.pop();
            reverted = true;
        }
        if reverted {
            comp.forward();
        }
        reverted
    }
    pub fn refresh_non_confirmed_composition(&self) -> bool {
        let r = self.clear_non_confirmed_composition();
        if r {
            self.updated();
        }
        r
    }
    pub fn set_input(&self, value: &str) {
        {
            let mut i = self.input.borrow_mut();
            i.clear();
            i.push_str(value);
        }
        self.caret_pos.set(value.len());
        self.updated();
    }
    pub fn set_caret_pos(&self, pos: usize) {
        let pos = self.input.borrow().floor_char_boundary(pos);
        self.caret_pos.set(pos);
        self.updated();
    }

    // ---- options and properties ----
    pub fn get_option(&self, name: Sym) -> bool {
        self.options.borrow().iter().find(|o| o.0 == name).is_some_and(|o| o.1)
    }
    /// Unset options read as false; this tells the difference.
    pub fn has_option(&self, name: Sym) -> bool {
        self.options.borrow().iter().any(|o| o.0 == name)
    }
    pub fn set_option(&self, name: &str, value: bool) {
        let s = Sym::new(name);
        {
            let mut o = self.options.borrow_mut();
            match o.iter_mut().find(|o| o.0 == s) {
                Some(o) => o.1 = value,
                None => o.push((s, value)),
            }
        }
        if !self.passive {
            let c = self.components.borrow().clone();
            c.processors.iter().for_each(|x| x.refresh(self));
            c.segmentors.iter().for_each(|x| x.refresh(self));
            c.translators.iter().for_each(|x| x.refresh(self));
            c.filters.iter().for_each(|x| x.refresh(self));
            // apply the new option to the active segment
            if self.is_composing() {
                self.refresh_non_confirmed_composition();
            }
            let on = self.get_option(s);
            self.sink.message("option", &if on { name.to_string() } else { format!("!{name}") });
        }
        self.notify(EventKind::OptionUpdate, Event::OptionUpdate(name));
    }
    pub fn get_property(&self, name: &str) -> String {
        self.properties.borrow().get(name).cloned().unwrap_or_default()
    }
    pub fn set_property(&self, name: &str, value: &str) {
        self.properties.borrow_mut().insert(name.into(), value.into());
        if !self.passive {
            self.sink.message("property", &format!("{name}={value}"));
        }
        self.notify(EventKind::PropertyUpdate, Event::PropertyUpdate(name));
    }
    /// Options and properties starting with '_' are local to a schema.
    fn clear_transient_options(&self) {
        self.options.borrow_mut().retain(|o| !o.0.as_str().starts_with('_'));
        self.properties.borrow_mut().retain(|k, _| !k.starts_with('_'));
    }

    // ---- engine ----
    pub fn process_key(&self, key: &KeyEvent) -> bool {
        self.process(key, false)
    }
    /// For keys made up by components; they never reach the application.
    pub fn process_synthetic_key(&self, key: &KeyEvent) -> bool {
        self.process(key, true)
    }
    fn process(&self, key: &KeyEvent, synthetic: bool) -> bool {
        // A processor may switch schemas; this keeps the current set alive until we return.
        let c = self.components.borrow().clone();
        for p in c.processors.iter().filter(|p| p.enabled.get()) {
            match p.component.process_key_event(self, key) {
                ProcessResult::Rejected => break,
                ProcessResult::Accepted => return true,
                ProcessResult::Noop => {}
            }
        }
        if !synthetic {
            // unhandled keys: spaces, digits, backspaces, ...
            self.commit_history.borrow_mut().push_key(key);
        }
        for p in &c.post_processors {
            match p.process_key_event(self, key) {
                ProcessResult::Rejected => break,
                ProcessResult::Accepted => return true,
                ProcessResult::Noop => {}
            }
        }
        self.notify(EventKind::UnhandledKey, Event::UnhandledKey(key));
        false
    }

    /// Splits the input into segments and looks up candidates for the ones that changed.
    pub fn compose(&self) {
        let c = self.components.borrow().clone();
        let caret = self.caret_pos.get();
        {
            let input = self.input.borrow();
            let mut comp = self.composition.borrow_mut();
            comp.reset(input.get(..caret).unwrap_or(&input));
            if caret < input.len() && caret == comp.confirmed_position() {
                // translate one segment past the caret
                comp.reset(&input);
            }
        }
        self.calculate_segmentation(&c, caret);
        self.translate_segments(&c);
    }
    fn calculate_segmentation(&self, c: &Components, caret: usize) {
        let comp = &mut *self.composition.borrow_mut();
        while !comp.has_finished_segmentation() {
            let start = comp.current_start();
            for s in c.segmentors.iter().filter(|s| s.enabled.get()) {
                if !s.component.proceed(self, comp) {
                    break;
                }
            }
            // no advancement
            if start == comp.current_end() {
                break;
            }
            // only one segment is allowed past the caret: the one right after it
            if start >= caret {
                break;
            }
            if !comp.has_finished_segmentation() {
                comp.forward();
            }
        }
        // start an empty segment only at the end of a confirmed composition
        if comp.last().is_some_and(|s| !s.has_tag(sym!("placeholder"))) {
            comp.trim();
        }
        if comp.last().is_some_and(|s| s.status >= Status::Selected) {
            comp.forward();
        }
    }
    fn translate_segments(&self, c: &Components) {
        let n = self.composition.borrow().len();
        for i in 0..n {
            let (segment, input) = {
                let comp = self.composition.borrow();
                let Some(s) = comp.get(i).filter(|s| s.status < Status::Guess) else { continue };
                (s.clone(), Str::from(comp.input().get(s.start..s.end).unwrap_or("")))
            };
            let mut m = menu_builder::MenuBuilder::new();
            for t in c.translators.iter().filter(|t| t.enabled.get()) {
                if let Some(t) = t.component.query(self, &input, &segment) {
                    m.add_translation(t);
                }
            }
            for f in c.filters.iter().filter(|f| f.enabled.get()) {
                if f.component.applies_to_segment(&segment) {
                    m.add_filter(self, &*f.component);
                }
            }
            let menu = m.finish();
            if let Some(s) = self.composition.borrow_mut().get_mut(i) {
                s.status = Status::Guess;
                s.menu = Some(menu);
                s.selected_index = 0;
            }
        }
    }
    fn format_text(&self, text: &mut String) {
        let c = self.components.borrow().clone();
        for f in &c.formatters {
            f.format(self, text);
        }
    }
    /// Engine::CommitText: sends text to the application without a composition.
    pub fn commit_raw(&self, text: &str) {
        let mut text = text.to_string();
        if !self.passive {
            self.commit_history.borrow_mut().push(sym!("raw"), text.as_str());
            self.format_text(&mut text);
        }
        self.sink.commit(&text);
    }
    /// Engine::OnSelect plus the notification.
    fn selected(&self) {
        if !self.passive {
            self.on_select();
        }
        self.notify(EventKind::Select, Event::Select);
    }
    fn on_select(&self) {
        let (finished, reached_caret) = {
            let mut comp = self.composition.borrow_mut();
            let Some(seg) = comp.last_mut() else { return };
            seg.close();
            let finished = seg.end == self.input_len();
            if finished {
                seg.status = Status::Confirmed;
            }
            (finished, seg.end >= self.caret_pos.get())
        };
        if finished {
            // either commit directly or go on composing with another empty segment
            if self.get_option(sym!("_auto_commit")) {
                self.commit();
            } else {
                self.composition.borrow_mut().forward();
            }
        } else {
            self.composition.borrow_mut().forward();
            if reached_caret {
                // finished converting the current segment: move the caret to the end
                self.set_caret_pos(self.input_len());
            } else {
                self.compose();
            }
        }
    }

    pub fn apply_schema(&self, schema: Rc<Schema>) {
        *self.schema.borrow_mut() = schema;
        self.clear();
        self.clear_transient_options();
        self.initialize_components();
        self.initialize_options();
        let schema = self.schema();
        if let Some(s) = self.switcher() {
            s.set_active_schema(&schema.id);
        }
        self.sink.message("schema", &format!("{}/{}", schema.id, schema.name));
    }

    fn initialize_components(&self) {
        // Old components stop listening before new ones start.
        *self.components.borrow_mut() = Default::default();
        for l in &self.listeners {
            l.borrow_mut().retain(|l| l.strong_count() > 0);
        }
        let mut c = Components::default();
        if let Some(s) = self.switcher() {
            if self.schema().id == ".default"
                && let Some(schema) = s.create_schema()
            {
                *self.schema.borrow_mut() = schema;
            }
            c.processors.push(Entry { component: s, condition: None, enabled: Cell::new(true) });
        }
        self.load(&mut c.processors, "engine/processors", "processor", crate::gear::create_processor);
        self.load(&mut c.segmentors, "engine/segmentors", "segmentor", crate::gear::create_segmentor);
        self.load(&mut c.translators, "engine/translators", "translator", crate::gear::create_translator);
        self.load(&mut c.filters, "engine/filters", "filter", crate::gear::create_filter);
        c.formatters.push(crate::gear::shape::new_formatter(&Ticket::new(self, "", "shape_formatter")));
        c.post_processors.push(crate::gear::shape::new_processor(&Ticket::new(self, "", "shape_processor")));
        *self.components.borrow_mut() = Rc::new(c);
        // components may set options when they are created: conditions of the ones before them have to know
        let c = self.components.borrow().clone();
        c.processors.iter().for_each(|x| x.refresh(self));
        c.segmentors.iter().for_each(|x| x.refresh(self));
        c.translators.iter().for_each(|x| x.refresh(self));
        c.filters.iter().for_each(|x| x.refresh(self));
    }
    fn load<T: ?Sized>(&self, out: &mut Vec<Entry<T>>, key: &str, kind: &str, create: fn(&Ticket) -> Option<Rc<T>>) {
        for item in self.schema().config.get_list(key).unwrap_or_default() {
            // either "klass@name_space" or { name: ..., when: condition }
            let (name, condition) = match (item.as_str(), item.as_map()) {
                (Some(s), _) => (s.to_string(), None),
                (_, Some(m)) if m.keys().all(|k| k == "name" || k == "when") => {
                    let Some(name) = item.get("name").as_str().filter(|s| !s.is_empty()).map(str::to_string) else {
                        continue;
                    };
                    let when = item.get("when");
                    if when.is_null() {
                        (name, None)
                    } else {
                        match Condition::parse(&when, 0) {
                            Some(c) => (name, Some(c)),
                            None => {
                                self.env.log(&format!("invalid {kind} prescription in '{key}'"));
                                continue;
                            }
                        }
                    }
                }
                _ => {
                    self.env.log(&format!("invalid {kind} prescription in '{key}'"));
                    continue;
                }
            };
            match create(&Ticket::new(self, kind, &name)) {
                Some(component) => {
                    let e = Entry { component, condition, enabled: Cell::new(true) };
                    e.refresh(self);
                    out.push(e);
                }
                None => self.env.log(&format!("error creating {kind}: '{name}'")),
            }
        }
    }
    /// Applies the `reset` values of the schema's switches.
    fn initialize_options(&self) {
        let schema = self.schema();
        crate::gear::switches::for_each_option(&schema.config, |o| {
            if o.reset_value >= 0 {
                let on = match o.ty {
                    crate::gear::switches::SwitchType::Toggle => o.reset_value != 0,
                    crate::gear::switches::SwitchType::Radio => o.option_index as i32 == o.reset_value,
                };
                self.set_option(&o.option_name, on);
            }
            true
        });
    }
}
