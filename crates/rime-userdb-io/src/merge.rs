// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The two merge rules of `user_db.cc`, and the sorted-run merge the readers
//! share.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::collections::binary_heap::PeekMut;

use rayon::prelude::*;

use crate::{Entries, Error, Value};

/// `UserDbMerger::Put`: merging a snapshot from another device (sync/restore).
///
/// `our_tick` is our `/tick` (1 if absent), `their_tick` the snapshot's `/tick`
/// (0 if absent). After merging at least one record, librime sets `/tick` to
/// `max(our_tick, their_tick)` and `/user_id` to the local one; keep
/// `our_tick` unchanged until then. The result is rounded as storing it would.
pub fn merge_value(ours: Option<Value>, theirs: Value, our_tick: u64, their_tick: u64) -> Value {
    let decay = |v: &mut Value, now: u64| {
        if v.tick < now {
            v.dee *= ((v.tick as f64 - now as f64) / 200.0).exp();
        }
    };
    let mut v = theirs;
    decay(&mut v, their_tick);
    let mut o = ours.unwrap_or_default();
    decay(&mut o, our_tick);
    if o.commits.unsigned_abs() < v.commits.unsigned_abs() {
        o.commits = v.commits;
    }
    if o.dee < v.dee {
        o.dee = v.dee;
    }
    o.tick = our_tick.max(their_tick);
    o.as_stored()
}

/// `UserDbImporter::Put`: importing a table. Ticks play no part; a negative
/// commit count in `theirs` marks the entry deleted.
pub fn import_value(ours: Option<Value>, theirs: Value) -> Value {
    let mut o = ours.unwrap_or_default();
    if theirs.commits > 0 {
        o.commits = o.commits.max(theirs.commits);
        if o.dee < theirs.dee {
            o.dee = theirs.dee;
        }
    } else if theirs.commits < 0 {
        o.commits = theirs
            .commits
            .min(o.commits.saturating_abs().saturating_neg());
    }
    o.as_stored()
}

#[derive(Clone, Copy)]
pub(crate) struct Item {
    off: u32,
    len: u32,
    /// Higher wins among equal keys. The low byte 0 marks a deletion.
    tag: u64,
    value: Value,
}

/// Records of one file (or file chunk).
#[derive(Default)]
pub(crate) struct Run {
    blob: Vec<u8>,
    items: Vec<Item>,
}

impl Run {
    pub(crate) fn with_capacity(bytes: usize, items: usize) -> Run {
        Run {
            blob: Vec::with_capacity(bytes),
            items: Vec::with_capacity(items),
        }
    }

    /// Appends a record whose key is the concatenation of `parts`.
    pub(crate) fn push(&mut self, parts: &[&[u8]], tag: u64, value: Value) -> Result<(), Error> {
        let off = self.blob.len();
        for p in parts {
            self.blob.extend_from_slice(p);
        }
        if self.blob.len() > u32::MAX as usize {
            return Err(Error::Corrupt("more than 4 GiB of keys"));
        }
        let len = (self.blob.len() - off) as u32;
        self.items.push(Item {
            off: off as u32,
            len,
            tag,
            value,
        });
        Ok(())
    }

    fn key(&self, it: &Item) -> &[u8] {
        &self.blob[it.off as usize..][..it.len as usize]
    }

    fn order(&self, a: &Item, b: &Item) -> Ordering {
        self.key(a).cmp(self.key(b)).then(b.tag.cmp(&a.tag))
    }

    /// Tables and snapshots are already in order; logs and hand-edited text
    /// are not.
    pub(crate) fn ensure_sorted(&mut self) {
        if !self
            .items
            .is_sorted_by(|a, b| self.order(a, b) != Ordering::Greater)
        {
            let mut items = std::mem::take(&mut self.items);
            items.sort_unstable_by(|a, b| self.order(a, b));
            self.items = items;
        }
    }
}

struct Head<'a> {
    key: &'a [u8],
    tag: u64,
    run: usize,
    pos: usize,
}

impl Ord for Head<'_> {
    // reversed: BinaryHeap is a max-heap and we want the smallest key first
    fn cmp(&self, other: &Self) -> Ordering {
        other.key.cmp(self.key).then(self.tag.cmp(&other.tag))
    }
}
impl PartialOrd for Head<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Head<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Head<'_> {}

fn merge_range(runs: &[Run], ranges: &[(usize, usize)]) -> Entries {
    let head = |run: usize, pos: usize| {
        let it = &runs[run].items[pos];
        Head {
            key: runs[run].key(it),
            tag: it.tag,
            run,
            pos,
        }
    };
    let total: usize = ranges.iter().map(|r| r.1 - r.0).sum();
    let mut out = Entries {
        blob: Vec::with_capacity(total * 24),
        ends: Vec::with_capacity(total),
        values: Vec::with_capacity(total),
    };
    let mut heap: BinaryHeap<Head> = ranges
        .iter()
        .enumerate()
        .filter(|(_, r)| r.0 < r.1)
        .map(|(run, r)| head(run, r.0))
        .collect();
    let mut last: Option<&[u8]> = None;
    while let Some(mut top) = heap.peek_mut() {
        let (run, pos, key) = (top.run, top.pos, top.key);
        if last != Some(key) {
            last = Some(key);
            let it = &runs[run].items[pos];
            if it.tag & 0xff != 0 {
                out.blob.extend_from_slice(key);
                // bounded by the callers, which cap the total key bytes
                out.ends.push(out.blob.len() as u32);
                out.values.push(it.value);
            }
        }
        if pos + 1 < ranges[run].1 {
            *top = head(run, pos + 1);
        } else {
            PeekMut::pop(top);
        }
    }
    out
}

/// Merges sorted runs: the newest record of each key survives unless it is a
/// deletion. The key space is cut into ranges that are merged in parallel.
pub(crate) fn merge_runs(runs: Vec<Run>) -> Result<Entries, Error> {
    let bytes: usize = runs.iter().map(|r| r.blob.len()).sum();
    if bytes > u32::MAX as usize {
        return Err(Error::Corrupt("more than 4 GiB of keys"));
    }
    let total: usize = runs.iter().map(|r| r.items.len()).sum();
    let parts = (total / 4096).clamp(1, rayon::current_num_threads() * 4);
    let step = (total / (parts * 16)).max(1);
    let mut samples: Vec<&[u8]> = runs
        .iter()
        .flat_map(|r| r.items.iter().step_by(step).map(|it| r.key(it)))
        .collect();
    samples.par_sort_unstable();
    let splits: Vec<&[u8]> = (1..parts)
        .filter_map(|i| samples.get(i * samples.len() / parts).copied())
        .collect();
    let cuts = |split: Option<&&[u8]>, at_end: bool| -> Vec<usize> {
        runs.iter()
            .map(|r| match split {
                Some(s) => r.items.partition_point(|it| r.key(it) < *s),
                None if at_end => r.items.len(),
                None => 0,
            })
            .collect()
    };
    let pieces: Vec<Entries> = (0..=splits.len())
        .into_par_iter()
        .map(|i| {
            let lo = cuts(i.checked_sub(1).and_then(|p| splits.get(p)), false);
            let hi = cuts(splits.get(i), true);
            let ranges: Vec<_> = lo.into_iter().zip(hi).collect();
            merge_range(&runs, &ranges)
        })
        .collect();
    let mut out = Entries {
        blob: Vec::with_capacity(pieces.iter().map(|p| p.blob.len()).sum()),
        ends: Vec::with_capacity(pieces.iter().map(|p| p.len()).sum()),
        values: Vec::with_capacity(pieces.iter().map(|p| p.len()).sum()),
    };
    for p in &pieces {
        let base = out.blob.len() as u32;
        out.blob.extend_from_slice(&p.blob);
        out.ends.extend(p.ends.iter().map(|e| base + e));
        out.values.extend_from_slice(&p.values);
    }
    Ok(out)
}
