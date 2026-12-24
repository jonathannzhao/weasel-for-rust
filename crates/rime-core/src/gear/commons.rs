// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/translator_commons (options shared by translators) and gear/filter_commons.
use crate::composition::Segment;
use crate::engine::Ticket;
use crate::sym::Sym;
use rime_config::Item;
use rime_dict::algebra::Projection;
use rime_dict::hash::FxHashSet;
use rime_dict::regex::Regex;
use std::rc::Rc;

pub fn strings(list: Option<Vec<Item>>) -> Vec<String> {
    list.unwrap_or_default().iter().filter_map(|i| i.as_str().map(str::to_string)).collect()
}

pub struct TranslatorOptions {
    pub delimiters: String,
    /// Never empty.
    pub tags: Vec<Sym>,
    pub contextual_suggestions: bool,
    pub enable_completion: bool,
    pub strict_spelling: bool,
    pub initial_quality: f64,
    pub max_sentences: i32,
    pub sentence_cutoff_threshold: f64,
    pub preedit_format: Projection,
    pub comment_format: Projection,
    user_dict_disabling_patterns: Vec<Regex>,
    pub blacklist: Rc<FxHashSet<String>>,
}
impl TranslatorOptions {
    pub fn new(t: &Ticket) -> TranslatorOptions {
        let c = &t.schema.config;
        let format = |key: &str| match Projection::load(strings(c.get_list(&t.path(key))).iter().map(|s| s.as_str())) {
            Ok(p) => p,
            Err(e) => {
                t.engine.env.log(&e);
                Projection::default()
            }
        };
        // `tag` replaces the default tag and makes `tags` additional ones
        let mut tags: Vec<Sym> = c.get_string(&t.path("tag")).iter().map(|s| Sym::new(s)).collect();
        tags.extend(strings(c.get_list(&t.path("tags"))).iter().map(|s| Sym::new(s)));
        if tags.is_empty() {
            tags.push(Sym::new("abc"));
        }
        TranslatorOptions {
            delimiters: c
                .get_string(&t.path("delimiter"))
                .or_else(|| c.get_string("speller/delimiter"))
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| " ".into()),
            tags,
            contextual_suggestions: c.get_bool(&t.path("contextual_suggestions")).unwrap_or(false),
            enable_completion: c.get_bool(&t.path("enable_completion")).unwrap_or(true),
            strict_spelling: c.get_bool(&t.path("strict_spelling")).unwrap_or(false),
            initial_quality: c.get_double(&t.path("initial_quality")).unwrap_or(0.0),
            max_sentences: c.get_int(&t.path("max_sentences")).unwrap_or(1).clamp(1, 100),
            sentence_cutoff_threshold: c.get_double(&t.path("sentence_cutoff_threshold")).unwrap_or(0.1),
            preedit_format: format("preedit_format"),
            comment_format: format("comment_format"),
            user_dict_disabling_patterns: strings(c.get_list(&t.path("disable_user_dict_for_patterns")))
                .iter()
                .filter_map(|p| Regex::new_full(p).ok())
                .collect(),
            blacklist: Rc::new(strings(c.get_list(&t.path("dictionary_exclude"))).into_iter().collect()),
        }
    }
    pub fn is_user_dict_disabled_for(&self, input: &str) -> bool {
        self.user_dict_disabling_patterns.iter().any(|p| p.is_match(input))
    }
}

/// `tags:` of a filter: which segments it applies to. Empty means all.
pub struct TagMatching(Vec<Sym>);
impl TagMatching {
    pub fn new(t: &Ticket) -> TagMatching {
        TagMatching(strings(t.schema.config.get_list(&t.path("tags"))).iter().map(|s| Sym::new(s)).collect())
    }
    pub fn matches(&self, segment: &Segment) -> bool {
        self.0.is_empty() || segment.has_any_tag_in(&self.0)
    }
}
