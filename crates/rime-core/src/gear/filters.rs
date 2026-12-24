// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The filters of gear: simplifier, uniquifier, charset_filter, reverse_lookup_filter and
//! single_char_filter. They see the first page of candidates on every key.
use crate::engine::*;
use std::rc::Rc;

pub mod charset;
mod reverse_lookup;
mod simplifier;
mod single_char;
mod uniquifier;
pub use uniquifier::text_key;

pub fn create(t: &Ticket) -> Option<Rc<dyn Filter>> {
    match t.klass.as_str() {
        "simplifier" => simplifier::create(t),
        "uniquifier" => Some(Rc::new(uniquifier::Uniquifier)),
        "charset_filter" | "cjk_minifier" => Some(Rc::new(charset::CharsetFilter::new(t))),
        "reverse_lookup_filter" => Some(Rc::new(reverse_lookup::ReverseLookupFilter::new(t))),
        "single_char_filter" => Some(Rc::new(single_char::SingleCharFilter)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
