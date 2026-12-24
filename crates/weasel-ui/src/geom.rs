// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Integer rectangles with the exact semantics of the `CRect` helpers used by the original.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub cx: i32,
    pub cy: i32,
}

impl Size {
    /// Is there a picture of this size? A slip in the configuration can ask for gigabytes, and
    /// running out of memory would take the host program down. The edges are those of the
    /// largest Direct3D texture, which is where the original gives up.
    pub const fn is_sane(&self) -> bool {
        let (w, h) = (self.cx as i64, self.cy as i64);
        0 < w && w <= 1 << 14 && 0 < h && h <= 1 << 14 && w * h <= 1 << 26
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Rect { left, top, right, bottom }
    }
    /// A rectangle given by its corner and a size.
    pub const fn at(left: i32, top: i32, size: Size) -> Self {
        Rect::new(left, top, left + size.cx, top + size.cy)
    }
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
    /// All four coordinates are zero (`CRect::IsRectNull`), which is how "not laid out" is
    /// recorded; an empty rectangle elsewhere is not null.
    pub const fn is_null(&self) -> bool {
        self.left == 0 && self.top == 0 && self.right == 0 && self.bottom == 0
    }
    pub const fn offset(&mut self, dx: i32, dy: i32) {
        self.left += dx;
        self.right += dx;
        self.top += dy;
        self.bottom += dy;
    }
    #[must_use]
    pub const fn moved(mut self, dx: i32, dy: i32) -> Self {
        self.offset(dx, dy);
        self
    }
    /// Grows by `dx`, `dy` on every side; negative values shrink.
    #[must_use]
    pub const fn inflated(self, dx: i32, dy: i32) -> Self {
        Rect::new(self.left - dx, self.top - dy, self.right + dx, self.bottom + dy)
    }
    /// `PtInRect`: right and bottom edges are outside.
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}
