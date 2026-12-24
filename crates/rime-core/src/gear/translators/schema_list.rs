// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/schema_list_translator: the schemas in the menu, the present one first, then
//! the others by last use.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::switcher::{Switcher, for_each_schema_list_entry};
use crate::sym;
use crate::translation::*;
use std::rc::Rc;

pub struct SchemaListTranslator;
impl Translator for SchemaListTranslator {
    fn query(&self, engine: &Engine, _: &str, _: &Segment) -> Option<BoxTranslation> {
        let switcher = engine.host()?;
        Some(Box::new(SchemaListTranslation(schemas(engine, &switcher))))
    }
}

struct SelectSchema(String);
impl SwitcherCommand for SelectSchema {
    fn keyword(&self) -> &str {
        &self.0
    }
    fn apply(&self, switcher: &Rc<Switcher>) {
        switcher.deactivate_and_apply(|| {
            if let Some(e) = switcher.attached_engine()
                && e.schema().id != self.0
            {
                e.apply_schema(e.env.schema(&self.0));
            }
        });
    }
}
/// SchemaAction: looks like a schema and does something else.
struct Redirect {
    keyword: String,
    command: Rc<dyn SwitcherCommand>,
}
impl SwitcherCommand for Redirect {
    fn keyword(&self) -> &str {
        &self.keyword
    }
    fn apply(&self, switcher: &Rc<Switcher>) {
        self.command.apply(switcher);
    }
}

fn schemas(engine: &Engine, switcher: &Switcher) -> FifoTranslation {
    let mut list = FifoTranslation::default();
    let Some(attached) = switcher.attached_engine() else { return list };
    let entry = |id: &str, name: &str| {
        let mut c = Candidate::simple(sym!("schema"), 0, 0, name);
        c.command = Some(Rc::new(SelectSchema(id.into())));
        Rc::new(c)
    };
    let current = attached.schema();
    list.append(entry(&current.id, &current.name));
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    let schema = engine.schema();
    let user_config = switcher.user_config();
    for_each_schema_list_entry(&schema.config, |id| {
        if id != current.id {
            let c = entry(id, &engine.env.schema(id).name);
            let used = user_config.borrow().get_int(&format!("var/schema_access_time/{id}"));
            if let Some(t) = used.filter(|t| i64::from(*t) <= now as i64) {
                c.quality.set(t as f64);
            }
            list.append(c);
        }
        true
    });
    if schema.config.get_bool("switcher/fix_schema_list_order") != Some(true) {
        // stable, like the original
        list.candies[1..].sort_by(|a, b| b.quality().total_cmp(&a.quality()));
    }
    list
}

struct SchemaListTranslation(FifoTranslation);
impl Translation for SchemaListTranslation {
    fn next(&mut self) -> bool {
        self.0.next()
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.0.peek()
    }
    fn exhausted(&self) -> bool {
        self.0.exhausted()
    }
    /// The switches immediately follow the present schema.
    fn compare(&mut self, mut other: Option<&mut dyn Translation>, _: &CandidateList) -> i32 {
        if !self.exhausted()
            && let Some(theirs) = other.as_mut().filter(|o| !o.exhausted()).and_then(|o| o.peek())
        {
            let at_first = self.0.cursor == 0;
            let ty = theirs.ty.get();
            if ty == sym!("unfold") || ty == sym!("switch") {
                if ty == sym!("unfold")
                    && at_first
                    && let (Some(first), Some(command)) = (self.0.candies.first_mut(), &theirs.command)
                {
                    // selecting the present schema unfolds its options
                    let keyword = first.command.as_ref().map(|c| c.keyword().to_string()).unwrap_or_default();
                    let mut c = Candidate::shadow(first.clone(), ty, "", "", true);
                    c.command = Some(Rc::new(Redirect { keyword, command: command.clone() }));
                    *first = Rc::new(c);
                }
                return if at_first { -1 } else { 1 };
            }
        }
        default_compare(self.exhausted(), || self.0.peek(), other)
    }
}
