// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Turns a laid-out text into coverage masks, the way Direct2D does it for its text.

use crate::geom::Size;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use weasel_ipc::types::AntiAliasMode;
use windows::Win32::Foundation::DWRITE_E_NOCOLOR;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_ORIENTATION_ANGLE,
    DWRITE_GLYPH_ORIENTATION_ANGLE_0_DEGREES, DWRITE_GLYPH_RUN, DWRITE_GLYPH_RUN_DESCRIPTION,
    DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_MATRIX, DWRITE_MEASURING_MODE,
    DWRITE_OUTLINE_THRESHOLD_ANTIALIASED, DWRITE_RENDERING_MODE_ALIASED,
    DWRITE_RENDERING_MODE_DEFAULT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_RENDERING_MODE_OUTLINE, DWRITE_STRIKETHROUGH, DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_UNDERLINE, IDWriteFactory, IDWriteFactory2,
    IDWriteFontFace, IDWriteFontFace2, IDWriteInlineObject, IDWritePixelSnapping_Impl,
    IDWriteRenderingParams, IDWriteRenderingParams1, IDWriteTextLayout, IDWriteTextRenderer,
    IDWriteTextRenderer_Impl, IDWriteTextRenderer1, IDWriteTextRenderer1_Impl,
};
use windows::core::{BOOL, IUnknown, Interface, Ref, Result, implement};

/// A rectangle of coverage values, positioned relative to the origin of the text.
pub struct Patch {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    /// One value per pixel, three with subpixel rendering.
    pub alpha: Vec<u8>,
}

/// A text ready to be blended.
pub enum Ink {
    Gray(Vec<Patch>),
    Subpixel(Vec<Patch>),
    Aliased(Vec<Patch>),
    /// Contains colour glyphs; drawn by Direct2D for one text colour, premultiplied.
    Picture { color: i32, left: i32, top: i32, width: i32, data: Vec<u32> },
}

impl Ink {
    /// Memory the masks or the picture take.
    pub fn bytes(&self) -> usize {
        match self {
            Ink::Gray(p) | Ink::Subpixel(p) | Ink::Aliased(p) => {
                p.iter().map(|p| p.alpha.len()).sum()
            }
            Ink::Picture { data, .. } => data.len() * 4,
        }
    }
}

struct Run {
    face: IDWriteFontFace,
    size: f32,
    indices: Vec<u16>,
    advances: Vec<f32>,
    offsets: Vec<DWRITE_GLYPH_OFFSET>,
    sideways: bool,
    bidi: u32,
    x: f32,
    y: f32,
    angle: DWRITE_GLYPH_ORIENTATION_ANGLE,
    measuring: DWRITE_MEASURING_MODE,
}

type Runs = RefCell<Vec<Run>>;

/// Receives the glyph runs of a layout object. It has no state of its own: the list to fill
/// is handed through DirectWrite as the "drawing context".
#[implement(IDWriteTextRenderer1)]
struct Collector;

impl Collector {
    /// # Safety
    /// `run` must point to a valid glyph run, as DirectWrite guarantees for its callbacks, and
    /// `runs` to a `Runs`.
    unsafe fn take(
        runs: *const c_void,
        x: f32,
        y: f32,
        angle: DWRITE_GLYPH_ORIENTATION_ANGLE,
        measuring: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
    ) {
        let Some(run) = (unsafe { run.as_ref() }) else { return };
        let Some(face) = run.fontFace.as_ref() else { return };
        let n = run.glyphCount as usize;
        if n == 0 || run.glyphIndices.is_null() {
            return;
        }
        // SAFETY: the arrays have `glyphCount` elements; the last two may be missing.
        let (indices, advances, offsets) = unsafe {
            (
                std::slice::from_raw_parts(run.glyphIndices, n).to_vec(),
                if run.glyphAdvances.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(run.glyphAdvances, n).to_vec()
                },
                if run.glyphOffsets.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(run.glyphOffsets, n).to_vec()
                },
            )
        };
        if let Some(runs) = unsafe { runs.cast::<Runs>().as_ref() }
            && let Ok(mut runs) = runs.try_borrow_mut()
        {
            runs.push(Run {
                face: face.clone(),
                size: run.fontEmSize,
                indices,
                advances,
                offsets,
                sideways: run.isSideways.as_bool(),
                bidi: run.bidiLevel,
                x,
                y,
                angle,
                measuring,
            });
        }
    }
}

impl IDWritePixelSnapping_Impl for Collector_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> {
        Ok(false.into())
    }
    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        if let Some(t) = unsafe { transform.as_mut() } {
            *t = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() };
        }
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> {
        Ok(1.0)
    }
}

// Lines and inline objects are never asked for, so there is nothing to draw for them.
impl IDWriteTextRenderer_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        runs: *const c_void,
        x: f32,
        y: f32,
        measuring: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        let angle = DWRITE_GLYPH_ORIENTATION_ANGLE_0_DEGREES;
        unsafe { Collector::take(runs, x, y, angle, measuring, run) };
        Ok(())
    }
    fn DrawUnderline(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_UNDERLINE,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: Ref<IDWriteInlineObject>,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
}

impl IDWriteTextRenderer1_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        runs: *const c_void,
        x: f32,
        y: f32,
        angle: DWRITE_GLYPH_ORIENTATION_ANGLE,
        measuring: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        unsafe { Collector::take(runs, x, y, angle, measuring, run) };
        Ok(())
    }
    fn DrawUnderline(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: DWRITE_GLYPH_ORIENTATION_ANGLE,
        _: *const DWRITE_UNDERLINE,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: DWRITE_GLYPH_ORIENTATION_ANGLE,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: DWRITE_GLYPH_ORIENTATION_ANGLE,
        _: Ref<IDWriteInlineObject>,
        _: BOOL,
        _: BOOL,
        _: Ref<IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
}

pub struct Rasterizer {
    factory: IDWriteFactory,
    /// Present on Windows 8.1, 10, and 11; absent on Windows 7.
    factory2: Option<IDWriteFactory2>,
    params: IDWriteRenderingParams,
    renderer: IDWriteTextRenderer,
    gamma: [f32; 4],
    gray_contrast: f32,
    subpixel_contrast: f32,
    /// Tables of the colours used last.
    gray: Vec<(i32, [u8; 256])>,
    subpixel: Vec<(i32, [[u8; 256]; 3])>,
}

/// Ratios for the approximate gamma correction of the text shaders of Direct2D, by gamma from
/// 1.0 to 2.2. They and the formulas below are those of dwrite.cpp and dwrite.hlsl in Windows
/// Terminal (MIT, Microsoft Corporation).
const GAMMA_RATIOS: [[f32; 4]; 13] = [
    [0.0, 0.0, 0.0, 0.0],
    [0.0166, -0.0807, 0.2227, -0.0751],
    [0.0350, -0.1760, 0.4325, -0.1370],
    [0.0543, -0.2821, 0.6302, -0.1876],
    [0.0739, -0.3963, 0.8167, -0.2287],
    [0.0933, -0.5161, 0.9926, -0.2616],
    [0.1121, -0.6395, 1.1588, -0.2877],
    [0.1300, -0.7649, 1.3159, -0.3080],
    [0.1469, -0.8911, 1.4644, -0.3234],
    [0.1627, -1.0170, 1.6051, -0.3347],
    [0.1773, -1.1420, 1.7385, -0.3426],
    [0.1908, -1.2652, 1.8650, -0.3476],
    [0.2031, -1.3864, 1.9851, -0.3501],
];

impl Rasterizer {
    pub fn new(factory: &IDWriteFactory) -> Result<Self> {
        let renderer: IDWriteTextRenderer1 = Collector.into();
        let factory2 = factory.cast::<IDWriteFactory2>().ok();
        unsafe {
            let params = factory.CreateRenderingParams()?;
            let index = ((params.GetGamma() * 10.0 + 0.5) as i32 - 10).clamp(0, 12) as usize;
            let r = GAMMA_RATIOS[index].map(|v| v / 4.0);
            let norm13 = (0x1_0000 as f64 / (255.0 * 255.0) * 4.0) as f32;
            let norm24 = (0x100 as f64 / 255.0 * 4.0) as f32;
            let subpixel_contrast = params.GetEnhancedContrast();
            // IDWriteRenderingParams1 requires Win7 Platform Update or Win8+.
            let gray_contrast = params
                .cast::<IDWriteRenderingParams1>()
                .map(|p1| p1.GetGrayscaleEnhancedContrast())
                .unwrap_or(subpixel_contrast);
            Ok(Rasterizer {
                factory: factory.clone(),
                factory2,
                gamma: [norm13 * r[0], norm24 * r[1], norm13 * r[2], norm24 * r[3]],
                gray_contrast,
                subpixel_contrast,
                params,
                renderer: renderer.cast()?,
                gray: Vec::new(),
                subpixel: Vec::new(),
            })
        }
    }

    /// Masks of a text, given the place of its origin. None if it has colour glyphs.
    pub fn rasterize(
        &self,
        layout: &IDWriteTextLayout,
        origin: (f32, f32),
        mode: AntiAliasMode,
    ) -> Option<Ink> {
        let runs = self.runs(layout, origin)?;
        (!runs.iter().any(|r| self.has_color(r))).then(|| self.ink(&runs, mode))
    }

    fn runs(&self, layout: &IDWriteTextLayout, (x, y): (f32, f32)) -> Option<Vec<Run>> {
        let runs = Runs::default();
        unsafe { layout.Draw(Some((&raw const runs).cast()), &self.renderer, x, y) }.ok()?;
        Some(runs.into_inner())
    }

    fn ink(&self, runs: &[Run], mode: AntiAliasMode) -> Ink {
        let patches =
            |antialias| runs.iter().filter_map(|r| self.patch(r, antialias).ok()?).collect();
        match mode {
            AntiAliasMode::ClearType => Ink::Subpixel(patches(mode)),
            AntiAliasMode::Aliased => Ink::Aliased(patches(mode)),
            // On a window with transparent parts "default" means grayscale.
            _ => Ink::Gray(patches(AntiAliasMode::Grayscale)),
        }
    }

    fn has_color(&self, run: &Run) -> bool {
        let Some(factory2) = &self.factory2 else { return false };
        let Ok(face) = run.face.cast::<IDWriteFontFace2>() else { return false };
        if !unsafe { face.IsColorFont() }.as_bool() {
            return false;
        }
        with_glyphs(run, |glyphs| {
            let result = unsafe {
                factory2.TranslateColorGlyphRun(0.0, 0.0, glyphs, None, run.measuring, None, 0)
            };
            // Any other failure is best left to Direct2D as well.
            !result.is_err_and(|e| e.code() == DWRITE_E_NOCOLOR)
        })
    }

    fn patch(&self, run: &Run, mode: AntiAliasMode) -> Result<Option<Patch>> {
        if let (Some(factory2), Ok(face2)) = (&self.factory2, run.face.cast::<IDWriteFontFace2>()) {
            return self.patch_dwrite2(factory2, &face2, run, mode);
        }
        self.patch_dwrite1(run, mode)
    }

    /// Windows 8.1/10/11 path: identical to Direct2D's DirectWrite 2 rasterizer.
    fn patch_dwrite2(
        &self,
        factory2: &IDWriteFactory2,
        face2: &IDWriteFontFace2,
        run: &Run,
        mode: AntiAliasMode,
    ) -> Result<Option<Patch>> {
        unsafe {
            let m = DWRITE_MATRIX { dx: run.x, dy: run.y, ..turned(run.angle, run.sideways) };
            let mut rendering = DWRITE_RENDERING_MODE_DEFAULT;
            let mut grid = DWRITE_GRID_FIT_MODE_DEFAULT;
            face2.GetRecommendedRenderingMode(
                run.size,
                96.0,
                96.0,
                Some(&m),
                run.sideways,
                DWRITE_OUTLINE_THRESHOLD_ANTIALIASED,
                run.measuring,
                &self.params,
                &mut rendering,
                &mut grid,
            )?;
            if rendering == DWRITE_RENDERING_MODE_OUTLINE {
                // Very large text; masks cannot be made in this mode.
                rendering = DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC;
            }
            let (antialias, texture, depth) = match mode {
                AntiAliasMode::ClearType => {
                    (DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE, DWRITE_TEXTURE_CLEARTYPE_3x1, 3)
                }
                // The name of the texture is older than its use for grayscale.
                _ => (DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1, 1),
            };
            if mode == AntiAliasMode::Aliased {
                rendering = DWRITE_RENDERING_MODE_ALIASED;
            }
            let analysis = with_glyphs(run, |glyphs| {
                factory2.CreateGlyphRunAnalysis(
                    glyphs,
                    Some(&m),
                    rendering,
                    run.measuring,
                    grid,
                    antialias,
                    0.0,
                    0.0,
                )
            })?;
            let b = analysis.GetAlphaTextureBounds(texture)?;
            let (width, height) = (b.right - b.left, b.bottom - b.top);
            if !(Size { cx: width, cy: height }).is_sane() {
                return Ok(None);
            }
            let mut alpha = vec![0u8; width as usize * height as usize * depth];
            analysis.CreateAlphaTexture(texture, &b, &mut alpha)?;
            Ok(Some(Patch { left: b.left, top: b.top, width, alpha }))
        }
    }

    /// Windows 7 RTM/SP1 path using base `IDWriteFactory` and `IDWriteFontFace`.
    fn patch_dwrite1(&self, run: &Run, mode: AntiAliasMode) -> Result<Option<Patch>> {
        unsafe {
            let m = DWRITE_MATRIX { dx: run.x, dy: run.y, ..turned(run.angle, run.sideways) };
            let mut rendering =
                run.face.GetRecommendedRenderingMode(run.size, 96.0, run.measuring, &self.params)?;
            if rendering == DWRITE_RENDERING_MODE_OUTLINE {
                rendering = DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC;
            }
            if mode == AntiAliasMode::Aliased {
                rendering = DWRITE_RENDERING_MODE_ALIASED;
            }
            let analysis = with_glyphs(run, |glyphs| {
                self.factory.CreateGlyphRunAnalysis(
                    glyphs,
                    1.0,
                    Some(&m),
                    rendering,
                    run.measuring,
                    0.0,
                    0.0,
                )
            })?;
            let aliased = mode == AntiAliasMode::Aliased || rendering == DWRITE_RENDERING_MODE_ALIASED;
            if aliased {
                let b = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)?;
                let (width, height) = (b.right - b.left, b.bottom - b.top);
                if !(Size { cx: width, cy: height }).is_sane() {
                    return Ok(None);
                }
                let pixels = width as usize * height as usize;
                let mut raw = vec![0u8; pixels];
                analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &b, &mut raw)?;
                let alpha = if mode == AntiAliasMode::ClearType {
                    raw.into_iter().flat_map(|v| [v, v, v]).collect()
                } else {
                    raw
                };
                return Ok(Some(Patch { left: b.left, top: b.top, width, alpha }));
            }
            let b = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)?;
            let (width, height) = (b.right - b.left, b.bottom - b.top);
            if !(Size { cx: width, cy: height }).is_sane() {
                return Ok(None);
            }
            let mut rgb = vec![0u8; width as usize * height as usize * 3];
            analysis.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &b, &mut rgb)?;
            let alpha = if mode == AntiAliasMode::ClearType {
                rgb
            } else {
                rgb.chunks_exact(3)
                    .map(|c| ((u16::from(c[0]) + u16::from(c[1]) + u16::from(c[2]) + 1) / 3) as u8)
                    .collect()
            };
            Ok(Some(Patch { left: b.left, top: b.top, width, alpha }))
        }
    }

    /// Light text on dark ground needs less contrast.
    fn contrast(&self, base: f32, [r, g, b]: [f32; 3]) -> f32 {
        let lightness = 0.30 * r + 0.59 * g + 0.11 * b;
        base * (3.0 - 4.0 * lightness).clamp(0.0, 1.0)
    }

    /// What Direct2D makes of a coverage value for a colour channel of intensity `f`.
    fn table(&self, contrast: f32, f: f32) -> [u8; 256] {
        let g = self.gamma;
        std::array::from_fn(|i| {
            let a = i as f32 / 255.0;
            let a = a * (contrast + 1.0) / (a * contrast + 1.0);
            let a = a + a * (1.0 - a) * ((g[0] * f + g[1]) * a + (g[2] * f + g[3]));
            (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
        })
    }

    pub fn gray_table(&mut self, color: i32) -> [u8; 256] {
        if let Some((_, t)) = self.gray.iter().find(|(c, _)| *c == color) {
            return *t;
        }
        let rgb = straight(color);
        // One mask for all channels needs one intensity for all of them.
        let intensity = 0.25 * rgb[0] + 0.5 * rgb[1] + 0.25 * rgb[2];
        let t = self.table(self.contrast(self.gray_contrast, rgb), intensity);
        if self.gray.len() >= 16 {
            self.gray.remove(0);
        }
        self.gray.push((color, t));
        t
    }

    pub fn subpixel_tables(&mut self, color: i32) -> [[u8; 256]; 3] {
        if let Some((_, t)) = self.subpixel.iter().find(|(c, _)| *c == color) {
            return *t;
        }
        let rgb = straight(color);
        let contrast = self.contrast(self.subpixel_contrast, rgb);
        let t = rgb.map(|f| self.table(contrast, f));
        if self.subpixel.len() >= 16 {
            self.subpixel.remove(0);
        }
        self.subpixel.push((color, t));
        t
    }
}

/// `GetGlyphOrientationTransform`: how a run of a vertical column has to be turned. The glyphs of
/// a "sideways" run lie on their left side, so one more quarter turn sets them upright.
fn turned(angle: DWRITE_GLYPH_ORIENTATION_ANGLE, sideways: bool) -> DWRITE_MATRIX {
    let (m11, m12, m21, m22) = match (angle.0 + i32::from(sideways)) & 3 {
        0 => (1.0, 0.0, 0.0, 1.0),
        1 => (0.0, 1.0, -1.0, 0.0),
        2 => (-1.0, 0.0, 0.0, -1.0),
        _ => (0.0, -1.0, 1.0, 0.0),
    };
    DWRITE_MATRIX { m11, m12, m21, m22, dx: 0.0, dy: 0.0 }
}

fn straight(color: i32) -> [f32; 3] {
    [0, 8, 16].map(|shift| (color as u32 >> shift & 0xff) as f32 / 255.0)
}

/// Lends a run to DirectWrite in the form it wants.
fn with_glyphs<T>(run: &Run, f: impl FnOnce(*const DWRITE_GLYPH_RUN) -> T) -> T {
    let or_null = |empty: bool, p| if empty { std::ptr::null() } else { p };
    let mut glyphs = DWRITE_GLYPH_RUN {
        fontFace: ManuallyDrop::new(Some(run.face.clone())),
        fontEmSize: run.size,
        glyphCount: run.indices.len() as u32,
        glyphIndices: run.indices.as_ptr(),
        glyphAdvances: or_null(run.advances.is_empty(), run.advances.as_ptr()),
        glyphOffsets: if run.offsets.is_empty() {
            std::ptr::null()
        } else {
            run.offsets.as_ptr()
        },
        isSideways: run.sideways.into(),
        bidiLevel: run.bidi,
    };
    let out = f(&glyphs);
    // SAFETY: not used again; gives the reference taken above back.
    unsafe { ManuallyDrop::drop(&mut glyphs.fontFace) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_text::{ColorText, MARGIN};
    use windows::Win32::Graphics::Direct2D::{
        D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FLOW_DIRECTION_RIGHT_TO_LEFT, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE,
        DWRITE_FONT_WEIGHT, DWRITE_READING_DIRECTION_TOP_TO_BOTTOM,
    };
    use windows::core::{HSTRING, w};

    #[test]
    fn quarter_turns() {
        // Where the line of a run points to on the screen.
        let along = |angle, sideways| {
            let m = turned(DWRITE_GLYPH_ORIENTATION_ANGLE(angle), sideways);
            (m.m11, m.m12)
        };
        assert_eq!(along(0, false), (1.0, 0.0));
        // In a column Latin text lies on its side and ideographs stand upright, but both of
        // them run downwards.
        assert_eq!(along(1, false), (0.0, 1.0));
        assert_eq!(along(0, true), (0.0, 1.0));
        assert_eq!(along(2, false), (-1.0, 0.0));
        assert_eq!(along(3, false), (0.0, -1.0));
        assert_eq!(along(3, true), (1.0, 0.0));
    }

    const BLACK: i32 = 0xff00_0000u32 as i32;
    const BOX: Size = Size { cx: 260, cy: 260 };
    const WIDTH: i32 = BOX.cx + 2 * MARGIN;

    fn layout(
        factory: &IDWriteFactory,
        (family, size, weight, style): (&str, f32, i32, i32),
        vertical: bool,
        text: &str,
    ) -> Result<IDWriteTextLayout> {
        unsafe {
            let format = factory.CreateTextFormat(
                &HSTRING::from(family),
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE(style),
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            if vertical {
                format.SetReadingDirection(DWRITE_READING_DIRECTION_TOP_TO_BOTTOM)?;
                format.SetFlowDirection(DWRITE_FLOW_DIRECTION_RIGHT_TO_LEFT)?;
            }
            let text: Vec<u16> = text.encode_utf16().collect();
            factory.CreateTextLayout(&text, &format, BOX.cx as f32, BOX.cy as f32)
        }
    }

    /// Coverage before any correction, `depth` values per pixel of the picture.
    fn plane(patches: &[Patch], depth: usize) -> Vec<u8> {
        let mut out = vec![0u8; WIDTH as usize * WIDTH as usize * depth];
        for p in patches {
            let line = p.width as usize * depth;
            for (y, row) in (p.top + MARGIN..).zip(p.alpha.chunks_exact(line)) {
                let at = (y * WIDTH + p.left + MARGIN) as usize * depth;
                for (o, &v) in out[at..at + line].iter_mut().zip(row) {
                    *o = (*o).max(v);
                }
            }
        }
        out
    }

    /// One run per glyph, at the nearest of `parts` steps per pixel along the line.
    fn split(runs: &[Run], parts: Option<f32>) -> Vec<Run> {
        let mut out = Vec::new();
        for r in runs {
            let m = turned(r.angle, r.sideways);
            let mut along = 0.0;
            for i in 0..r.indices.len() {
                let snap = |v: f32| parts.map_or(v, |n| (v * n).round() / n);
                let place = |from: f32, axis: f32| {
                    if axis == 0.0 { from } else { snap(from + along * axis) }
                };
                out.push(Run {
                    face: r.face.clone(),
                    size: r.size,
                    indices: vec![r.indices[i]],
                    advances: r.advances.get(i).map(|&a| vec![a]).unwrap_or_default(),
                    offsets: r.offsets.get(i).map(|&o| vec![o]).unwrap_or_default(),
                    sideways: r.sideways,
                    bidi: r.bidi,
                    x: place(r.x, m.m11),
                    y: place(r.y, m.m12),
                    angle: r.angle,
                    measuring: r.measuring,
                });
                along += r.advances.get(i).copied().unwrap_or(0.0);
            }
        }
        out
    }

    /// How far two pictures are apart: on average over the pixels that are not blank in both,
    /// at most, and how many values differ by more than 24.
    fn difference(pairs: impl Iterator<Item = (u8, u8)>, blank: u8) -> (f64, u8, usize) {
        let (mut sum, mut most, mut far, mut inked) = (0u64, 0u8, 0usize, 0u64);
        for (a, b) in pairs {
            let d = a.abs_diff(b);
            inked += u64::from(a != blank || b != blank);
            sum += u64::from(d);
            most = most.max(d);
            far += usize::from(d > 24);
        }
        (sum as f64 / inked.max(1) as f64, most, far)
    }

    const TEXT: &str = "配色 1. pei fjW鬱，";
    const YAHEI: (&str, f32, i32, i32) = ("Microsoft YaHei", 18.667, 400, 0);

    /// Our masks and Direct2D side by side. None where there is no DirectWrite.
    struct Pair {
        factory: IDWriteFactory,
        raster: Rasterizer,
        d2d: ColorText,
        _alone: std::sync::MutexGuard<'static, ()>,
    }

    impl Pair {
        fn new() -> Option<Pair> {
            let alone = crate::tests::alone();
            let factory = crate::text::create_factory().ok()?;
            let raster = Rasterizer::new(&factory).ok()?;
            Some(Pair { factory, raster, d2d: ColorText::default(), _alone: alone })
        }
        /// What Direct2D draws, without a ground if that is 0.
        fn theirs(&mut self, l: &IDWriteTextLayout, x: f32, color: i32, ground: i32) -> Vec<u32> {
            let mode = if ground == 0 {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE
            };
            let picture = self.d2d.picture(l, (x, 0.0), BOX, mode, color, ground);
            picture.map(|(_, data)| data).unwrap_or_default()
        }
    }

    // The next three tests print how close we are; run them with `--nocapture` to read it.

    #[test]
    fn glyphs_sit_where_direct2d_puts_them() {
        let Some(mut pair) = Pair::new() else { return };
        let fonts = [
            YAHEI,
            ("Microsoft YaHei", 28.0, 700, 0),
            ("SimSun", 12.0, 400, 0),
            ("SimSun", 18.667, 400, 0),
            ("Segoe UI", 16.0, 600, 2),
            ("Consolas", 20.0, 400, 0),
        ];
        let black = pair.raster.gray_table(BLACK);
        let mut worst = 0.0f64;
        for (font, vertical) in fonts.into_iter().flat_map(|f| [(f, false), (f, true)]) {
            let Ok(l) = layout(&pair.factory, font, vertical, TEXT) else { continue };
            let theirs = pair.theirs(&l, 0.3, BLACK, 0);
            let runs = pair.raster.runs(&l, (0.3, 0.0)).unwrap_or_default();
            if theirs.is_empty() || runs.is_empty() {
                println!("{font:?}: nothing to compare here");
                continue;
            }
            let distance = |runs: &[Run]| {
                let Ink::Gray(patches) = pair.raster.ink(runs, AntiAliasMode::Grayscale) else {
                    return (0.0, 0, 0);
                };
                let ours = plane(&patches, 1).into_iter().map(|c| black[c as usize]);
                difference(ours.zip(theirs.iter().map(|p| (p >> 24) as u8)), 0)
            };
            let whole = distance(&runs);
            worst = worst.max(whole.0);
            // Other ways to place the glyphs, to see which one Direct2D follows.
            let others = [None, Some(4.0), Some(1.0)].map(|parts| distance(&split(&runs, parts)));
            println!(
                "{font:?} vertical {vertical}, {} runs: {whole:.2?}; glyph by glyph {:.2?}, at \
                 quarters of a pixel {:.2?}, at whole pixels {:.2?}",
                runs.len(),
                others[0],
                others[1],
                others[2],
            );
        }
        assert!(worst < 12.0, "texts look different from Direct2D: {worst:.2} on average");
    }

    #[test]
    fn grayscale_is_corrected_like_direct2d_does_it() {
        let Some(mut pair) = Pair::new() else { return };
        let p = pair.raster.params.clone();
        unsafe {
            println!(
                "gamma {}, contrast {}, for grayscale {}, level {}, geometry {}, mode {}",
                p.GetGamma(),
                p.GetEnhancedContrast(),
                pair.raster.gray_contrast,
                p.GetClearTypeLevel(),
                p.GetPixelGeometry().0,
                p.GetRenderingMode().0,
            );
        }
        let Ok(l) = layout(&pair.factory, YAHEI, false, TEXT) else { return };
        let ink = pair.raster.rasterize(&l, (0.0, 0.0), AntiAliasMode::Grayscale);
        let Some(Ink::Gray(patches)) = ink else { return };
        let coverage = plane(&patches, 1);
        for color in [0xff00_0000u32, 0xffff_ffff, 0xff00_00ff, 0xff00_ff00, 0xffff_0000, 0x8080_8080] {
            let theirs = pair.theirs(&l, 0.0, color as i32, 0);
            if theirs.is_empty() {
                println!("no Direct2D here");
                return;
            }
            let table = pair.raster.gray_table(color as i32);
            // For each coverage: how often, least, most and sum of the opacities.
            let mut seen = [(0u32, 255u32, 0u32, 0u32); 256];
            for (&c, t) in coverage.iter().zip(&theirs) {
                let t = (t >> 24) * 255 / (color >> 24);
                let s = &mut seen[c as usize];
                *s = (s.0 + 1, s.1.min(t), s.2.max(t), s.3 + t);
            }
            let used: Vec<usize> = (0..256).filter(|&c| seen[c].0 > 0).collect();
            let samples: Vec<String> = used
                .iter()
                .step_by((used.len() / 14).max(1))
                .map(|&c| {
                    let (n, least, most, sum) = seen[c];
                    format!("{c}: {least}..{most} about {}, ours {}", sum / n, table[c])
                })
                .collect();
            println!("{color:08x}, {} levels: {}", used.len(), samples.join("; "));
        }
    }

    #[test]
    fn subpixels_are_corrected_like_direct2d_does_it() {
        let Some(mut pair) = Pair::new() else { return };
        let Ok(l) = layout(&pair.factory, YAHEI, false, TEXT) else { return };
        let ink = pair.raster.rasterize(&l, (0.0, 0.0), AntiAliasMode::ClearType);
        let Some(Ink::Subpixel(patches)) = ink else { return };
        let coverage = plane(&patches, 3);
        for (color, ground) in [(BLACK, 255u8), (-1, 0), (0xffc0_4020u32 as i32, 255)] {
            let filled = u32::from_le_bytes([ground, ground, ground, 255]);
            let theirs = pair.theirs(&l, 0.0, color, filled as i32);
            if theirs.is_empty() {
                return;
            }
            let tables = pair.raster.subpixel_tables(color);
            let ours = coverage.iter().enumerate().map(|(k, &c)| {
                let a = u32::from(tables[k % 3][c as usize]);
                let ink = color as u32 >> (8 * (k % 3)) & 0xff;
                ((ink * a + u32::from(ground) * (255 - a) + 127) / 255) as u8
            });
            let theirs = theirs.iter().flat_map(|p| [p >> 16, p >> 8, *p]).map(|v| v as u8);
            let far = difference(ours.zip(theirs), ground);
            println!("subpixel {color:08x} on {ground:02x}: {far:.2?}");
        }
    }

    #[test]
    fn dwrite1_win7_fallback_produces_masks() {
        let Some(pair) = Pair::new() else { return };
        let Ok(l) = layout(&pair.factory, YAHEI, false, TEXT) else { return };
        let Some(runs) = pair.raster.runs(&l, (0.0, 0.0)) else { return };
        if runs.is_empty() {
            return;
        }
        for mode in [AntiAliasMode::Grayscale, AntiAliasMode::ClearType, AntiAliasMode::Aliased] {
            let patches: Vec<Patch> = runs.iter().filter_map(|r| pair.raster.patch_dwrite1(r, mode).ok()?).collect();
            let depth = if mode == AntiAliasMode::ClearType { 3 } else { 1 };
            assert!(patches.iter().all(|p| p.alpha.len() % (p.width.max(1) as usize * depth) == 0));
        }
    }
}
