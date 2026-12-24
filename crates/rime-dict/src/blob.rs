// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Container of the compiled files: a header, a directory of sections, plain little-endian
//! arrays. Files are memory-mapped and used in place.
use memmap2::Mmap;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Plain data that may live in a file. Safety: any bit pattern is valid, no padding.
pub unsafe trait Pod: Copy + 'static {}
unsafe impl Pod for u8 {}
unsafe impl Pod for u16 {}
unsafe impl Pod for u32 {}
unsafe impl Pod for i32 {}
unsafe impl Pod for u64 {}
unsafe impl Pod for f32 {}
unsafe impl Pod for f64 {}
unsafe impl Pod for [u64; 4] {}

const HEADER: usize = 64;
const MAX_SECTIONS: usize = 24;
const DATA_START: usize = HEADER + MAX_SECTIONS * 16;

pub struct BlobWriter {
    buf: Vec<u8>,
    count: usize,
}
impl BlobWriter {
    pub fn new(magic: &[u8; 8], tags: [u64; 4], capacity: usize) -> Self {
        let mut buf = Vec::with_capacity(capacity + DATA_START);
        buf.extend_from_slice(magic);
        for t in tags {
            buf.extend_from_slice(&t.to_le_bytes());
        }
        buf.resize(DATA_START, 0);
        BlobWriter { buf, count: 0 }
    }
    /// Sections are numbered in the order they are added.
    pub fn add<T: Pod>(&mut self, data: &[T]) -> &mut Self {
        assert!(self.count < MAX_SECTIONS);
        self.buf.resize(self.buf.len().next_multiple_of(64), 0);
        let (off, len) = (self.buf.len() as u64, std::mem::size_of_val(data) as u64);
        let at = HEADER + self.count * 16;
        self.buf[at..at + 8].copy_from_slice(&off.to_le_bytes());
        self.buf[at + 8..at + 16].copy_from_slice(&len.to_le_bytes());
        // SAFETY: Pod types have no padding, so their bytes are all initialized.
        self.buf.extend_from_slice(unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), len as usize) });
        self.count += 1;
        self
    }
    pub fn finish(mut self) -> Vec<u8> {
        let (total, n) = (self.buf.len() as u64, self.count as u64);
        self.buf[40..48].copy_from_slice(&total.to_le_bytes());
        self.buf[48..56].copy_from_slice(&n.to_le_bytes());
        self.buf
    }
}

/// Contents of a file whose sections have been laid out first and are filled in place, by several threads if need
/// be. Everything is zero in the beginning.
pub struct BlobBuf {
    words: Vec<u64>,
    len: usize,
    sections: Vec<usize>,
}
impl BlobBuf {
    /// `sections` are the sizes in bytes.
    pub fn new(magic: &[u8; 8], tags: [u64; 4], sections: &[usize]) -> BlobBuf {
        assert!(sections.len() <= MAX_SECTIONS);
        let mut header: Vec<u8> = Vec::with_capacity(DATA_START);
        header.extend_from_slice(magic);
        for t in tags {
            header.extend_from_slice(&t.to_le_bytes());
        }
        header.resize(DATA_START, 0);
        let mut at = DATA_START;
        for (i, &len) in sections.iter().enumerate() {
            at = at.next_multiple_of(64);
            let entry = HEADER + i * 16;
            header[entry..entry + 8].copy_from_slice(&(at as u64).to_le_bytes());
            header[entry + 8..entry + 16].copy_from_slice(&(len as u64).to_le_bytes());
            at += len;
        }
        header[40..48].copy_from_slice(&(at as u64).to_le_bytes());
        header[48..56].copy_from_slice(&(sections.len() as u64).to_le_bytes());
        let mut buf = BlobBuf { words: vec![0; at.div_ceil(8)], len: at, sections: sections.to_vec() };
        for (w, b) in buf.words.iter_mut().zip(header.as_chunks::<8>().0) {
            *w = u64::from_ne_bytes(*b);
        }
        buf
    }
    /// All sections at once, to be typed with [`cast_mut`].
    pub fn sections(&mut self) -> Vec<&mut [u8]> {
        // SAFETY: the words are initialized and hold at least `len` bytes.
        let bytes = unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast::<u8>(), self.len) };
        let mut rest = &mut bytes[DATA_START..];
        let mut at = DATA_START;
        self.sections
            .iter()
            .map(|&len| {
                let start = at.next_multiple_of(64);
                let (_, tail) = std::mem::take(&mut rest).split_at_mut(start - at);
                let (section, tail) = tail.split_at_mut(len);
                (rest, at) = (tail, start + len);
                section
            })
            .collect()
    }
}
impl std::ops::Deref for BlobBuf {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: as above.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), self.len) }
    }
}
/// A section as an array of numbers.
pub fn cast_mut<T: Pod>(bytes: &mut [u8]) -> &mut [T] {
    let size = std::mem::size_of::<T>();
    assert!(bytes.len().is_multiple_of(size) && bytes.as_ptr().align_offset(std::mem::align_of::<T>()) == 0);
    // SAFETY: size and alignment have been checked, and any bit pattern is a valid T.
    unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<T>(), bytes.len() / size) }
}

enum Bytes {
    Map(Mmap),
    Heap(Vec<u64>, usize),
}
#[derive(Clone)]
pub struct Blob(Arc<Bytes>);
impl Blob {
    pub fn open(path: &Path, magic: &[u8; 8]) -> Option<Blob> {
        let f = std::fs::File::open(path).ok()?;
        // SAFETY: the file is only ever replaced by renaming, never written in place.
        let m = unsafe { Mmap::map(&f).ok()? };
        Self::check(Blob(Arc::new(Bytes::Map(m))), magic)
    }
    pub fn from_bytes(b: &[u8], magic: &[u8; 8]) -> Option<Blob> {
        let mut v = vec![0u64; b.len().div_ceil(8)];
        // SAFETY: the destination has at least b.len() bytes.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), v.as_mut_ptr().cast::<u8>(), b.len()) };
        Self::check(Blob(Arc::new(Bytes::Heap(v, b.len()))), magic)
    }
    fn check(self, magic: &[u8; 8]) -> Option<Blob> {
        let b = self.bytes();
        let ok = b.len() >= DATA_START && &b[..8] == magic && self.u64_at(40) == b.len() as u64;
        ok.then_some(self)
    }
    pub fn bytes(&self) -> &[u8] {
        match &*self.0 {
            Bytes::Map(m) => m,
            // SAFETY: the vector holds at least `n` initialized bytes.
            Bytes::Heap(v, n) => unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), *n) },
        }
    }
    fn u64_at(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.bytes()[at..at + 8].try_into().unwrap())
    }
    pub fn tag(&self, i: usize) -> u64 {
        self.u64_at(8 + i * 8)
    }
    /// Bounds and alignment are checked here once; later accesses are ordinary slices.
    pub fn section<T: Pod>(&self, i: usize) -> Option<Slice<T>> {
        if i as u64 >= self.u64_at(48) || i >= MAX_SECTIONS {
            return None;
        }
        let b = self.bytes();
        let (off, len) = (self.u64_at(HEADER + i * 16) as usize, self.u64_at(HEADER + i * 16 + 8) as usize);
        let s = b.get(off..off.checked_add(len)?)?;
        let size = std::mem::size_of::<T>();
        if len % size != 0 || s.as_ptr().align_offset(std::mem::align_of::<T>()) != 0 {
            return None;
        }
        Some(Slice { ptr: s.as_ptr().cast(), len: len / size, _own: self.clone(), _t: PhantomData })
    }
}

/// A typed array inside a [`Blob`], keeping the blob alive.
#[derive(Clone)]
pub struct Slice<T: Pod> {
    ptr: *const T,
    len: usize,
    _own: Blob,
    _t: PhantomData<T>,
}
// SAFETY: immutable plain data.
unsafe impl<T: Pod> Send for Slice<T> {}
unsafe impl<T: Pod> Sync for Slice<T> {}
impl<T: Pod> std::ops::Deref for Slice<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        // SAFETY: checked by Blob::section.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// Puts new contents in place at once. A file that is still mapped cannot be overwritten or
/// deleted on Windows, but it can be renamed; leftovers are removed by [`clean_stale`].
pub fn replace_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let side = |tag: &str| -> PathBuf {
        let mut n = path.as_os_str().to_owned();
        n.push(format!(".{tag}{}", std::process::id()));
        PathBuf::from(n)
    };
    let tmp = side("new");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(contents)?;
    drop(f);
    if std::fs::rename(&tmp, path).is_ok() {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let old = side(&format!("old{stamp}-"));
    std::fs::rename(path, &old)?;
    let r = std::fs::rename(&tmp, path);
    if r.is_err() {
        let _ = std::fs::rename(&old, path);
        let _ = std::fs::remove_file(&tmp);
    } else {
        let _ = std::fs::remove_file(&old);
    }
    r
}

/// Removes files that [`replace_file`] had to leave behind.
pub fn clean_stale(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.contains(".bin.old") || name.contains(".bin.new") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
