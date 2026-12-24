// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Raw snappy decompression (the block format LevelDB uses).

use crate::leveldb::varint;

/// Replaces `out` with the decompressed bytes; `None` if `src` is malformed.
pub(crate) fn decompress(mut src: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let len = usize::try_from(varint(&mut src)?).ok()?;
    // no element expands more than 64 bytes from 3, so reject absurd headers
    // before allocating for them
    if len > src.len().saturating_mul(32).saturating_add(64) {
        return None;
    }
    out.clear();
    out.reserve(len);
    while let Some((&tag, rest)) = src.split_first() {
        src = rest;
        let upper = usize::from(tag >> 2);
        if tag & 3 == 0 {
            let mut n = upper + 1;
            if upper >= 60 {
                let (bytes, rest) = src.split_at_checked(upper - 59)?;
                n = bytes
                    .iter()
                    .rev()
                    .fold(0usize, |a, &b| a << 8 | usize::from(b))
                    + 1;
                src = rest;
            }
            let (lit, rest) = src.split_at_checked(n)?;
            if out.len() + n > len {
                return None;
            }
            out.extend_from_slice(lit);
            src = rest;
            continue;
        }
        let (extra, rest) = src.split_at_checked([0, 1, 2, 4][usize::from(tag & 3)])?;
        src = rest;
        let tail = extra
            .iter()
            .rev()
            .fold(0usize, |a, &b| a << 8 | usize::from(b));
        let (mut n, offset) = if tag & 3 == 1 {
            ((upper & 7) + 4, (usize::from(tag >> 5) << 8) | tail)
        } else {
            (upper + 1, tail)
        };
        if offset == 0 || offset > out.len() || out.len() + n > len {
            return None;
        }
        let start = out.len() - offset;
        // an overlapping copy repeats the last `offset` bytes
        while n > 0 {
            let chunk = n.min(out.len() - start);
            out.extend_from_within(start..start + chunk);
            n -= chunk;
        }
    }
    (out.len() == len).then_some(())
}
