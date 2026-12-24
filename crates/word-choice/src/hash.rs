// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A hash of text that can be put together from the hashes of its parts.

const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TextHash {
    value: u64,
    /// `FACTOR` to the power of the number of characters.
    power: u64,
}
impl Default for TextHash {
    fn default() -> TextHash {
        TextHash { value: 0, power: 1 }
    }
}
impl TextHash {
    pub fn of(text: &str) -> TextHash {
        text.chars().fold(TextHash::default(), |h, c| h.then_char(c))
    }
    fn then_char(self, c: char) -> TextHash {
        TextHash { value: self.value.wrapping_mul(FACTOR).wrapping_add(c as u64 + 1), power: self.power.wrapping_mul(FACTOR) }
    }
    pub fn then(self, next: TextHash) -> TextHash {
        TextHash { value: self.value.wrapping_mul(next.power).wrapping_add(next.value), power: self.power.wrapping_mul(next.power) }
    }
    /// The bits well mixed: the value itself is a polynomial.
    pub fn finish(self) -> u64 {
        let mut x = self.value ^ self.value >> 32;
        x = x.wrapping_mul(0xd6e8_feb8_6659_fd93);
        x ^= x >> 32;
        x = x.wrapping_mul(0xd6e8_feb8_6659_fd93);
        x ^ x >> 32
    }
}
/// For maps whose keys are hashes.
pub(crate) type Direct = std::hash::BuildHasherDefault<Same>;
#[derive(Default)]
pub(crate) struct Same(u64);
impl std::hash::Hasher for Same {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {}
    fn write_u64(&mut self, x: u64) {
        self.0 = x;
    }
}
pub fn hash_text(text: &str) -> u64 {
    TextHash::of(text).finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parts_make_the_whole() {
        assert_eq!(TextHash::of("我们").then(TextHash::of("明天去")), TextHash::of("我们明天去"));
        assert_eq!(TextHash::default().then(TextHash::of("好")), TextHash::of("好"));
        assert_ne!(hash_text("我们"), hash_text("们我"));
    }
}
