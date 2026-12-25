// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A picture in memory that Windows can show in a layered window.

use crate::geom::Size;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC,
    HGDIOBJ, BitBlt, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{Error, Result};

pub struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    /// What was selected into `dc` before; goes back in before the bitmap can be deleted.
    old: HGDIOBJ,
    bits: *mut u32,
    size: Size,
    /// Size of the picture drawn last. Everything beyond it is transparent.
    drawn: Size,
}

fn area(size: Size) -> i64 {
    i64::from(size.cx) * i64::from(size.cy)
}

impl Dib {
    fn new(size: Size) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                // Negative: the first row is the top one.
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let bitmap = match bitmap {
                Ok(b) if !bits.is_null() => b,
                failed => {
                    let _ = DeleteDC(dc);
                    return Err(failed.err().unwrap_or_else(Error::empty));
                }
            };
            let old = SelectObject(dc, bitmap.into());
            Ok(Dib { dc, bitmap, old, bits: bits.cast(), size, drawn: Size::default() })
        }
    }

    /// Makes sure that a window of this size fits. There is some room to spare, and memory is
    /// given back after a much larger window.
    pub fn reserve(slot: &mut Option<Dib>, size: Size) -> Result<&mut Dib> {
        let good = slot.as_ref().is_some_and(|d| {
            let have = area(d.size);
            d.size.cx >= size.cx
                && d.size.cy >= size.cy
                && (have <= 1 << 20 || have <= 8 * area(size))
        });
        if !good {
            *slot = None;
            if !size.is_sane() {
                return Err(Error::empty());
            }
            let roomy = |v: i32| v.max(1).saturating_add(v / 4 + 63) & !63;
            *slot = Some(Dib::new(Size { cx: roomy(size.cx), cy: roomy(size.cy) })?);
        }
        slot.as_mut().ok_or_else(Error::empty)
    }

    /// Pixels from one row to the next.
    pub fn stride(&self) -> usize {
        self.size.cx as usize
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the section has this many pixels and lives as long as `self`; nothing else
        // writes to it.
        unsafe { std::slice::from_raw_parts_mut(self.bits, area(self.size) as usize) }
    }

    /// Has to be told the size of every picture drawn, to remove what a larger one before it
    /// left beside it.
    pub fn drawn(&mut self, size: Size) {
        let before = std::mem::replace(&mut self.drawn, size);
        let stride = self.stride();
        let pixels = self.pixels();
        for y in 0..before.cy.max(0) {
            let from = if y < size.cy { size.cx } else { 0 };
            let row = y as usize * stride;
            if let Some(rest) = pixels.get_mut(row + from as usize..row + before.cx as usize) {
                rest.fill(0);
            }
        }
    }

    /// Copies the picture to a window that has none of its own.
    pub fn copy_to(&self, dc: HDC, size: (i32, i32)) {
        let _ = unsafe { BitBlt(dc, 0, 0, size.0, size.1, Some(self.dc), 0, 0, SRCCOPY) };
    }

    /// The same for a part of it: left, top, right, bottom.
    pub fn copy_part(&self, dc: HDC, p: [i32; 4]) {
        let _ = unsafe { BitBlt(dc, p[0], p[1], p[2] - p[0], p[3] - p[1], Some(self.dc), p[0], p[1], SRCCOPY) };
    }

    /// Gives the window its picture and size, and a new position if there is one.
    pub fn show(&self, hwnd: HWND, at: Option<POINT>, size: Size) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                at.as_ref().map(|p| p as *const POINT),
                Some(&SIZE { cx: size.cx, cy: size.cy }),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_shrinks_and_leaves_nothing_behind() {
        let _alone = crate::tests::alone();
        let mut slot = None;
        let dib = Dib::reserve(&mut slot, Size { cx: 100, cy: 50 }).expect("bitmap");
        let (stride, bits) = (dib.stride(), dib.bits);
        assert!(stride >= 100 && dib.pixels().iter().all(|&p| p == 0));
        for size in [Size { cx: 100, cy: 50 }, Size { cx: 30, cy: 20 }, Size { cx: 60, cy: 10 }] {
            for y in 0..size.cy as usize {
                dib.pixels()[y * stride..][..size.cx as usize].fill(7);
            }
            dib.drawn(size);
            let set = dib.pixels().iter().filter(|&&p| p != 0).count();
            assert_eq!(set as i64, area(size));
        }
        // A slightly larger window finds room, a huge one does not, and is not kept for ever.
        let same = Dib::reserve(&mut slot, Size { cx: 120, cy: 60 }).expect("bitmap").bits;
        assert_eq!(same, bits);
        let huge = Dib::reserve(&mut slot, Size { cx: 3000, cy: 2000 }).expect("bitmap");
        assert!(huge.size.cx >= 3000 && huge.size.cy >= 2000);
        let small = Dib::reserve(&mut slot, Size { cx: 100, cy: 50 }).expect("bitmap");
        assert!(area(small.size) < 1 << 20);
        for (cx, cy) in [(100_000, 20), (20, 100_000), (15_000, 15_000), (0, 0), (-5, 5)] {
            slot = None;
            assert!(Dib::reserve(&mut slot, Size { cx, cy }).is_err(), "{cx}x{cy}");
        }
    }
}
