// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Little-endian, length-prefixed encoding. A key press costs one small message each way.
use crate::types::*;

#[derive(Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}
impl Writer {
    pub fn clear(&mut self) {
        self.buf.clear();
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn bool(&mut self, v: bool) {
        self.buf.push(v as u8);
    }
    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn i32(&mut self, v: i32) {
        self.u32(v as u32);
    }
    pub fn str(&mut self, s: &[u16]) {
        self.u32(s.len() as u32);
        self.buf.reserve(s.len() * 2);
        for c in s {
            self.buf.extend_from_slice(&c.to_le_bytes());
        }
    }
    pub fn text(&mut self, t: &Text) {
        self.str(&t.str);
        self.u8(t.attributes.len().min(255) as u8);
        for a in t.attributes.iter().take(255) {
            self.i32(a.range.start);
            self.i32(a.range.end);
            self.i32(a.range.cursor);
            self.u8(a.ty as u8);
        }
    }
    pub fn texts(&mut self, v: &[Text]) {
        self.u32(v.len() as u32);
        for t in v {
            self.text(t);
        }
    }
}

/// Every accessor returns `None` past the end, so a truncated or hostile message
/// can never panic inside a host application.
pub struct Reader<'a> {
    buf: &'a [u8],
}
impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if n > self.buf.len() {
            return None;
        }
        let (a, b) = self.buf.split_at(n);
        self.buf = b;
        Some(a)
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    pub fn bool(&mut self) -> Option<bool> {
        self.u8().map(|b| b != 0)
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    pub fn str(&mut self) -> Option<WString> {
        let n = self.u32()? as usize;
        let b = self.take(n.checked_mul(2)?)?;
        Some(b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect())
    }
    pub fn text(&mut self) -> Option<Text> {
        let str = self.str()?;
        let n = self.u8()?;
        let mut attributes = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let range = TextRange { start: self.i32()?, end: self.i32()?, cursor: self.i32()? };
            let ty = if self.u8()? == 1 { TextAttributeType::Highlighted } else { TextAttributeType::None };
            attributes.push(TextAttribute { range, ty });
        }
        Some(Text { str, attributes })
    }
    pub fn texts(&mut self) -> Option<Vec<Text>> {
        let n = self.u32()? as usize;
        // each text takes at least 5 bytes: refuse absurd counts before allocating
        if n > self.buf.len() / 5 + 1 {
            return None;
        }
        (0..n).map(|_| self.text()).collect()
    }
}
