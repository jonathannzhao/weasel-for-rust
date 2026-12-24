// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/switch_translator: the options of the present schema in the menu.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::switcher::Switcher;
use crate::gear::switches::*;
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use std::rc::Rc;

const RIGHT_ARROW: &str = "\u{2192} ";
const RADIO_SELECTED: &str = " \u{2713}";
const FOLD_OPTIONS: &str = "_fold_options";

pub struct SwitchTranslator;
impl Translator for SwitchTranslator {
    fn query(&self, engine: &Engine, _: &str, _: &Segment) -> Option<BoxTranslation> {
        let switcher = engine.host()?;
        Some(Box::new(options(engine, &switcher)))
    }
}

/// An empty label is as good as none.
fn label(o: &SwitchOption, state: usize, abbreviated: bool) -> Option<String> {
    state_label(&o.the_switch, state, abbreviated).filter(|l| !l.is_empty())
}
fn set(engine: &Engine, switcher: &Switcher, option: &str, value: bool) {
    engine.set_option(option, value);
    if switcher.is_auto_save(option) {
        switcher.user_config().borrow_mut().set_bool(&format!("var/option/{option}"), value);
    }
}

/// Changes an option that is on or off.
struct Toggle {
    option: String,
    target: bool,
}
impl SwitcherCommand for Toggle {
    fn keyword(&self) -> &str {
        &self.option
    }
    fn apply(&self, switcher: &Rc<Switcher>) {
        switcher.deactivate_and_apply(|| {
            if let Some(e) = switcher.attached_engine() {
                set(&e, switcher, &self.option, self.target);
            }
        });
    }
}

/// Selects one of several options that exclude each other.
struct Radio {
    group: Rc<Vec<String>>,
    index: usize,
}
/// RadioGroup::SelectOption
fn select_option(engine: &Engine, switcher: &Switcher, group: &[String], index: usize) {
    for (i, option) in group.iter().enumerate() {
        if engine.get_option(Sym::new(option)) != (i == index) {
            set(engine, switcher, option, i == index);
        }
    }
}
impl SwitcherCommand for Radio {
    fn keyword(&self) -> &str {
        &self.group[self.index]
    }
    fn apply(&self, switcher: &Rc<Switcher>) {
        switcher.deactivate_and_apply(|| {
            if let Some(e) = switcher.attached_engine() {
                select_option(&e, switcher, &self.group, self.index);
            }
        });
    }
}

/// Shows the list of options instead of a summary.
struct Unfold;
impl SwitcherCommand for Unfold {
    fn keyword(&self) -> &str {
        FOLD_OPTIONS
    }
    fn apply(&self, switcher: &Rc<Switcher>) {
        switcher.engine.set_option(FOLD_OPTIONS, false);
        switcher.refresh_menu();
    }
}

fn entry(ty: Sym, text: String, comment: String, command: impl SwitcherCommand + 'static) -> CandRef {
    let mut c = Candidate::simple_full(ty, 0, 0, text, comment, "");
    c.command = Some(Rc::new(command));
    Rc::new(c)
}

fn options(engine: &Engine, switcher: &Switcher) -> FifoTranslation {
    let mut list = FifoTranslation::default();
    let Some(attached) = switcher.attached_engine() else { return list };
    let schema = attached.schema();
    let is_on = |option: &str| attached.get_option(Sym::new(option));

    let mut shown: Vec<(SwitchOption, bool)> = Vec::new();
    for_each_option(&schema.config, |o| {
        if label(o, 0, false).is_some() {
            shown.push((o.clone(), is_on(&o.option_name)));
        }
        true
    });
    // of each radio group one option is on, the first one if there was none
    let mut i = 0;
    while i < shown.len() {
        let index = shown[i].0.switch_index;
        let n = shown[i..].iter().take_while(|o| o.0.switch_index == index).count();
        if shown[i].0.ty == SwitchType::Toggle {
            for (o, on) in &shown[i..i + n] {
                let text = |state: bool| label(o, state as usize, false).unwrap_or_default();
                let command = Toggle { option: o.option_name.clone(), target: !on };
                list.append(entry(sym!("switch"), text(*on), format!("{RIGHT_ARROW}{}", text(!on)), command));
            }
        } else {
            let group: Rc<Vec<String>> = Rc::new(shown[i..i + n].iter().map(|o| o.0.option_name.clone()).collect());
            let selected = shown[i..i + n].iter().position(|o| o.1).unwrap_or(0);
            for (index, (o, _)) in shown[i..i + n].iter().enumerate() {
                let text = label(o, o.option_index, false).unwrap_or_default();
                let mark = if index == selected { RADIO_SELECTED } else { "" };
                list.append(entry(sym!("switch"), text, mark.into(), Radio { group: group.clone(), index }));
            }
            select_option(&attached, switcher, &group, selected);
        }
        i += n;
    }

    if engine.get_option(sym!("_fold_options")) {
        let own = engine.schema();
        let c = &own.config;
        let abbreviate = c.get_bool("switcher/abbreviate_options").unwrap_or(false);
        let mut labels: Vec<String> = Vec::new();
        for_each_option(&schema.config, |o| {
            let on = is_on(&o.option_name);
            let state = match o.ty {
                SwitchType::Toggle => Some(on as usize),
                SwitchType::Radio => on.then_some(o.option_index),
            };
            if let Some(state) = state.filter(|s| label(o, *s, false).is_some()) {
                labels.push(label(o, state, abbreviate).unwrap_or_default());
            }
            true
        });
        if labels.len() > 1 {
            let text = |key: &str| c.get_string(key).unwrap_or_default();
            let separator = c.get_string("switcher/option_list_separator").unwrap_or_else(|| " ".into());
            let summary = [text("switcher/option_list_prefix"), labels.join(&separator), text("switcher/option_list_suffix")].concat();
            list = FifoTranslation::default();
            list.append(entry(sym!("unfold"), summary, String::new(), Unfold));
        }
    }
    list
}
