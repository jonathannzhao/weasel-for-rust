// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A global allocator for programs whose work consists of many small, short-lived allocations on
//! one thread, like an input engine. The system heap of Windows takes some 40 ns for a pair of
//! calls, which was half of the time spent on a key; this one takes about 2.
//!
//! Blocks of up to 1 KiB are rounded up to a multiple of 16 bytes. Each thread has a list of
//! free blocks for every size and hands them out again last in, first out. A block that another
//! thread releases simply joins the lists of that thread. Lists that get long give a part to a
//! common store, so that memory does not pile up in one thread while another keeps asking for
//! it. Small blocks never go back to the system; everything else is left to it.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::Mutex;

const GRAIN: usize = 16;
const LARGEST: usize = 1024;
const CLASSES: usize = LARGEST / GRAIN;
const CHUNK: usize = 1 << 16;
/// A thread keeps at most twice as many free blocks of a size.
const BATCH: u32 = 128;

struct Free {
    next: *mut Free,
}
#[derive(Clone, Copy)]
struct List {
    head: *mut Free,
    len: u32,
}
struct Heap {
    lists: [List; CLASSES],
    /// Memory that was never handed out.
    at: *mut u8,
    end: *mut u8,
}
thread_local! {
    // no destructor, so it can be used until the thread is gone
    static HEAP: UnsafeCell<Heap> = const {
        UnsafeCell::new(Heap { lists: [List { head: null_mut(), len: 0 }; CLASSES], at: null_mut(), end: null_mut() })
    };
}
/// Lists of `BATCH` blocks each.
struct Store([Vec<*mut Free>; CLASSES]);
// SAFETY: free blocks belong to nobody.
unsafe impl Send for Store {}
static STORE: Mutex<Store> = Mutex::new(Store([const { Vec::new() }; CLASSES]));

pub struct FastAlloc;

#[inline]
fn class(l: &Layout) -> Option<usize> {
    // a size of 0 does not occur
    (l.size() <= LARGEST && l.align() <= GRAIN).then(|| (l.size().max(1) - 1) / GRAIN)
}

// SAFETY: a block is on at most one list at a time, lists are used by their own thread or under
// the lock, and the class of a block depends only on its layout, which is the same when it is
// released.
unsafe impl GlobalAlloc for FastAlloc {
    #[inline]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let Some(c) = class(&l) else { return unsafe { System.alloc(l) } };
        HEAP.with(|h| unsafe {
            let h = &mut *h.get();
            let list = &mut h.lists[c];
            if !list.head.is_null() {
                let b = list.head;
                list.head = (*b).next;
                list.len -= 1;
                return b as *mut u8;
            }
            h.refill(c)
        })
    }
    #[inline]
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let Some(c) = class(&l) else { return unsafe { System.dealloc(p, l) } };
        HEAP.with(|h| unsafe {
            let list = &mut (*h.get()).lists[c];
            let b = p as *mut Free;
            (*b).next = list.head;
            list.head = b;
            list.len += 1;
            if list.len >= 2 * BATCH {
                list.give(c);
            }
        })
    }
    #[inline]
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees that `size` is valid for the alignment.
        let new = unsafe { Layout::from_size_align_unchecked(size, l.align()) };
        match (class(&l), class(&new)) {
            (None, None) => unsafe { System.realloc(p, l, size) },
            (Some(a), Some(b)) if a == b => p,
            _ => unsafe {
                let q = self.alloc(new);
                if !q.is_null() {
                    std::ptr::copy_nonoverlapping(p, q, l.size().min(size));
                    self.dealloc(p, l);
                }
                q
            },
        }
    }
}

impl Heap {
    #[cold]
    unsafe fn refill(&mut self, c: usize) -> *mut u8 {
        let size = (c + 1) * GRAIN;
        if (self.end as usize) - (self.at as usize) < size {
            // Vec::push below may allocate: only under `give`, never here
            if let Ok(mut s) = STORE.try_lock()
                && let Some(b) = s.0[c].pop()
            {
                // SAFETY: a list of BATCH blocks that nobody else knows
                unsafe {
                    self.lists[c] = List { head: (*b).next, len: BATCH - 1 };
                }
                return b as *mut u8;
            }
            // SAFETY: plain memory
            let p = unsafe { System.alloc(Layout::from_size_align_unchecked(CHUNK, GRAIN)) };
            if p.is_null() {
                return p;
            }
            // what is left of the old chunk is less than one block of this size; it is given up
            self.at = p;
            self.end = unsafe { p.add(CHUNK) };
        }
        let p = self.at;
        self.at = unsafe { p.add(size) };
        p
    }
}
impl List {
    /// Moves half of the blocks to the store.
    #[cold]
    unsafe fn give(&mut self, c: usize) {
        // The store itself has to grow now and then, which comes back here for other classes at
        // most; if the lock is taken, it can wait.
        let Ok(mut s) = STORE.try_lock() else { return };
        let v = &mut s.0[c];
        if v.len() == v.capacity() {
            // SAFETY: memory from the system, so that this never calls itself
            let (n, more) = (v.len(), (v.capacity() * 2).max(256));
            let layout = |n: usize| Layout::array::<*mut Free>(n).expect("not that many");
            unsafe {
                // larger than LARGEST, so it is released by the system as well
                let p = System.alloc(layout(more)) as *mut *mut Free;
                if p.is_null() {
                    return;
                }
                std::ptr::copy_nonoverlapping(v.as_ptr(), p, n);
                drop(std::mem::replace(v, Vec::from_raw_parts(p, n, more)));
            }
        }
        let first = self.head;
        let mut last = first;
        // SAFETY: the list has at least 2 * BATCH blocks
        unsafe {
            for _ in 1..BATCH {
                last = (*last).next;
            }
            self.head = (*last).next;
            (*last).next = null_mut();
        }
        self.len -= BATCH;
        v.push(first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[global_allocator]
    static A: FastAlloc = FastAlloc;

    /// Threads allocate, check and release blocks, many of which another thread allocated.
    #[test]
    fn blocks_do_not_overlap() {
        type Block = (Vec<u8>, u8);
        let (send, receive) = std::sync::mpsc::channel::<Vec<Block>>();
        let receive = std::sync::Arc::new(Mutex::new(receive));
        let threads: Vec<_> = (0..8u64)
            .map(|t| {
                let (send, receive) = (send.clone(), receive.clone());
                std::thread::spawn(move || {
                    let mut seed = t + 1;
                    let mut rnd = |n: usize| {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        (seed >> 33) as usize % n
                    };
                    let mut mine: Vec<Block> = Vec::new();
                    for round in 0..200_000usize {
                        if rnd(3) > 0 || mine.is_empty() {
                            let most = if rnd(20) == 0 { 5000 } else { 300 };
                            let (n, b) = (rnd(most), rnd(256) as u8);
                            mine.push((vec![b; n], b));
                        } else {
                            let i = rnd(mine.len());
                            let (mut v, b) = mine.swap_remove(i);
                            assert!(v.iter().all(|x| *x == b));
                            v.resize(rnd(1500), b);
                            assert!(v.iter().all(|x| *x == b));
                        }
                        if round % 5000 == 0 {
                            let _ = send.send(std::mem::take(&mut mine));
                            if let Ok(b) = receive.lock().unwrap().try_recv() {
                                mine = b;
                            }
                        }
                    }
                    mine.iter().for_each(|(v, b)| assert!(v.iter().all(|x| x == b)));
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
    }
    #[test]
    fn alignment_and_growth() {
        for size in 1..3000usize {
            for align in [1, 2, 4, 8, 16, 32, 64] {
                let l = Layout::from_size_align(size, align).unwrap();
                unsafe {
                    let a = FastAlloc;
                    let p = a.alloc(l);
                    assert_eq!(p as usize % align, 0);
                    p.write_bytes(7, size);
                    let q = a.realloc(p, l, size * 2);
                    assert!((0..size).all(|i| *q.add(i) == 7) && (q as usize).is_multiple_of(align));
                    a.dealloc(q, Layout::from_size_align(size * 2, align).unwrap());
                }
            }
        }
    }
}
