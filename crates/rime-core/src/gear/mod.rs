// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The components a schema is assembled from, by the names used in schema files.
use crate::engine::*;
use std::rc::Rc;

pub mod commons;
pub mod filters;
pub mod memory;
pub mod octagram;
pub mod poet;
pub mod processors;
pub mod punct;
pub mod script;
pub mod segmentors;
pub mod shape;
pub mod switcher;
pub mod switches;
pub mod table;
pub mod translators;

pub fn create_processor(t: &Ticket) -> Option<Rc<dyn Processor>> {
    processors::create(t)
}
pub fn create_segmentor(t: &Ticket) -> Option<Rc<dyn Segmentor>> {
    segmentors::create(t)
}
pub fn create_translator(t: &Ticket) -> Option<Rc<dyn Translator>> {
    match t.klass.as_str() {
        "script_translator" | "r10n_translator" => script::create(t),
        "table_translator" => table::create(t),
        _ => translators::create(t),
    }
}
pub fn create_filter(t: &Ticket) -> Option<Rc<dyn Filter>> {
    filters::create(t)
}
