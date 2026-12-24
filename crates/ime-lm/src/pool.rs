// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Worker threads that sleep between keys. While one is being answered they wait actively, because the steps of the
//! network are shorter than what it takes to wake a thread.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::thread::{JoinHandle, Thread};

/// A task for all threads: called with the numbers 0..n, each once.
type Task<'a> = &'a (dyn Fn(usize) + Sync);

struct Shared {
    /// Number of the task (32 bits), its size n (16 bits) and the next part to do (16 bits), in one word: whoever
    /// takes a part knows that it belongs to the present task, which cannot end before the part is done.
    ticket: AtomicU64,
    task: UnsafeCell<Option<Task<'static>>>,
    done: AtomicUsize,
    awake: AtomicBool,
    quit: AtomicBool,
}
// `task` is written only while no part is left to take.
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

impl Shared {
    /// Does parts of the present task until none is left.
    fn help(&self) {
        while part(self.ticket.load(Relaxed)).is_some() {
            if let Some(i) = part(self.ticket.fetch_add(1, AcqRel)) {
                // Valid until `done` says that this part, too, is finished.
                if let Some(task) = unsafe { *self.task.get() } {
                    task(i);
                }
                self.done.fetch_add(1, Release);
            }
        }
    }
}

fn part(ticket: u64) -> Option<usize> {
    let (next, count) = (ticket & 0xFFFF, ticket >> 16 & 0xFFFF);
    (next < count).then_some(next as usize)
}

pub(crate) struct Workers {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    handles: Vec<Thread>,
}

impl Workers {
    /// `threads` in all, with the one that calls. Fewer if the system refuses.
    pub fn new(threads: usize) -> Workers {
        let shared = Arc::new(Shared {
            ticket: AtomicU64::new(0),
            task: UnsafeCell::new(None),
            done: AtomicUsize::new(0),
            awake: AtomicBool::new(false),
            quit: AtomicBool::new(false),
        });
        let start = |i| {
            let shared = shared.clone();
            std::thread::Builder::new().name(format!("ime-lm {i}")).stack_size(256 << 10).spawn(move || work(&shared)).ok()
        };
        let threads: Vec<JoinHandle<()>> = (1..threads.min(16)).map_while(start).collect();
        let handles = threads.iter().map(|t| t.thread().clone()).collect();
        Workers { shared, threads, handles }
    }

    /// Threads that take part, with the one that calls.
    pub fn count(&self) -> usize {
        self.threads.len() + 1
    }

    /// Wakes the workers for the tasks to come, until the returned value is dropped.
    pub fn wake(&self) -> Awake<'_> {
        if !self.handles.is_empty() {
            self.shared.awake.store(true, Release);
            self.handles.iter().for_each(Thread::unpark);
        }
        Awake(self)
    }
}

/// While this exists the workers are awake.
pub(crate) struct Awake<'a>(&'a Workers);

impl Awake<'_> {
    pub fn count(&self) -> usize {
        self.0.count()
    }

    /// Calls `task` with 0..n, on all threads, and returns when all of it is done.
    pub fn run(&self, n: usize, task: impl Fn(usize) + Sync) {
        let shared = &self.0.shared;
        if self.0.threads.is_empty() || n <= 1 || n > 0x7FFF {
            return (0..n).for_each(task);
        }
        let task: Task = &task;
        // No part is left of the last task and all of them are done, so nobody reads `task` now. The parts of the new
        // one are done before this function returns, so nobody uses it after its end.
        unsafe { *shared.task.get() = Some(std::mem::transmute::<Task<'_>, Task<'static>>(task)) };
        shared.done.store(0, Relaxed);
        let number = (shared.ticket.load(Relaxed) >> 32).wrapping_add(1);
        shared.ticket.store(number << 32 | (n as u64) << 16, Release);
        shared.help();
        let mut wait = Wait::default();
        while shared.done.load(Acquire) < n {
            wait.once();
        }
    }
}

impl Drop for Awake<'_> {
    fn drop(&mut self) {
        self.0.shared.awake.store(false, Release);
    }
}

fn work(shared: &Shared) {
    let mut wait = Wait::default();
    let mut last = 0;
    while !shared.quit.load(Acquire) {
        if shared.awake.load(Acquire) {
            shared.help();
            let ticket = shared.ticket.load(Relaxed);
            if ticket != last {
                (last, wait) = (ticket, Wait::default());
            }
            wait.once();
        } else {
            std::thread::park();
            wait = Wait::default();
        }
    }
}

/// Waits actively for the few microseconds that a step takes. If it takes longer, the thread that one waits for has
/// probably lost its processor to another program, perhaps to this very thread: then it gets the turn.
#[derive(Default)]
struct Wait(u32);

impl Wait {
    fn once(&mut self) {
        if self.0 < 500 {
            self.0 += 1;
            std::hint::spin_loop();
        } else {
            std::thread::yield_now();
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.shared.quit.store(true, Release);
        self.handles.iter().for_each(Thread::unpark);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// A slice of which several threads write different parts.
pub(crate) struct Split<T> {
    ptr: *mut T,
    len: usize,
}
unsafe impl<T: Send> Sync for Split<T> {}
unsafe impl<T: Send> Send for Split<T> {}

impl<T> Split<T> {
    pub fn new(slice: &mut [T]) -> Split<T> {
        Split { ptr: slice.as_mut_ptr(), len: slice.len() }
    }

    /// Row `r` of rows with `width` elements.
    ///
    /// # Safety
    /// The slice must still be borrowed, and no other thread may use the same row at the same time.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn row(&self, r: usize, width: usize) -> &mut [T] {
        assert!((r + 1) * width <= self.len);
        unsafe { std::slice::from_raw_parts_mut(self.ptr.add(r * width), width) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_is_done_once() {
        for threads in [1, 2, 4] {
            let workers = Workers::new(threads);
            for round in 0..200 {
                let awake = workers.wake();
                for n in [0, 1, 2, 7, 64, 300] {
                    let counts: Vec<AtomicUsize> = (0..n).map(|_| AtomicUsize::new(0)).collect();
                    awake.run(n, |i| {
                        counts[i].fetch_add(round + 1, Relaxed);
                    });
                    assert!(counts.iter().all(|c| c.load(Relaxed) == round + 1));
                }
            }
        }
    }
}
