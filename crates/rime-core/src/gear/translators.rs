// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The smaller translators of gear: echo, reverse lookup, commit history and the schema menu.
use crate::engine::*;
use std::rc::Rc;

mod echo;
mod history;
mod reverse_lookup;
mod schema_list;
mod switches;

pub fn create(t: &Ticket) -> Option<Rc<dyn Translator>> {
    match t.klass.as_str() {
        "echo_translator" => Some(Rc::new(echo::EchoTranslator)),
        "history_translator" => Some(Rc::new(history::HistoryTranslator::new(t))),
        "punct_translator" => super::punct::create_translator(t),
        "reverse_lookup_translator" => Some(Rc::new(reverse_lookup::ReverseLookupTranslator::new(t))),
        "schema_list_translator" => Some(Rc::new(schema_list::SchemaListTranslator)),
        "switch_translator" => Some(Rc::new(switches::SwitchTranslator)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
