// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Builds a menu: translations are merged first, then wrapped by filters.
use crate::candidate::CandidateList;
use crate::composition::Menu;
use crate::engine::{Engine, Filter};
use crate::translation::*;
use std::rc::Rc;

pub struct MenuBuilder {
    shown: CandidateList,
    merged: Option<MergedTranslation>,
    result: Option<BoxTranslation>,
}
impl Default for MenuBuilder {
    fn default() -> Self {
        Self::new()
    }
}
impl MenuBuilder {
    pub fn new() -> Self {
        let shown = CandidateList::default();
        MenuBuilder { merged: Some(MergedTranslation::new(shown.clone())), result: None, shown }
    }
    pub fn add_translation(&mut self, t: BoxTranslation) {
        if let Some(m) = &mut self.merged {
            m.add(t);
        }
    }
    fn take(&mut self) -> BoxTranslation {
        match (self.result.take(), self.merged.take()) {
            (Some(r), _) => r,
            (None, Some(m)) => m.finish(),
            (None, None) => Box::<FifoTranslation>::default(),
        }
    }
    pub fn add_filter(&mut self, engine: &Engine, f: &dyn Filter) {
        let t = self.take();
        self.result = Some(f.apply(engine, t, &self.shown));
    }
    pub fn finish(mut self) -> Rc<Menu> {
        let t = self.take();
        Menu::new(self.shown, t)
    }
}
