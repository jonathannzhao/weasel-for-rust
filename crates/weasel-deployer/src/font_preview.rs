// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Draws a sample text with a font list the way the candidate window does: one fallback
//! mapping per entry, the system's own fallback behind them.
use crate::font_face::{ranges, style_of, weight_of};
use weasel_ipc::w;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::*;

pub struct FontPreview {
    target: ID2D1DCRenderTarget,
    dwrite: IDWriteFactory2,
}

impl FontPreview {
    pub fn new() -> Result<FontPreview> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE };
            let target =
                d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: format, ..Default::default() })?;
            Ok(FontPreview { target, dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? })
        }
    }

    fn text_format(&self, face: &str, point: i32) -> Result<IDWriteTextFormat> {
        unsafe {
            // an impossible main font sends every character through the fallback list
            let format = self.dwrite.CreateTextFormat(
                w!("_InvalidFontName_"),
                None,
                weight_of(face),
                style_of(face),
                DWRITE_FONT_STRETCH_NORMAL,
                point as f32 * 96.0 / 72.0,
                w!(""),
            )?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_WHOLE_WORD)?;
            let builder = self.dwrite.CreateFontFallbackBuilder()?;
            for r in ranges(face) {
                let name: Vec<u16> = w(&r.name).into_iter().chain([0]).collect();
                let range = DWRITE_UNICODE_RANGE { first: r.first, last: r.last };
                // a reversed range is refused; the rest of the list still counts
                let _ = builder.AddMapping(&[range], &[name.as_ptr()], None, None, None, 1.0);
            }
            builder.AddMappings(&self.dwrite.GetSystemFontFallback()?)?;
            format.cast::<IDWriteTextFormat1>()?.SetFontFallback(&builder.CreateFontFallback()?)?;
            Ok(format)
        }
    }

    pub fn draw(&self, hdc: HDC, rc: &RECT, dpi: u32, face: &str, point: i32, text: &str) -> Result<()> {
        const MARGIN: f32 = 10.0;
        let format = if face.is_empty() || point <= 0 { None } else { Some(self.text_format(face, point)?) };
        let back = unsafe { GetSysColor(COLOR_BTNFACE) };
        let channel = |shift: u32| (back >> shift & 0xff) as f32 / 255.0;
        unsafe {
            let t = &self.target;
            t.BindDC(hdc, rc)?;
            t.SetDpi(dpi as f32, dpi as f32);
            let dip = |v: i32| v as f32 * 96.0 / dpi.max(1) as f32;
            t.BeginDraw();
            t.Clear(Some(&D2D1_COLOR_F { r: channel(0), g: channel(8), b: channel(16), a: 1.0 }));
            if let Some(format) = &format {
                let brush = t.CreateSolidColorBrush(&D2D1_COLOR_F { a: 1.0, ..Default::default() }, None)?;
                let area = D2D_RECT_F {
                    left: MARGIN,
                    top: 0.0,
                    right: dip(rc.right - rc.left) - MARGIN,
                    bottom: dip(rc.bottom - rc.top),
                };
                let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
                t.DrawText(&w(text), format, &area, &brush, options, DWRITE_MEASURING_MODE_NATURAL);
            }
            t.EndDraw(None, None)
        }
    }
}

/// All installed font families by their name in the user's language, in descending order:
/// that puts Chinese names first.
pub fn family_names() -> Result<Vec<String>> {
    let mut locale = [0u16; 85];
    unsafe {
        GetUserDefaultLocaleName(&mut locale);
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut fonts = None;
        dwrite.GetSystemFontCollection(&mut fonts, false)?;
        let fonts = fonts.ok_or(E_FAIL)?;
        let mut names = Vec::new();
        for i in 0..fonts.GetFontFamilyCount() {
            let family_name = || -> Result<String> {
                let all = fonts.GetFontFamily(i)?.GetFamilyNames()?;
                let (mut index, mut exists) = (0, BOOL::default());
                all.FindLocaleName(PCWSTR(locale.as_ptr()), &mut index, &mut exists)?;
                let index = if exists.as_bool() { index } else { 0 };
                let mut name = vec![0u16; all.GetStringLength(index)? as usize + 1];
                all.GetString(index, &mut name)?;
                name.pop();
                Ok(String::from_utf16_lossy(&name))
            };
            // one broken font must not hide all the others
            if let Ok(name) = family_name() {
                names.push(name);
            }
        }
        // the original compares UTF-16 code units
        names.sort_by_cached_key(|n| std::cmp::Reverse(w(n)));
        Ok(names)
    }
}
