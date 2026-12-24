// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/punctuator.{h,cc}: punctuation keys, the segments they make and their candidates.
use crate::candidate::*;
use crate::composition::*;
use crate::engine::*;
use crate::gear::processors::ByteSet;
use crate::gear::shape;
use crate::key::*;
use crate::sym;
use crate::sym::Sym;
use crate::translation::*;
use rime_config::Item;
use std::cell::Cell;
use std::rc::Rc;

/// `punctuator/half_shape` or `punctuator/full_shape`.
struct Mapping {
    map: Item,
    /// The definitions of single characters, by character.
    keys: [Item; 128],
}
impl Mapping {
    fn new(map: Item) -> Mapping {
        let mut keys = [const { Item::NULL }; 128];
        for (k, v) in map.as_map().into_iter().flatten() {
            if let [b @ 0..=127] = k.as_bytes() {
                keys[*b as usize] = v.clone();
            }
        }
        Mapping { map, keys }
    }
    fn defines(&self, ch: u8) -> bool {
        self.keys.get(ch as usize).is_some_and(|i| !i.is_null())
    }
}

struct PunctConfig {
    half: Mapping,
    full: Mapping,
    /// Named groups like "/fh"; only the translator looks at them.
    symbols: Item,
    digit_separators: ByteSet,
    digit_separator_commit: bool,
    /// The shape last used, to complain only once about a missing mapping.
    shape: Cell<Option<bool>>,
}
impl PunctConfig {
    fn new(t: &Ticket, load_symbols: bool) -> PunctConfig {
        let c = &t.schema.config;
        let config = PunctConfig {
            half: Mapping::new(c.get_item("punctuator/half_shape")),
            full: Mapping::new(c.get_item("punctuator/full_shape")),
            symbols: if load_symbols { c.get_item("punctuator/symbols") } else { Item::NULL },
            digit_separators: ByteSet::of(c.get_str("punctuator/digit_separators").unwrap_or(".:")),
            digit_separator_commit: c.get_str("punctuator/digit_separator_action") == Some("commit"),
            shape: Cell::new(None),
        };
        config.mapping(t.engine);
        config
    }
    fn mapping(&self, engine: &Engine) -> (&Mapping, bool) {
        let full = engine.get_option(sym!("full_shape"));
        let m = if full { &self.full } else { &self.half };
        if self.shape.get() != Some(full) {
            self.shape.set(Some(full));
            if !m.map.is_map() {
                engine.env.log("missing punctuation mapping.");
            }
        }
        (m, full)
    }
    /// PunctConfig::GetPunctDefinition for names of any length.
    fn definition(&self, engine: &Engine, name: &str) -> Option<&Item> {
        let look = |map: &'_ Item| map.as_map().is_some_and(|m| m.has_key(name));
        let m = &self.mapping(engine).0.map;
        let map = if look(m) { m } else { &self.symbols };
        map.as_map()?.get(name).filter(|i| !i.is_null())
    }
}

/// Recognizes the first part of patterns like 3.14 12:30 1,000 1'000
fn is_after_number(engine: &Engine) -> bool {
    engine.commit_history.borrow().0.back().is_some_and(|r| {
        r.text.as_bytes().last().is_some_and(u8::is_ascii_digit) && (r.ty == sym!("thru") || r.ty == sym!("raw"))
    })
}
fn is_after_digit_separator(engine: &Engine) -> bool {
    let first = engine.composition.borrow().first().map(|s| (s.length, s.has_tag(sym!("punct_number"))));
    first.is_some_and(|(length, is_number)| is_number && length == engine.input_len())
}
fn punctuation_is_translated(engine: &Engine, tag: Sym) -> bool {
    let last = engine.composition.borrow().last().filter(|s| s.has_tag(tag)).cloned();
    last.and_then(|s| s.selected_candidate()).is_some_and(|c| c.ty.get() == sym!("punct"))
}

struct Punctuator {
    config: PunctConfig,
    use_space: bool,
    /// Keys that can mean anything here, in either shape. All others are done after one test.
    concerned: ByteSet,
    /// Which half of a pair comes next; for half shape, then for full shape.
    odd: [Cell<bool>; 256],
}

pub fn create_processor(t: &Ticket) -> Option<Rc<dyn Processor>> {
    let config = PunctConfig::new(t, false);
    let concerned = (0x20..0x7f).filter(|&b: &u8| {
        config.half.defines(b)
            || config.full.defines(b)
            || config.digit_separators.contains(b)
            || b == b' '
            || b.is_ascii_digit()
    });
    Some(Rc::new(Punctuator {
        concerned: ByteSet::of_bytes(concerned),
        use_space: t.schema.config.get_bool("punctuator/use_space").unwrap_or(false),
        odd: [const { Cell::new(false) }; 256],
        config,
    }))
}

impl Processor for Punctuator {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        let Ok(ch @ 0x20..0x7f) = u8::try_from(key.keycode) else { return ProcessResult::Noop };
        if !self.concerned.contains(ch) || key.modifier & (RELEASE | CONTROL | ALT | SUPER) != 0 {
            return ProcessResult::Noop;
        }
        if engine.get_option(sym!("ascii_punct")) {
            return ProcessResult::Noop;
        }
        if (ch.is_ascii_digit() || ch == b' ') && is_after_digit_separator(engine) {
            // pushing the key directly may cause it to be translated
            let (start, end) = engine.composition.borrow().first().map_or((0, 0), |s| (s.start, s.end));
            let mut s = {
                let input = engine.input();
                // sic: the end is used as a length; the segment starts at 0 anyway
                input.get(start..(start + end).min(input.len())).unwrap_or("").to_string()
            };
            s.push(ch as char);
            engine.abort_composition();
            engine.push_input(&s);
            engine.commit();
            return ProcessResult::Accepted;
        }
        if !self.use_space && ch == b' ' && engine.is_composing() {
            return ProcessResult::Noop;
        }
        if self.convert_digit_separator(engine, ch) {
            return ProcessResult::Accepted;
        }
        let (mapping, full) = self.config.mapping(engine);
        let definition = &mapping.keys[ch as usize];
        if definition.is_null() {
            return ProcessResult::Noop;
        }
        if definition.is_list() && self.alternate(engine, ch) {
            return ProcessResult::Accepted;
        }
        if !self.reconvert_digit_separator(engine, ch) {
            engine.push_input_char(ch as char);
        }
        if punctuation_is_translated(engine, sym!("punct")) {
            if definition.is_value() {
                engine.confirm_current_selection();
            } else if let Some(m) = definition.as_map() {
                if m.has_key("commit") {
                    engine.commit();
                } else if m.has_key("pair") {
                    self.pair(engine, &self.odd[ch as usize + if full { 128 } else { 0 }]);
                }
            }
        }
        ProcessResult::Accepted
    }
}
impl Punctuator {
    fn convert_digit_separator(&self, engine: &Engine, ch: u8) -> bool {
        if !self.config.digit_separators.contains(ch)
            || !engine.composition.borrow().is_empty()
            || !is_after_number(engine)
        {
            return false;
        }
        engine.push_input_char(ch as char);
        if punctuation_is_translated(engine, sym!("punct_number")) {
            if self.config.digit_separator_commit {
                engine.commit();
            } else {
                engine.composition.borrow_mut().forward();
            }
        }
        true
    }
    /// The same punctuation key again gives access to its usual meaning.
    fn reconvert_digit_separator(&self, engine: &Engine, ch: u8) -> bool {
        if self.config.digit_separators.is_empty() || engine.input().as_bytes() != [ch] {
            return false;
        }
        {
            let mut comp = engine.composition.borrow_mut();
            let Some(segment) = comp.first_mut().filter(|s| s.has_tag(sym!("punct_number"))) else { return false };
            segment.tags.remove(sym!("punct_number"));
            segment.tags.insert(sym!("punct"));
            segment.status = Status::Void;
        }
        engine.reopen_previous_segment();
        true
    }
    /// The same key again: on to the next candidate.
    fn alternate(&self, engine: &Engine, ch: u8) -> bool {
        let Some(segment) = engine.composition.borrow().last().cloned() else { return false };
        if segment.status == Status::Void
            || !segment.has_tag(sym!("punct"))
            || engine.input().as_bytes().get(segment.start..segment.end) != Some(&[ch])
        {
            return false;
        }
        let Some(menu) = segment.menu.filter(|m| m.prepare(segment.selected_index + 2) != 0) else {
            engine.env.log(&format!("missing candidate for punctuation '{}'.", ch as char));
            return false;
        };
        if let Some(s) = engine.composition.borrow_mut().last_mut() {
            s.selected_index = (s.selected_index + 1) % menu.candidate_count();
            s.status = Status::Guess;
        }
        true
    }
    fn pair(&self, engine: &Engine, odd: &Cell<bool>) -> bool {
        let Some(segment) = engine.composition.borrow().last().cloned() else { return false };
        if segment.status == Status::Void || !segment.has_tag(sym!("punct")) {
            return false;
        }
        if segment.menu.is_none_or(|m| m.prepare(2) < 2) {
            engine.env.log("missing candidate for paired punctuation.");
            return false;
        }
        if let Some(s) = engine.composition.borrow_mut().last_mut() {
            s.selected_index = (s.selected_index + odd.get() as usize) % 2;
        }
        odd.set(!odd.get());
        engine.confirm_current_selection();
        true
    }
}

struct PunctSegmentor {
    config: PunctConfig,
}
pub fn create_segmentor(t: &Ticket) -> Option<Rc<dyn Segmentor>> {
    Some(Rc::new(PunctSegmentor { config: PunctConfig::new(t, false) }))
}
impl Segmentor for PunctSegmentor {
    fn proceed(&self, engine: &Engine, segmentation: &mut Composition) -> bool {
        let k = segmentation.current_start();
        let input = segmentation.input().as_bytes();
        let Some(&ch) = input.get(k) else { return false }; // no chance for others too
        if !(0x20..0x7f).contains(&ch) || !(self.config.half.defines(ch) || self.config.full.defines(ch)) {
            return true;
        }
        if !self.config.mapping(engine).0.defines(ch) {
            return true;
        }
        let mut segment = Segment::new(k, k + 1);
        if k == 0 && self.config.digit_separators.contains(ch) && is_after_number(engine) {
            // a space that follows is to be committed directly
            if input.get(k + 1) == Some(&b' ') {
                segment.end += 1;
            }
            segment.tags.insert(sym!("punct_number"));
        } else {
            segment.tags.insert(sym!("punct"));
        }
        segmentation.add_segment(segment);
        false // exclusive
    }
}

/// 〔半角〕 or 〔全角〕 for a single character that has a counterpart in the other shape.
fn shape_comment(punct: &str) -> &'static str {
    let mut chars = punct.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return "" };
    match c as u32 {
        0x20..=0x7e | 0xff61..=0xff9f | 0xffa0..=0xffdc | 0xffe8..=0xffee => "〔半角〕",
        0xa2 | 0xa3 | 0xa5 | 0xa6 | 0xac | 0xaf | 0x2985 | 0x2986 => "〔半角〕",
        0x3000 | 0xff01..=0xff5e | 0x30a1..=0x30fc | 0x3001 | 0x3002 | 0x300c | 0x300d => "〔全角〕",
        0x309b | 0x309c | 0x3131..=0x3164 | 0xff5f | 0xff60 | 0xffe0..=0xffe6 => "〔全角〕",
        0x2190..=0x2193 | 0x2502 | 0x25a0 | 0x25cb => "〔全角〕",
        _ => "",
    }
}
fn candidate(punct: &str, segment: &Segment) -> CandRef {
    let one_key = segment.end - segment.start == 1;
    let preedit = if one_key { punct } else { "" };
    Rc::new(Candidate::simple_full(
        sym!("punct"),
        segment.start,
        segment.end,
        punct,
        shape_comment(punct),
        preedit,
    ))
}

struct PunctTranslator {
    config: PunctConfig,
    formatter: Rc<dyn Formatter>,
}
pub fn create_translator(t: &Ticket) -> Option<Rc<dyn Translator>> {
    Some(Rc::new(PunctTranslator { config: PunctConfig::new(t, true), formatter: shape::new_formatter(t) }))
}
impl Translator for PunctTranslator {
    fn query(&self, engine: &Engine, input: &str, segment: &Segment) -> Option<BoxTranslation> {
        let unique = |text: &str| -> Option<BoxTranslation> {
            Some(Box::new(UniqueTranslation::new(Some(candidate(text, segment)))))
        };
        if segment.has_tag(sym!("punct_number")) {
            if input.is_empty() {
                return None;
            }
            let mut punct = input.to_string();
            self.formatter.format(engine, &mut punct);
            return unique(&punct);
        }
        if !segment.has_tag(sym!("punct")) {
            return None;
        }
        let definition = self.config.definition(engine, input)?;
        if let Some(text) = definition.as_str() {
            return unique(text);
        }
        if let Some(list) = definition.as_list() {
            return self.translate_list(engine, input, segment, list, "alternating");
        }
        let map = definition.as_map()?;
        if map.has_key("commit") {
            match definition.get("commit").as_str() {
                Some(text) => return unique(text),
                None => engine.env.log(&format!("unrecognized punct definition for '{input}'.")),
            }
        }
        if map.has_key("pair") {
            let pair = definition.get("pair");
            let Some(list) = pair.as_list().filter(|l| l.len() == 2) else {
                engine.env.log(&format!("unrecognized pair definition for '{input}'."));
                return None;
            };
            return self.translate_list(engine, input, segment, list, "paired");
        }
        None
    }
}
impl PunctTranslator {
    fn translate_list(
        &self,
        engine: &Engine,
        key: &str,
        segment: &Segment,
        list: &[Item],
        kind: &str,
    ) -> Option<BoxTranslation> {
        let mut translation = FifoTranslation::default();
        for (i, item) in list.iter().enumerate() {
            match item.as_str() {
                Some(text) => translation.append(candidate(text, segment)),
                None => engine.env.log(&format!("invalid {kind} punct at index {i} for '{key}'.")),
            }
        }
        if translation.size() == 0 || kind == "paired" && translation.size() != 2 {
            engine.env.log(&format!("invalid number of candidates for {kind} punct '{key}'."));
            return None;
        }
        Some(Box::new(translation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gear::processors::tests::Keyboard;

    const EXPRESS: &str = "[recognizer, speller, punctuator, selector, navigator, express_editor]";

    #[test]
    fn keys_that_commit() {
        let k = Keyboard::new(EXPRESS, &[]);
        assert_eq!(k.types(",-"), "，-");
        assert_eq!(k.types("\"ni\""), "“你”", "both halves of the pair in turn");
        assert_eq!(k.types("\"\""), "“”");
        assert_eq!(k.types("ni,"), "你，");
        assert_eq!(k.types("{Control+comma}"), "");
        k.session.engine.set_option("ascii_punct", true);
        assert_eq!(k.types(",\""), ",\"");
    }

    #[test]
    fn the_same_key_again_alternates() {
        let k = Keyboard::new(EXPRESS, &[]);
        let after = |keys| {
            k.session.clear_composition();
            k.types(keys);
            k.page()
        };
        assert_eq!(after("/"), "[、] / ／");
        assert_eq!(after("//"), "、 [/] ／");
        assert_eq!(after("////"), "[÷]");
        assert_eq!(after("/////"), "[、] / ／");
        assert_eq!(k.types("//{space}"), "／");
        assert_eq!(k.types("ni//{space}"), "你/");
    }

    #[test]
    fn shapes() {
        let k = Keyboard::new(EXPRESS, &[]);
        k.session.engine.set_option("full_shape", true);
        k.types("/");
        assert_eq!(k.page(), "[／] ÷");
        assert_eq!(k.types("{Escape},-"), "，－", "what has no definition is only made wide");
        assert!(k.log.borrow().is_empty());
        let k = Keyboard::new(EXPRESS, &[("punctuator/full_shape", "nothing")]);
        k.session.engine.set_option("full_shape", true);
        k.types(",,");
        assert_eq!(k.log.borrow().iter().filter(|m| *m == "missing punctuation mapping.").count(), 1);
    }

    #[test]
    fn numbers() {
        let k = Keyboard::new(EXPRESS, &[]);
        assert_eq!(k.types("3."), "3");
        assert_eq!((k.input().as_str(), k.preedit().as_str()), (".", "."), "not yet decided");
        assert_eq!(k.types("14"), ".14");
        assert_eq!(k.types("3. "), "3. ");
        assert_eq!(k.types("3.."), "3。", "the same key again gives access to the full stop");
        assert_eq!(k.types("3.a{space}"), "3.啊");
        assert_eq!(k.types("a{space}."), "啊。");
        let with = |key, value| Keyboard::new(EXPRESS, &[(key, value)]);
        let k = with("punctuator/digit_separator_action", "commit");
        assert_eq!(k.types("3."), "3.");
        assert_eq!(k.input(), "");
        assert_eq!(with("punctuator/digit_separators", "''").types("3."), "3。");
        assert_eq!(with("punctuator/digit_separators", "','").types("3,1"), "3,1");
    }

    #[test]
    fn space_as_punctuation() {
        let space = ("punctuator/half_shape", "{' ': {commit: '_'}}");
        let k = Keyboard::new(EXPRESS, &[space]);
        assert_eq!(k.types(" "), "_");
        assert_eq!(k.types("ni "), "你");
        let k = Keyboard::new(EXPRESS, &[space, ("punctuator/use_space", "true")]);
        assert_eq!(k.types("ni "), "你_");
    }

    #[test]
    fn symbols_by_name() {
        let settings =
            [("punctuator/symbols", "{/fh: [©, ®], ',': no}"), ("recognizer/patterns", "{punct: '^/[a-z]+$'}")];
        let k = Keyboard::new(EXPRESS, &settings);
        assert_eq!(k.types("/fh2"), "®");
        assert_eq!(k.types(","), "，", "a key has priority over a name");
    }

    #[test]
    fn definitions_that_make_no_sense() {
        let definitions = "{'#': [[x], ok], '%': [[x]], '&': {commit: [x], pair: [a, b]}, '*': {pair: [a]}, '(': {other: x}}";
        let k = Keyboard::new(EXPRESS, &[("punctuator/half_shape", definitions)]);
        let after = |keys: &str| {
            k.session.clear_composition();
            k.log.borrow_mut().clear();
            let text = k.types(keys);
            (text, k.input(), k.page(), k.log.borrow().len())
        };
        let state = |text: &str, input: &str, page: &str, log| (text.to_string(), input.to_string(), page.to_string(), log);
        assert_eq!(after("#"), state("", "#", "[ok]", 1));
        assert_eq!(after("%"), state("", "%", "", 2));
        assert_eq!(after("&"), state("a", "", "", 1), "still a pair in the eyes of the translator, but committed");
        assert_eq!(after("*"), state("", "*", "", 1));
        assert_eq!(after("("), state("", "(", "", 0));
    }

    #[test]
    fn which_shape() {
        for (comment, characters) in [("〔半角〕", "a~¥｡ﾟￂ￨"), ("〔全角〕", "　！～、。「」アーㄱ￥→■○"), ("", "÷…·啊")] {
            for c in characters.chars() {
                assert_eq!(shape_comment(&c.to_string()), comment, "{c}");
            }
        }
        assert_eq!(shape_comment("——"), "");
        assert_eq!(shape_comment(""), "");
    }
}
