// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Status icons: the five built-in ones and whatever file the style names instead.
//!
//! The original loads its built-in icons from the resources of the running program, which is
//! the wrong place inside a host application, so there they never show. Here they are part of
//! the library.

use std::ffi::c_void;
use weasel_ipc::types::{IconType, Status, UIStyle};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, HBITMAP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, GetIconInfo, HICON, ICONINFO, IMAGE_ICON,
    LR_DEFAULTCOLOR, LR_LOADFROMFILE, LoadImageW,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusIcon {
    Chinese,
    Ascii,
    FullShape,
    HalfShape,
    /// Maintenance: the engine is being redeployed.
    Disabled,
}

impl StatusIcon {
    pub fn of(status: &Status) -> Self {
        if status.disabled {
            StatusIcon::Disabled
        } else if status.ascii_mode {
            StatusIcon::Ascii
        } else if status.ty == IconType::Schema {
            StatusIcon::Chinese
        } else if status.full_shape {
            StatusIcon::FullShape
        } else {
            StatusIcon::HalfShape
        }
    }

    /// File the style wants to see instead of the built-in icon; may be empty.
    pub fn custom_file(self, style: &UIStyle) -> &[u16] {
        match self {
            StatusIcon::Chinese => &style.current_zhung_icon,
            StatusIcon::Ascii => &style.current_ascii_icon,
            StatusIcon::FullShape => &style.current_full_icon,
            StatusIcon::HalfShape => &style.current_half_icon,
            StatusIcon::Disabled => &[],
        }
    }

    fn built_in(self) -> &'static [u8] {
        match self {
            StatusIcon::Chinese => include_bytes!("../res/zh.ico"),
            StatusIcon::Ascii => include_bytes!("../res/en.ico"),
            StatusIcon::FullShape => include_bytes!("../res/full.ico"),
            StatusIcon::HalfShape => include_bytes!("../res/half.ico"),
            StatusIcon::Disabled => include_bytes!("../res/reload.ico"),
        }
    }
}

/// Premultiplied BGRA, top row first.
pub struct Image {
    pub width: u32,
    pub pixels: Vec<u32>,
}

/// Loads an icon at `size` pixels: from the file if there is a usable one, else built in.
pub fn load(icon: StatusIcon, file: &[u16], size: i32) -> Option<Image> {
    let from_file = || {
        if file.is_empty() {
            return None;
        }
        let path: Vec<u16> = file.iter().copied().chain([0]).collect();
        let handle = unsafe {
            LoadImageW(None, PCWSTR(path.as_ptr()), IMAGE_ICON, size, size, LR_LOADFROMFILE)
        };
        to_image(HICON(handle.ok()?.0))
    };
    from_file().or_else(|| to_image(from_ico(icon.built_in(), size)?))
}

/// Picks the smallest picture that is large enough and lets Windows scale it down.
fn from_ico(ico: &[u8], size: i32) -> Option<HICON> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(ico.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?));
    let count = u16_at(4)? as usize;
    let entries = (0..count).filter_map(|i| {
        let at = 6 + i * 16;
        let edge = match *ico.get(at)? {
            0 => 256,
            w => i32::from(w),
        };
        Some((edge, u32_at(at + 8)? as usize, u32_at(at + 12)? as usize))
    });
    let (_, len, offset) = entries.min_by_key(|&(edge, ..)| {
        if edge >= size { edge } else { 10_000 - edge }
    })?;
    let bits = ico.get(offset..offset.checked_add(len)?)?;
    unsafe { CreateIconFromResourceEx(bits, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }.ok()
}

/// Takes the icon over and destroys it.
fn to_image(icon: HICON) -> Option<Image> {
    let mut info = ICONINFO::default();
    let image = unsafe { GetIconInfo(icon, &mut info) }.ok().and_then(|()| {
        let color = read_bits(info.hbmColor);
        let mask = read_bits(info.hbmMask);
        unsafe {
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
        }
        let mut image = color?;
        if image.pixels.iter().all(|p| p >> 24 == 0) {
            // An old icon without alpha: black parts of the mask are the opaque ones.
            let mask = mask?;
            for (p, m) in image.pixels.iter_mut().zip(&mask.pixels) {
                *p = if m & 0xff_ffff == 0 { *p | 0xff00_0000 } else { 0 };
            }
        } else {
            for p in &mut image.pixels {
                *p = premultiply(*p);
            }
        }
        Some(image)
    });
    unsafe {
        let _ = DestroyIcon(icon);
    }
    image
}

/// 0xAARRGGBB with straight alpha to the same with colours scaled by it.
fn premultiply(p: u32) -> u32 {
    let a = p >> 24;
    let ch = |shift: u32| ((p >> shift & 0xff) * a + 127) / 255;
    a << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

fn read_bits(bitmap: HBITMAP) -> Option<Image> {
    if bitmap.is_invalid() {
        return None;
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        // The first call fills in the dimensions. The colour table it may append for
        // monochrome masks needs more room than BITMAPINFO has, so ask for 32 bits only.
        #[repr(C)]
        struct Room {
            info: BITMAPINFO,
            colors: [u32; 256],
        }
        let mut room = Room { info, colors: [0; 256] };
        let mut image = None;
        if GetDIBits(dc, bitmap, 0, 0, None, &mut room.info, DIB_RGB_COLORS) != 0 {
            let (w, h) = (room.info.bmiHeader.biWidth, room.info.bmiHeader.biHeight.abs());
            if (1..=1024).contains(&w) && (1..=1024).contains(&h) {
                info.bmiHeader.biWidth = w;
                info.bmiHeader.biHeight = -h;
                info.bmiHeader.biPlanes = 1;
                info.bmiHeader.biBitCount = 32;
                info.bmiHeader.biCompression = BI_RGB.0;
                let mut pixels = vec![0u32; (w * h) as usize];
                let out: *mut c_void = pixels.as_mut_ptr().cast();
                if GetDIBits(dc, bitmap, 0, h as u32, Some(out), &mut info, DIB_RGB_COLORS) != 0 {
                    image = Some(Image { width: w as u32, pixels });
                }
            }
        }
        let _ = DeleteDC(dc);
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_icons_load_at_every_scale() {
        let _alone = crate::tests::alone();
        use StatusIcon::*;
        for icon in [Chinese, Ascii, FullShape, HalfShape, Disabled] {
            for size in [16, 32, 48, 64, 96] {
                let image = load(icon, &[], size).expect("icon");
                assert_eq!((image.width, image.pixels.len()), (size as u32, (size * size) as usize));
                assert!(image.pixels.iter().any(|p| p >> 24 == 255), "{icon:?} {size}");
                assert!(image.pixels.iter().all(|p| (p & 0xff) <= p >> 24));
            }
        }
        // A file that is not there falls back to the built-in icon.
        let missing: Vec<u16> = r"C:\no\such\file.ico".encode_utf16().collect();
        assert!(load(Chinese, &missing, 32).is_some());
    }
}
