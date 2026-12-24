// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Per-thread memo of recent short conversions. The same candidates come back on almost every
//! keystroke, and a phrase config needs several dictionary passes to find that nothing changes.
//! Per thread, so that sharing an `Opencc` never means sharing a lock; everything is stored
//! inline, so that a miss costs no allocation.

use std::cell::RefCell;

const SLOTS: usize = 2048;
/// Eight Han characters; longer text is rare and goes straight to the dictionaries.
const KEY: usize = 24;
const VALUE: usize = 48;
const NONE: u8 = u8::MAX;

#[derive(Clone, Copy)]
struct Slot {
    owner: u64,
    key: Key,
    key_len: u8,
    value_len: u8,
    value: [u8; VALUE],
}
/// The text, filled up with zeros.
type Key = [u64; KEY / 8];

// Owner 0 is never handed out, so an empty slot matches nothing.
const EMPTY: Slot = Slot { owner: 0, key: [0; KEY / 8], key_len: 0, value_len: 0, value: [0; VALUE] };

thread_local! {
    static CACHE: RefCell<Vec<Slot>> = const { RefCell::new(Vec::new()) };
}

/// Up to eight bytes as a number.
#[inline]
fn number(b: &[u8]) -> u64 {
    let n = b.len();
    if let Some(b) = b.first_chunk() {
        u64::from_le_bytes(*b)
    } else if let (Some(a), Some(z)) = (b.first_chunk(), b.last_chunk()) {
        // the two halves overlap, with the same bits in the same places
        u32::from_le_bytes(*a) as u64 | (u32::from_le_bytes(*z) as u64) << (8 * (n - 4))
    } else {
        b.iter().rev().fold(0, |k, &b| k << 8 | b as u64)
    }
}
#[inline]
fn load(text: &[u8]) -> Option<Key> {
    let part = |i: usize| number(text.get(i * 8..).unwrap_or(&[]));
    (text.len() <= KEY).then(|| [part(0), part(1), part(2)])
}
#[inline]
fn index(owner: u64, key: &Key) -> usize {
    let h = key.iter().fold(owner, |h, k| (h ^ k).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29));
    (h.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - SLOTS.trailing_zeros())) as usize
}
/// Hands the slot for a text to `then`, if it is in use.
#[inline]
fn find<R>(owner: u64, key: &Key, len: usize, then: impl FnOnce(&Slot) -> Option<R>) -> Option<R> {
    // `try_with`: a host may call in while the thread is being torn down.
    let hit = CACHE.try_with(|c| {
        let c = c.borrow();
        let slot = c.get(index(owner, key))?;
        if slot.owner == owner && slot.key == *key && usize::from(slot.key_len) == len { then(slot) } else { None }
    });
    hit.ok().flatten()
}
fn keep<T: Cached>(owner: u64, key: &Key, len: usize, value: &T) {
    let _ = CACHE.try_with(|c| {
        // it is in use if a conversion was asked for by somebody who gets the result of another one
        let Ok(mut c) = c.try_borrow_mut() else { return };
        if c.is_empty() {
            c.resize(SLOTS, EMPTY);
        }
        let slot = &mut c[index(owner, key)];
        // A result too long to keep leaves the slot unusable rather than half written.
        slot.owner = 0;
        if let Some(value_len) = value.encode(&mut slot.value) {
            *slot = Slot { owner, key: *key, key_len: len as u8, value_len, value: slot.value };
        }
    });
}
impl Slot {
    #[inline]
    fn value(&self) -> Option<&str> {
        // SAFETY: `keep` has put valid text there.
        (self.value_len != NONE).then(|| unsafe { std::str::from_utf8_unchecked(&self.value[..usize::from(self.value_len)]) })
    }
}

/// A result that can be kept as `None` or a short string.
pub trait Cached: Sized {
    fn decode(stored: Option<&str>) -> Self;
    /// Writes into `out` and returns the length, `NONE_LEN` for no result; `None` if too long.
    fn encode(&self, out: &mut [u8]) -> Option<u8>;
}

fn append(out: &mut [u8], at: usize, bytes: &[u8]) -> Option<usize> {
    let end = at + bytes.len();
    out.get_mut(at..end)?.copy_from_slice(bytes);
    Some(end)
}

impl Cached for Option<String> {
    fn decode(stored: Option<&str>) -> Self {
        stored.map(str::to_owned)
    }
    fn encode(&self, out: &mut [u8]) -> Option<u8> {
        match self {
            None => Some(NONE),
            Some(s) => append(out, 0, s.as_bytes()).map(|n| n as u8),
        }
    }
}

/// Word forms are kept joined with NUL.
impl Cached for Option<Vec<String>> {
    fn decode(stored: Option<&str>) -> Self {
        stored.map(|s| s.split('\0').map(str::to_owned).collect())
    }
    fn encode(&self, out: &mut [u8]) -> Option<u8> {
        let Some(words) = self else { return Some(NONE) };
        let mut n = 0;
        for (i, w) in words.iter().enumerate() {
            if w.contains('\0') {
                return None;
            }
            if i > 0 {
                n = append(out, n, b"\0")?;
            }
            n = append(out, n, w.as_bytes())?;
        }
        Some(n as u8)
    }
}

/// `owner` identifies the loaded config and the operation.
#[inline]
pub fn get<T: Cached>(owner: u64, text: &str, compute: impl FnOnce() -> T) -> T {
    let Some(key) = load(text.as_bytes()) else { return compute() };
    if let Some(v) = find(owner, &key, text.len(), |slot| Some(T::decode(slot.value()))) {
        return v;
    }
    let value = compute();
    keep(owner, &key, text.len(), &value);
    value
}
/// The same for conversions with several results, which `f` gets one by one.
#[inline]
pub fn each(owner: u64, text: &str, compute: impl FnOnce() -> Option<Vec<String>>, f: &mut dyn FnMut(&str)) -> bool {
    let key = load(text.as_bytes());
    if let Some(key) = &key {
        let known = find(owner, key, text.len(), |slot| {
            let Some(forms) = slot.value() else { return Some(false) };
            if forms.contains('\0') { forms.split('\0').for_each(&mut *f) } else { f(forms) }
            Some(true)
        });
        if let Some(any) = known {
            return any;
        }
    }
    let value = compute();
    if let Some(key) = &key {
        keep(owner, key, text.len(), &value);
    }
    value.is_some_and(|forms| {
        forms.iter().for_each(|w| f(w));
        true
    })
}
