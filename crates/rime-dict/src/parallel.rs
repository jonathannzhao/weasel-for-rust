// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Sorting and filling of large arrays by several threads.
use rayon::prelude::*;
use std::mem::MaybeUninit;
use std::ops::Range;

/// A sorted array in consecutive pieces that threads can work on side by side.
pub struct Sorted<T> {
    items: Vec<T>,
    lengths: Vec<usize>,
}
impl<T> Sorted<T> {
    /// None of them is empty.
    pub fn pieces(&self) -> Vec<&[T]> {
        let mut rest = &self.items[..];
        let next = |n: &usize| {
            let (piece, tail) = rest.split_at(*n);
            rest = tail;
            piece
        };
        self.lengths.iter().map(next).collect()
    }
    pub fn pieces_mut(&mut self) -> Vec<&mut [T]> {
        cut(&mut self.items, self.lengths.iter().copied())
    }
}

/// Sorts by `key` what lies in several lists, of which `lengths` are given. `class` is asked for every place (list,
/// position) first and says `None` to leave it out; then `item` makes what is to be sorted. Items with the same class
/// stay in one piece; the class may not decrease when the key grows.
pub fn sort_parts<T: Copy + Send + Sync, K: Ord>(
    lengths: impl IntoIterator<Item = usize>,
    class: impl Fn(usize, usize) -> Option<u64> + Sync,
    item: impl Fn(usize, usize) -> T + Sync,
    key: impl Fn(&T) -> K + Sync,
) -> Sorted<T> {
    // long lists are divided, so that every thread has work
    let ranges = |(list, len): (usize, usize)| (0..len).step_by(TASK).map(move |from| (list, from..len.min(from + TASK)));
    let tasks: Vec<(usize, Range<usize>)> = lengths.into_iter().enumerate().flat_map(ranges).collect();
    let total: usize = tasks.iter().map(|t| t.1.len()).sum();
    let pieces = (total / 2048).clamp(1, (rayon::current_num_threads() * 4).min(1000));
    // where to cut is decided by a sample
    let step = (total / (pieces * 24)).max(1);
    let mut sample: Vec<u64> = Vec::with_capacity(total / step + tasks.len());
    for (list, range) in &tasks {
        sample.extend(range.clone().step_by(step).filter_map(|i| class(*list, i)));
    }
    sample.sort_unstable();
    let mut cuts: Vec<u64> = (1..pieces).filter_map(|i| sample.get(i * sample.len() / pieces).copied()).collect();
    cuts.dedup();

    const LEFT_OUT: u16 = u16::MAX;
    let count = cuts.len() + 1;
    let dealt: Vec<(Vec<u16>, Vec<usize>)> = tasks
        .par_iter()
        .map(|(list, range)| {
            let mut lengths = vec![0; count];
            let piece_of = range.clone().map(|i| {
                let Some(class) = class(*list, i) else { return LEFT_OUT };
                let piece = cuts.partition_point(|c| *c <= class);
                lengths[piece] += 1;
                piece as u16
            });
            (piece_of.collect(), lengths)
        })
        .collect();
    let mut lengths: Vec<usize> = (0..count).map(|p| dealt.iter().map(|d| d.1[p]).sum()).collect();
    let total = lengths.iter().sum();
    let mut items: Vec<T> = Vec::with_capacity(total);
    {
        // each task has its own range in every piece
        let mut places: Vec<Vec<&mut [MaybeUninit<T>]>> = tasks.iter().map(|_| Vec::with_capacity(count)).collect();
        let ranges = (0..count).flat_map(|p| dealt.iter().map(move |d| d.1[p]));
        for (i, range) in cut(&mut items.spare_capacity_mut()[..total], ranges).into_iter().enumerate() {
            places[i % tasks.len()].push(range);
        }
        tasks.par_iter().zip(&dealt).zip(places).for_each(|(((list, range), (piece_of, _)), mut places)| {
            let mut next = vec![0usize; count];
            for (i, p) in range.clone().zip(piece_of).filter(|(_, p)| **p != LEFT_OUT) {
                let p = *p as usize;
                places[p][next[p]].write(item(*list, i));
                next[p] += 1;
            }
        });
    }
    // SAFETY: every range is as long as the number of items that have been written to it, and the ranges cover `total`
    // places.
    unsafe { items.set_len(total) };
    lengths.retain(|n| *n > 0);
    let mut sorted = Sorted { items, lengths };
    sorted.pieces_mut().into_par_iter().for_each(|piece| piece.sort_unstable_by_key(&key));
    sorted
}
const TASK: usize = 8192;

/// Cuts a slice into consecutive pieces of the given lengths, so that threads can fill them independently.
pub fn cut<T>(mut rest: &mut [T], lengths: impl IntoIterator<Item = usize>) -> Vec<&mut [T]> {
    lengths
        .into_iter()
        .map(|n| {
            let (piece, tail) = std::mem::take(&mut rest).split_at_mut(n);
            rest = tail;
            piece
        })
        .collect()
}

/// Where each of several consecutive ranges begins, and where the last one ends.
pub fn starts(lengths: impl IntoIterator<Item = usize>) -> (Vec<usize>, usize) {
    let mut end = 0;
    let mut at = Vec::new();
    for n in lengths {
        at.push(end);
        end += n;
    }
    (at, end)
}

/// Turns ranges that were cut depth by depth, and at each depth piece by piece, into those of every piece.
pub fn by_piece<T>(ranges: Vec<&mut [T]>, pieces: usize) -> Vec<Vec<&mut [T]>> {
    let mut out: Vec<Vec<&mut [T]>> = (0..pieces).map(|_| Vec::new()).collect();
    for (i, r) in ranges.into_iter().enumerate() {
        out[i % pieces].push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sorts_like_the_standard_library() {
        let mut seed = 1u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for (total, range) in [(0, 1), (100, 10), (30_000, 7), (100_000, 1 << 30)] {
            let parts: Vec<Vec<(u64, u64)>> = (0..7).map(|_| (0..total / 7).map(|_| (rnd(range), rnd(1000))).collect()).collect();
            let mut want = parts.concat();
            want.sort_unstable();
            let class = |list: usize, i: usize| Some(parts[list][i].0);
            let sorted = sort_parts(parts.iter().map(Vec::len), class, |list, i| parts[list][i], |a| *a);
            let pieces = sorted.pieces();
            assert!(pieces.windows(2).all(|w| w[0].last().map(|a| a.0) < w[1].first().map(|b| b.0)));
            assert_eq!(pieces.concat(), want);
            let some = |list: usize, i: usize| Some(parts[list][i].0).filter(|x| x % 3 == 0);
            let sorted = sort_parts(parts.iter().map(Vec::len), some, |list, i| parts[list][i], |a| *a);
            want.retain(|x| x.0 % 3 == 0);
            assert_eq!(sorted.pieces().concat(), want);
        }
    }
}
