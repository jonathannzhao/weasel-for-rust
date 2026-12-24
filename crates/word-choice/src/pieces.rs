// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The tokens of the model that are written in Chinese characters, by pronunciation.
use crate::hash::{Direct, hash_text};
use std::collections::{BTreeMap, HashMap};

/// A way to read a token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub token: u32,
    /// How usual this reading is for the text, as a logarithm: 的 is hardly ever read "di".
    pub share: f32,
}

#[derive(Default, Clone, Debug)]
struct Node {
    parent: u32,
    syllable: u32,
    children: (u32, u32),
    readings: (u32, u32),
}

/// A trie of syllables. Node 0 is the root.
pub struct Pieces {
    nodes: Vec<Node>,
    readings: Vec<Reading>,
    /// Where the readings of each token are.
    nodes_of: HashMap<u32, Vec<u32>>,
    usual: Vec<f32>,
}
impl Pieces {
    pub const ROOT: u32 = 0;

    #[inline]
    pub fn child(&self, node: u32, syllable: u32) -> Option<u32> {
        let (from, to) = self.nodes[node as usize].children;
        let children = &self.nodes[from as usize..to as usize];
        children.binary_search_by_key(&syllable, |n| n.syllable).ok().map(|i| from + i as u32)
    }
    #[inline]
    pub fn readings(&self, node: u32) -> &[Reading] {
        let (from, to) = self.nodes[node as usize].readings;
        &self.readings[from as usize..to as usize]
    }
    #[inline]
    pub fn is_leaf(&self, node: u32) -> bool {
        self.nodes[node as usize].children.0 == self.nodes[node as usize].children.1
    }
    /// The syllables on the way to a node.
    pub fn code(&self, mut node: u32, out: &mut Vec<u32>) {
        let at = out.len();
        while node != Self::ROOT {
            out.push(self.nodes[node as usize].syllable);
            node = self.nodes[node as usize].parent;
        }
        out[at..].reverse();
    }
    /// How usual it is to read `token` as `code`.
    pub fn share(&self, token: u32, code: &[u32]) -> Option<f32> {
        let node = code.iter().try_fold(Self::ROOT, |n, &s| self.child(n, s))?;
        self.readings(node).iter().find(|r| r.token == token).map(|r| r.share)
    }
    pub fn len(&self) -> usize {
        self.readings.len()
    }
    pub fn is_empty(&self) -> bool {
        self.readings.is_empty()
    }
    /// How often each token is used according to the dictionary, by number; 0 for those that it does not have.
    pub fn usual(&self) -> &[f32] {
        &self.usual
    }

    /// The readings of some tokens without their first syllables.
    pub(crate) fn joining(&self, tokens: &[u32], skip: usize) -> Vec<(Vec<u32>, Reading)> {
        let mut list = Vec::new();
        let mut code = Vec::new();
        for &t in tokens {
            for &n in self.nodes_of.get(&t).map_or(&[][..], |n| n) {
                code.clear();
                self.code(n, &mut code);
                if code.len() > skip {
                    list.extend(self.readings(n).iter().filter(|r| r.token == t).map(|r| (code[skip..].to_vec(), *r)));
                }
            }
        }
        list
    }
    pub(crate) fn new(mut list: Vec<(Vec<u32>, Reading)>) -> Pieces {
        list.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.token.cmp(&b.1.token)));
        let mut p = Pieces { nodes: vec![Node::default()], readings: Vec::with_capacity(list.len()), nodes_of: HashMap::new(), usual: Vec::new() };
        // breadth first, so that the children of a node are side by side
        let mut queue = std::collections::VecDeque::from([(0u32, 0..list.len(), 0usize)]);
        while let Some((node, range, depth)) = queue.pop_front() {
            let here = range.clone().take_while(|&i| list[i].0.len() == depth).count();
            let first = p.readings.len() as u32;
            p.readings.extend(list[range.start..range.start + here].iter().map(|x| x.1));
            p.nodes[node as usize].readings = (first, p.readings.len() as u32);
            let first = p.nodes.len() as u32;
            let mut at = range.start + here;
            while at < range.end {
                let syllable = list[at].0[depth];
                let n = list[at..range.end].iter().take_while(|x| x.0[depth] == syllable).count();
                queue.push_back((p.nodes.len() as u32, at..at + n, depth + 1));
                p.nodes.push(Node { parent: node, syllable, ..Default::default() });
                at += n;
            }
            p.nodes[node as usize].children = (first, p.nodes.len() as u32);
        }
        for n in 0..p.nodes.len() as u32 {
            let (from, to) = p.nodes[n as usize].readings;
            for r in &p.readings[from as usize..to as usize] {
                p.nodes_of.entry(r.token).or_default().push(n);
            }
        }
        p
    }
}

/// Finds out how tokens are read from a dictionary.
#[derive(Default)]
pub struct PieceBuilder {
    /// Tokens by the hash of their text: the dictionary has a million words to be looked up.
    tokens: HashMap<u64, u32, Direct>,
    texts: Vec<(u32, String)>,
    /// Readings that the dictionary has for the text of a token, with weights.
    known: BTreeMap<u32, HashMap<Vec<u32>, f64>>,
    /// Of single characters, whether they are tokens or not.
    chars: HashMap<char, HashMap<u32, f64>>,
}
/// Readings of a character that are rarer than this are not combined into longer tokens.
const MIN_SHARE: f64 = 0.1;
const MAX_READINGS: usize = 6;

impl PieceBuilder {
    /// `tokens`: number and text of those that stand for characters.
    pub fn new<'t>(tokens: impl Iterator<Item = (u32, &'t str)>) -> PieceBuilder {
        let is_han = |c: char| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{3007}' | '\u{20000}'..='\u{3ffff}');
        let texts: Vec<(u32, String)> =
            tokens.filter(|t| !t.1.is_empty() && t.1.chars().all(is_han)).map(|t| (t.0, t.1.to_string())).collect();
        PieceBuilder { tokens: texts.iter().map(|t| (hash_text(&t.1), t.0)).collect(), texts, ..Default::default() }
    }
    /// An entry of the dictionary. `weight` counts how often it is used, on any scale.
    pub fn add(&mut self, text: &str, code: &[u32], weight: f64) {
        if let Some(&t) = self.tokens.get(&hash_text(text)) {
            *self.known.entry(t).or_default().entry(code.to_vec()).or_default() += weight;
        }
        let mut chars = text.chars();
        if let (Some(c), None, &[s]) = (chars.next(), chars.next(), code) {
            *self.chars.entry(c).or_default().entry(s).or_default() += weight;
        }
    }
    fn combine(&self, text: &str) -> HashMap<Vec<u32>, f64> {
        let mut all: Vec<(Vec<u32>, f64)> = vec![(Vec::new(), 1.0)];
        for c in text.chars() {
            let Some(readings) = self.chars.get(&c) else { return HashMap::new() };
            let total: f64 = readings.values().sum::<f64>().max(f64::MIN_POSITIVE);
            let usual: Vec<(u32, f64)> = readings.iter().map(|(&s, &w)| (s, w / total)).filter(|r| r.1 >= MIN_SHARE).collect();
            all = all.iter().flat_map(|(code, p)| usual.iter().map(move |&(s, q)| ([&code[..], &[s]].concat(), p * q))).collect();
            all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            all.truncate(MAX_READINGS);
        }
        all.into_iter().collect()
    }
    pub fn build(self) -> Pieces {
        let mut list = Vec::new();
        for (token, text) in &self.texts {
            let token = *token;
            let combined;
            let readings = match self.known.get(&token) {
                Some(r) => r,
                None => {
                    combined = self.combine(text);
                    &combined
                }
            };
            let total: f64 = readings.values().sum::<f64>();
            for (code, w) in readings {
                let share = if total > 0.0 { (w / total).max(1e-6).ln() } else { -(readings.len() as f64).ln() };
                list.push((code.clone(), Reading { token, share: share as f32 }));
            }
        }
        let mut pieces = Pieces::new(list);
        pieces.usual = vec![0.0; self.texts.iter().map(|t| t.0 as usize + 1).max().unwrap_or(0)];
        for (&t, readings) in &self.known {
            pieces.usual[t as usize] = readings.values().sum::<f64>() as f32;
        }
        pieces
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readings_by_syllable() {
        // 0 de, 1 di, 2 shi, 3 hou, 4 mu
        let mut b = PieceBuilder::new([(10, "的"), (11, "时候"), (12, "目的"), (13, "的时候"), (14, "abc"), (15, "")].into_iter());
        b.add("的", &[0], 990.0);
        b.add("的", &[1], 10.0);
        b.add("时", &[2], 5.0);
        b.add("候", &[3], 5.0);
        b.add("目的", &[4, 1], 7.0);
        let p = b.build();
        assert_eq!(p.len(), 5);
        assert!((p.share(10, &[0]).unwrap() - 0.99f32.ln()).abs() < 1e-6);
        assert!((p.share(10, &[1]).unwrap() - 0.01f32.ln()).abs() < 1e-5);
        // made from its characters: the rare reading is left out
        assert_eq!(p.share(13, &[0, 2, 3]), Some(0.0));
        assert_eq!(p.share(13, &[1, 2, 3]), None);
        assert_eq!(p.share(12, &[4, 1]), Some(0.0));
        let n = p.child(p.child(Pieces::ROOT, 2).unwrap(), 3).unwrap();
        assert_eq!(p.readings(n).iter().map(|r| r.token).collect::<Vec<_>>(), [11]);
        let mut code = Vec::new();
        p.code(n, &mut code);
        assert_eq!(code, [2, 3]);
        assert!(p.is_leaf(n) && !p.is_leaf(Pieces::ROOT));
    }
}
