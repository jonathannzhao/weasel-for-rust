// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of switches.{h,cc}: the `switches:` list of a schema.
use rime_config::{Config, Item};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchType {
    #[default]
    Toggle,
    Radio,
}
#[derive(Clone, Debug, Default)]
pub struct SwitchOption {
    /// The map in the configuration; null when nothing was found.
    pub the_switch: Item,
    pub ty: SwitchType,
    pub option_name: String,
    /// State to set when a schema is loaded; -1 if unspecified.
    pub reset_value: i32,
    pub switch_index: usize,
    /// Position within a radio group.
    pub option_index: usize,
}

fn from_item(item: &Item, switch_index: usize, f: &mut dyn FnMut(&SwitchOption) -> bool) -> Option<SwitchOption> {
    // a value that is not a number counts as 0
    let reset = item.get("reset");
    let reset_value = if reset.is_value() { reset.as_int().unwrap_or(0) } else { -1 };
    let base = SwitchOption { the_switch: item.clone(), reset_value, switch_index, ..Default::default() };
    let name = item.get("name");
    if let Some(n) = name.as_str() {
        let o = SwitchOption { option_name: n.into(), ..base };
        return f(&o).then_some(o);
    }
    for (i, n) in item.get("options").as_list()?.iter().enumerate() {
        let o = SwitchOption {
            ty: SwitchType::Radio,
            option_name: n.as_str().unwrap_or("").into(),
            option_index: i,
            ..base.clone()
        };
        if f(&o) {
            return Some(o);
        }
    }
    None
}

/// Calls `f` for every option until it returns true; returns that option.
pub fn find_option(config: &Config, mut f: impl FnMut(&SwitchOption) -> bool) -> Option<SwitchOption> {
    let list = config.get_item("switches");
    list.as_list()?.iter().enumerate().filter(|s| s.1.is_map()).find_map(|(i, s)| from_item(s, i, &mut f))
}
/// Calls `f` for every option until it returns false.
pub fn for_each_option(config: &Config, mut f: impl FnMut(&SwitchOption) -> bool) {
    find_option(config, |o| !f(o));
}
pub fn option_by_name(config: &Config, name: &str) -> Option<SwitchOption> {
    find_option(config, |o| o.option_name == name)
}
/// The option at a position in the list; of a radio group, its first one.
pub fn by_index(config: &Config, index: usize) -> Option<SwitchOption> {
    let list = config.get_item("switches");
    let item = list.as_list()?.get(index)?;
    from_item(item, index, &mut |_| true)
}
fn sibling(o: &SwitchOption, index: usize) -> Option<SwitchOption> {
    let options = o.the_switch.get("options");
    let name = options.as_list()?.get(index)?.as_str()?.to_string();
    Some(SwitchOption { option_name: name, option_index: index, ..o.clone() })
}
/// The next option of a radio group.
pub fn cycle(o: &SwitchOption) -> Option<SwitchOption> {
    let n = o.the_switch.get("options").as_list()?.len();
    let next = (o.option_index + 1) % n;
    (next != o.option_index).then(|| sibling(o, next))?
}
/// The option of a radio group that is selected by default.
pub fn reset(o: &SwitchOption) -> Option<SwitchOption> {
    let default = o.reset_value.max(0) as usize;
    (default != o.option_index).then(|| sibling(o, default))?
}
pub fn find_radio_group_option(the_switch: &Item, mut f: impl FnMut(&SwitchOption) -> bool) -> Option<SwitchOption> {
    let base = SwitchOption { the_switch: the_switch.clone(), ty: SwitchType::Radio, ..Default::default() };
    (0..the_switch.get("options").as_list()?.len()).filter_map(|i| sibling(&base, i)).find(|o| f(o))
}
/// What to show for a state of a switch.
pub fn state_label(the_switch: &Item, state_index: usize, abbreviated: bool) -> Option<String> {
    let states = the_switch.get("states");
    let label = states.as_list()?.get(state_index)?.as_str()?.to_string();
    if !abbreviated {
        return Some(label);
    }
    let abbrev = the_switch.get("abbrev");
    match abbrev.as_list().and_then(|a| a.get(state_index)) {
        Some(a) => a.as_str().map(str::to_string),
        None => Some(label.chars().take(1).collect()),
    }
}
/// `None` also for the options of a radio group that are not selected.
pub fn state_label_by_name(config: &Config, option: &str, state: usize, abbreviated: bool) -> Option<String> {
    let o = option_by_name(config, option)?;
    match o.ty {
        SwitchType::Toggle => state_label(&o.the_switch, state, abbreviated),
        SwitchType::Radio if state != 0 => state_label(&o.the_switch, o.option_index, abbreviated),
        SwitchType::Radio => None,
    }
}
