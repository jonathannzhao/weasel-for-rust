// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/history_translator: types again what was committed before.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use std::rc::Rc;

pub struct HistoryTranslator {
    tag: Sym,
    input: String,
    size: i32,
    initial_quality: f64,
}
impl HistoryTranslator {
    pub fn new(t: &Ticket) -> HistoryTranslator {
        let name_space = if t.name_space == "translator" { "history" } else { &t.name_space };
        let path = |key: &str| format!("{name_space}/{key}");
        let c = &t.schema.config;
        HistoryTranslator {
            tag: Sym::new(c.get_str(&path("tag")).unwrap_or("abc")),
            input: c.get_string(&path("input")).unwrap_or_default(),
            size: c.get_int(&path("size")).unwrap_or(1),
            initial_quality: c.get_double(&path("initial_quality")).unwrap_or(1000.0),
        }
    }
}
impl Translator for HistoryTranslator {
    fn query(&self, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        if self.input != input || input.is_empty() || !segment.has_tag(self.tag) {
            return None;
        }
        let history = engine.commit_history.borrow();
        let mut t = FifoTranslation::default();
        for r in history.0.iter().rev().filter(|r| r.ty != sym!("thru")) {
            let c = Candidate::simple(r.ty, segment.start, segment.end, r.text.clone());
            c.quality.set(self.initial_quality);
            t.append(Rc::new(c));
            // sic: a size of 0 or less means all of them
            if t.size() as i64 == self.size as i64 {
                break;
            }
        }
        (!t.exhausted()).then(|| Box::new(t) as BoxTranslation)
    }
}
