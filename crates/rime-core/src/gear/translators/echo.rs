// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/echo_translator: the input itself, if nobody else has a candidate.
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::sym;
use crate::translation::*;
use std::rc::Rc;

pub struct EchoTranslator;
impl Translator for EchoTranslator {
    fn query(&self, _: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        if input.is_empty() {
            return None;
        }
        let c = Candidate::simple(sym!("raw"), segment.start, segment.end, input);
        c.quality.set(-100.0); // lowest priority
        Some(Box::new(EchoTranslation(Some(Rc::new(c)))))
    }
}

struct EchoTranslation(Option<CandRef>);
impl Translation for EchoTranslation {
    fn next(&mut self) -> bool {
        self.0.take().is_some()
    }
    fn peek(&mut self) -> Option<CandRef> {
        self.0.clone()
    }
    fn exhausted(&self) -> bool {
        self.0.is_none()
    }
    fn compare(&mut self, other: Option<&mut dyn Translation>, shown: &CandidateList) -> i32 {
        if !shown.borrow().is_empty() || other.as_ref().is_some_and(|o| !o.exhausted()) {
            self.0 = None;
        }
        default_compare(self.exhausted(), || self.peek(), other)
    }
}
