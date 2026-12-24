// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use crate::Value;

/// Dictionary records in bytewise key order without duplicates, stored as one
/// key blob plus offsets so that a million entries cost three allocations.
#[derive(Clone, Debug, Default)]
pub struct Entries {
    pub(crate) blob: Vec<u8>,
    /// End of key `i` in `blob`; it starts where key `i - 1` ends.
    pub(crate) ends: Vec<u32>,
    pub(crate) values: Vec<Value>,
}

impl Entries {
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The record at position `i` in key order.
    pub fn at(&self, i: usize) -> Option<(&[u8], Value)> {
        let end = *self.ends.get(i)? as usize;
        let start = i.checked_sub(1).map_or(0, |p| self.ends[p] as usize);
        Some((&self.blob[start..end], self.values[i]))
    }

    /// Position of the first key that is not less than `key`.
    pub fn lower_bound(&self, key: &[u8]) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.at(mid).is_some_and(|(k, _)| k < key) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    pub fn get(&self, key: &[u8]) -> Option<Value> {
        self.at(self.lower_bound(key))
            .and_then(|(k, v)| (k == key).then_some(v))
    }

    pub fn iter(&self) -> EntriesIter<'_> {
        EntriesIter {
            entries: self,
            next: 0,
            start: 0,
        }
    }
}

pub struct EntriesIter<'a> {
    entries: &'a Entries,
    next: usize,
    start: usize,
}

impl<'a> Iterator for EntriesIter<'a> {
    type Item = (&'a [u8], Value);

    fn next(&mut self) -> Option<Self::Item> {
        let end = *self.entries.ends.get(self.next)? as usize;
        let item = (
            &self.entries.blob[self.start..end],
            self.entries.values[self.next],
        );
        self.next += 1;
        self.start = end;
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.entries.len() - self.next;
        (n, Some(n))
    }
}

impl ExactSizeIterator for EntriesIter<'_> {}

impl<'a> IntoIterator for &'a Entries {
    type Item = (&'a [u8], Value);
    type IntoIter = EntriesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
