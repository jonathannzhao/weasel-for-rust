// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! A word together with how it was found: DictEntry of vocabulary.h.
use compact_str::CompactString;
use smallvec::SmallVec;

pub type Code = SmallVec<[i32; 8]>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DictEntry {
    pub text: CompactString,
    pub comment: CompactString,
    pub preedit: CompactString,
    /// Syllable ids of the attached dictionary.
    pub code: Code,
    /// The code as a string, for words that are not made of syllables.
    pub custom_code: CompactString,
    pub weight: f64,
    /// Total length of the parts of the input that spell a syllable in full.
    pub quality_len: f64,
    pub commit_count: i32,
    pub remaining_code_length: u32,
    /// Non-zero for predictions: how many syllables were typed.
    pub matching_code_size: u32,
}
impl DictEntry {
    pub fn is_exact_match(&self) -> bool {
        self.matching_code_size == 0 || self.matching_code_size as usize == self.code.len()
    }
    pub fn is_predictive_match(&self) -> bool {
        self.matching_code_size != 0 && (self.matching_code_size as usize) < self.code.len()
    }
}
