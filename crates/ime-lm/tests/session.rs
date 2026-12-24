// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What a session does with a real model. The file is not in the repository (see MODEL.md): without IME_LM_MODEL or
//! a folder `models` in the project these tests pass without testing anything, and say so.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ime_lm::{Model, Scorer, State};

fn model() -> Option<Arc<Model>> {
    static MODEL: OnceLock<Option<Arc<Model>>> = OnceLock::new();
    let open = || {
        let models = std::env::var("MODELS").unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../../models").into());
        // under Wine the folders of Linux are on drive Z
        let places = [
            std::env::var("IME_LM_MODEL").unwrap_or_default(),
            format!("{models}/vimeml-int8-2.ime"),
            format!("Z:{models}/vimeml-int8-2.ime"),
        ];
        let Some(path) = places.iter().map(PathBuf::from).find(|p| p.is_file()) else {
            eprintln!("no model file: nothing tested");
            return None;
        };
        Some(Arc::new(Model::open(&path).unwrap()))
    };
    MODEL.get_or_init(open).clone()
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn total(row: &[f32]) -> f32 {
    row.iter().map(|p| p.exp()).sum()
}

#[test]
fn context_decides() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model, 1);
    let mut first = |context: &str, candidates: &[&str]| {
        s.set_context(context);
        let scores = s.score(candidates, later());
        let best = (0..candidates.len()).max_by(|&a, &b| scores[a].unwrap().total_cmp(&scores[b].unwrap())).unwrap();
        candidates[best].to_string()
    };
    assert_eq!(first("我们明天一起去", &["迟返", "吃饭", "持反"]), "吃饭");
    assert_eq!(first("这个数学公", &["是", "式", "事", "市"]), "式");
    assert_eq!(first("他在公安局当警", &["茶", "查", "察", "叉"]), "察");
}

#[test]
fn odd_input_is_harmless() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model, 1);
    assert!(s.score(&[], later()).is_empty());
    assert_eq!(s.before_last(), None);
    assert_eq!(s.context_tail(3).count(), 0);
    let long = "很长的一句话".repeat(60);
    let candidates = ["", "\n", "\0", "👨‍👩‍👧", "a b", "𠮷野家", &long, "好", "好"];
    for context in ["", "\n", " ", "今天\n天气", "\0\u{10FFFF}", "天气很"] {
        s.set_context(context);
        let scores = s.score(&candidates, later());
        assert_eq!(scores.len(), candidates.len());
        assert_eq!(scores[6], None, "longer than the model can read");
        assert!(scores.iter().enumerate().all(|(i, p)| i == 6 || p.is_some_and(f32::is_finite)), "{scores:?}");
        assert_eq!(scores[7], scores[8]);
    }
    // States that were never given out.
    assert!(s.log_probs(State(u32::MAX)).is_empty() && s.log_probs(State(639)).is_empty());
    let mut out = Vec::new();
    assert!(!s.extend(&[(s.context_state(), 5000), (State(639), 1)], &mut out) && out.is_empty());
    assert!(!s.extend(&[(s.context_state(), u32::MAX)], &mut out) && out.is_empty());
    assert_eq!(s.child(s.context_state(), 5000), None);
}

#[test]
fn deadline_in_the_past() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model, 1);
    s.set_context("今天天气很好，我们去公园");
    let candidates = ["玩", "晚饭后散步", "完全不一样的地方"];
    let early = s.score(&candidates, Instant::now());
    // One token needs nothing but what the context gave.
    assert!(early[0].is_some() && early[2].is_none(), "{early:?}");
    let full = s.score(&candidates, later());
    assert!(full.iter().all(Option::is_some));
    // What was done stays: now there is nothing left to run.
    assert_eq!(s.score(&candidates, Instant::now()), full);
}

#[test]
fn search_interface() {
    let Some(model) = model() else { return };
    let vocabulary = model.tokenizer();
    let id = |text: &str| (0..vocabulary.len() as u32).find(|&t| vocabulary.piece(t) == text).unwrap();
    let mut s = Scorer::with_capacity(model.clone(), 2, 6);
    s.set_context("没关");
    assert!((total(s.log_probs(s.context_state())) - 1.0).abs() < 1e-3);
    let tail: Vec<(State, String)> =
        s.context_tail(3).map(|(state, t)| (state, vocabulary.piece(t).to_string())).collect();
    assert_eq!(tail.iter().map(|t| t.1.as_str()).collect::<String>(), "没关");
    assert!(tail.iter().all(|t| (total(s.log_probs(t.0)) - 1.0).abs() < 1e-3));
    assert_eq!(s.before_last().unwrap().0, tail.last().unwrap().0);

    let (a, b, c) = (id("你"), id("好"), id("世界"));
    let start = s.context_state();
    let mut out = Vec::new();
    // The same pair twice is one hypothesis.
    assert!(s.extend(&[(start, a), (start, b), (start, a)], &mut out));
    assert!(out[0] == out[2] && out[0] != out[1] && s.child(start, a) == Some(out[0]));
    let mut next = Vec::new();
    assert!(s.extend(&[(out[0], b), (out[1], c)], &mut next));
    // 4 of 6 places are taken: three more do not fit, and nothing changes.
    let row = s.log_probs(next[0]).to_vec();
    let mut none = Vec::new();
    assert!(!s.extend(&[(next[0], a), (next[0], b), (next[1], a)], &mut none) && none.is_empty());
    assert_eq!(s.child(next[0], a), None);
    // Keep one path.
    s.make_room(&[next[0]]);
    assert!(s.child(start, a) == Some(out[0]) && s.child(out[0], b) == Some(next[0]) && s.child(start, b).is_none());
    assert_eq!(s.log_probs(next[0]), row);
    assert!(s.extend(&[(next[0], a), (next[0], b), (next[0], c), (start, c)], &mut none));
    assert_eq!(none.len(), 4);
}

#[test]
fn committing_keeps_the_path() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model.clone(), 1);
    s.set_context("我们明天一起去");
    s.score(&["吃饭吧大家都来", "看电影"], later());
    s.set_context("我们明天一起去吃饭吧");
    let warm = s.score(&["大家都来", "打架", "大"], later());
    let mut fresh = Scorer::new(model, 1);
    fresh.set_context("我们明天一起去吃饭吧");
    for (a, b) in warm.iter().zip(fresh.score(&["大家都来", "打架", "大"], later())) {
        // int8 inputs: a last bit that differs may move an input to the next integer.
        assert!((a.unwrap() - b.unwrap()).abs() < 0.5, "{a:?} {b:?}");
    }
}

#[test]
fn line_breaks_are_spaces() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model, 1);
    let mut scores = |context: &str| {
        s.set_context(context);
        s.score(&["好的", "号的"], later())
    };
    let expected = scores("明天去吗 都可以");
    for context in ["明天去吗\n都可以", "明天去吗\r\n都可以", "\n明天去吗\n\n都可以"] {
        assert_eq!(scores(context), expected);
    }
}

/// A text that grows far beyond what the model reads, once from its beginning and once as a sliding window.
#[test]
fn long_texts() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model, 1);
    let text: String = "这是一段很长的文字，用来看看前文超过模型能读的长度以后会怎么样。Then some English, 然后又是中文。".repeat(20);
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).skip(1).step_by(7).collect();
    for &end in &ends {
        s.set_context(&text[..end]);
        assert!(s.score(&["的", "然后呢"], later()).iter().all(Option::is_some));
    }
    for &end in &ends {
        let mut start = end.saturating_sub(300);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        s.set_context(&text[start..end]);
        assert!(s.score(&["的", "然后呢"], later()).iter().all(Option::is_some));
    }
}

/// Somebody clicks into another text and types: the first key only gets the last words of it, and the rest is read in
/// parts while he does not press a key.
#[test]
fn little_time() {
    let Some(model) = model() else { return };
    let same = |a: &[Option<f32>], b: &[Option<f32>]| a.iter().zip(b).all(|(a, b)| (a.unwrap() - b.unwrap()).abs() < 0.5);
    let candidates = ["吃饭", "持反", "公园"];
    let text = "昨天下了一整天的雨，今天终于放晴了。早上醒来的时候，阳光已经照到了床上，窗外的鸟也在叫。我给他打了电话，问他中午想不想一起出去";
    let mut expected = Scorer::new(model.clone(), 1);
    expected.set_context(text);
    let whole = expected.score(&candidates, later());

    let mut s = Scorer::new(model, 1);
    s.set_context("另一个地方的文字，和这里没有关系");
    let before = s.context_tokens_read();
    assert!(!s.set_context_within(text, 8), "not all of it");
    assert!(s.context_tokens_read() - before <= 9);
    let short = s.score(&candidates, later());
    assert!(short[0] > short[1], "even the last words help: {short:?}");
    // asked again in the middle of a word, nothing changes
    assert!(!s.set_context_within(text, 8));
    assert_eq!(s.score(&candidates, later()), short);
    let mut parts = 0;
    loop {
        let before = s.context_tokens_read();
        if !s.read_ahead(text, 8) {
            break;
        }
        assert!(s.context_tokens_read() - before <= 8);
        // what is in use does not notice
        assert_eq!(s.score(&candidates, later()), short);
        parts += 1;
    }
    assert!((3..8).contains(&parts), "{parts}");
    let before = s.context_tokens_read();
    let longer = format!("{text}吃饭");
    assert!(s.set_context_within(&longer, 8), "there is time enough now");
    assert!(s.context_tokens_read() - before <= 8);
    expected.set_context(&longer);
    assert!(same(&s.score(&candidates, later()), &expected.score(&candidates, later())));
    s.set_context(text);
    assert!(same(&s.score(&candidates, later()), &whole));
}

/// Words that were hypotheses before they were chosen are part of the context; it can be left and taken up again.
#[test]
fn chosen_words_stay_when_the_place_changes() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model.clone(), 1);
    s.set_context("我们明天一起去");
    s.score(&["吃饭吧大家都来", "看电影"], later());
    s.set_context("我们明天一起去吃饭吧大家都");
    s.set_context("这里是别的东西");
    s.set_context("我们明天一起去吃饭吧大家都");
    let mut fresh = Scorer::new(model, 1);
    fresh.set_context("我们明天一起去吃饭吧大家都");
    let candidates = ["来", "赖", "有空"];
    for (a, b) in s.score(&candidates, later()).iter().zip(fresh.score(&candidates, later())) {
        assert!((a.unwrap() - b.unwrap()).abs() < 0.5, "{a:?} {b:?}");
    }
}

/// Typing goes on and on without a pause: the last words grow, and never beyond what the model can read.
#[test]
fn no_pause_at_all() {
    let Some(model) = model() else { return };
    let mut s = Scorer::new(model, 1);
    let mut text = "前面已经有很多文字了，".repeat(12);
    for i in 0..60 {
        let word = ["今天", "天气", "很好", "，", "我们", "出去", "走走"][i % 7];
        s.set_context_within(&text, 6);
        assert!(s.score(&[word, "的"], later()).iter().all(Option::is_some), "{i}");
        text.push_str(word);
    }
}
