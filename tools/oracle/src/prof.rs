// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A sampling profiler for the thread that starts it: another thread stops it some thousand times
//! a second and notes where it is and who called. Addresses are written relative to one module;
//! llvm-symbolizer turns them into names.
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

type Handle = *mut c_void;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn GetCurrentThread() -> Handle;
    fn DuplicateHandle(p: Handle, h: Handle, q: Handle, out: *mut Handle, access: u32, inherit: i32, options: u32) -> i32;
    fn SuspendThread(h: Handle) -> u32;
    fn ResumeThread(h: Handle) -> u32;
    fn GetThreadContext(h: Handle, c: *mut Context) -> i32;
    fn GetModuleHandleW(name: *const u16) -> *mut u8;
    fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, table: *mut c_void) -> *mut c_void;
    fn RtlVirtualUnwind(kind: u32, base: u64, pc: u64, f: *mut c_void, c: *mut Context, data: *mut *mut c_void, frame: *mut u64, p: *mut c_void) -> *mut c_void;
}
#[repr(C, align(16))]
struct Context([u8; 1232]);
impl Context {
    fn at(&mut self, offset: usize) -> &mut u64 {
        unsafe { &mut *(self.0.as_mut_ptr().add(offset) as *mut u64) }
    }
}
const RSP: usize = 0x98;
const RIP: usize = 0xf8;

pub struct Sampler {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<HashMap<Vec<u32>, u32>>,
}
impl Sampler {
    /// `module`: file name of the DLL that is of interest.
    pub fn start(module: &str) -> Sampler {
        let wide: Vec<u16> = module.encode_utf16().chain([0]).collect();
        let base = unsafe { GetModuleHandleW(wide.as_ptr()) } as u64;
        assert!(base != 0, "{module} is not loaded");
        let size = unsafe {
            let pe = (base + 0x3c) as *const u32;
            *((base + *pe as u64 + 0x50) as *const u32) as u64
        };
        let mut h: Handle = std::ptr::null_mut();
        unsafe { DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(), &mut h, 0, 0, 2) };
        let (h, stop) = (h as usize, Arc::new(AtomicBool::new(false)));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut out: HashMap<Vec<u32>, u32> = HashMap::new();
            let h = h as Handle;
            let mut frames = [0u64; 48];
            while !flag.load(Relaxed) {
                let mut n = 0;
                unsafe {
                    SuspendThread(h);
                    let mut c = Context([0; 1232]);
                    *(c.0.as_mut_ptr().add(0x30) as *mut u32) = 0x10000b;
                    if GetThreadContext(h, &mut c) != 0 {
                        while n < frames.len() && *c.at(RIP) != 0 {
                            let pc = *c.at(RIP);
                            frames[n] = pc;
                            n += 1;
                            let mut image = 0;
                            let f = RtlLookupFunctionEntry(pc, &mut image, std::ptr::null_mut());
                            if f.is_null() {
                                let sp = *c.at(RSP);
                                *c.at(RIP) = *(sp as *const u64);
                                *c.at(RSP) = sp + 8;
                            } else {
                                let (mut data, mut frame) = (std::ptr::null_mut(), 0);
                                RtlVirtualUnwind(0, image, pc, f, &mut c, &mut data, &mut frame, std::ptr::null_mut());
                            }
                            if n > 3 && !(base..base + size).contains(&frames[n - 1]) {
                                break;
                            }
                        }
                    }
                    ResumeThread(h);
                }
                // 0 stands for everything outside of the module
                let key = frames[..n].iter().map(|&p| if (base..base + size).contains(&p) { (p - base) as u32 } else { 0 }).collect();
                *out.entry(key).or_insert(0) += 1;
                std::thread::sleep(std::time::Duration::from_micros(150));
            }
            out
        });
        Sampler { stop, thread }
    }
    pub fn finish(self, path: &str) {
        self.stop.store(true, Relaxed);
        let mut s = String::new();
        for (frames, n) in self.thread.join().unwrap() {
            s.push_str(&n.to_string());
            for f in frames {
                s.push_str(&format!(" {f:x}"));
            }
            s.push('\n');
        }
        std::fs::write(path, s).unwrap();
    }
}
