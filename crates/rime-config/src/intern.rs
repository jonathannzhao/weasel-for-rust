// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Shares equal map keys while files are read: "accept", "send" and "when" appear hundreds of times in a schema.
//! Not worth it for values, which are mostly distinct.

use std::sync::Arc;

const SLOTS: usize = 256;

/// Remembers the last key that fell into each slot.
pub(crate) struct Interner(Vec<Option<Arc<str>>>);

impl Interner {
    pub fn new() -> Interner {
        Interner(vec![None; SLOTS])
    }

    pub fn key(&mut self, s: &str) -> Arc<str> {
        // Longer keys are unlikely to repeat.
        if s.len() > 32 {
            return s.into();
        }
        let hash = s.bytes().fold(s.len(), |h, c| (h ^ usize::from(c)).wrapping_mul(0x9E37_79B1));
        let slot = &mut self.0[(hash >> 7) % SLOTS];
        match slot {
            Some(key) if **key == *s => key.clone(),
            _ => slot.insert(s.into()).clone(),
        }
    }
}
