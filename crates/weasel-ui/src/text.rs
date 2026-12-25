// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Text measuring and the masks to draw it with, both from DirectWrite.
//!
//! The original creates three layout objects for every text on every key: two to measure it
//! and one to draw it. Here one object per text does all three jobs and is kept together with
//! the finished masks, so texts that stay on screen or come back (labels, comments, repeated
//! words) cost next to nothing.

use crate::font;
use crate::color_text::ColorText;
use crate::geom::{Rect, Size};
use crate::glyphs::{Ink, Rasterizer};
use crate::layout::{Font, Measure, Points, is_vertical_text};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;
use weasel_ipc::types::{AntiAliasMode, UIStyle, WString};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FLOW_DIRECTION_LEFT_TO_RIGHT,
    DWRITE_FLOW_DIRECTION_RIGHT_TO_LEFT, DWRITE_FONT_STRETCH, DWRITE_FONT_STYLE,
    DWRITE_FONT_WEIGHT, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_READING_DIRECTION_TOP_TO_BOTTOM, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_UNICODE_RANGE, DWRITE_WORD_WRAPPING, DWRITE_WORD_WRAPPING_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WHOLE_WORD, IDWriteFactory, IDWriteFactory2,
    IDWriteTextFormat, IDWriteTextFormat1, IDWriteTextLayout,
};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, Result, w};

/// Texts kept at most. A page shows some twenty; the others are words that come back while
/// typing goes on. Each takes one or two kilobytes at ordinary sizes.
const MAX_TEXTS: usize = 512;
/// Emoji are kept as pictures, a hundred times the size of the masks for a word, and every
/// program with a text field has a cache like this one.
const MAX_INK: usize = 4 << 20;
/// Formats kept at most; only the full-screen font search uses more than four.
const MAX_FORMATS: usize = 32;

/// The parts of the style that decide what texts look like, colours excepted.
#[derive(Clone, Default, PartialEq)]
struct Basis {
    dpi: u32,
    vertical: bool,
    left_to_right: bool,
    linespacing: i32,
    baseline: i32,
    max_width: i32,
    max_height: i32,
    points: Points,
    face: WString,
    label_face: WString,
    comment_face: WString,
}

#[derive(Clone, PartialEq)]
struct FormatKey {
    /// 0 text, 1 label, 2 comment: index into the faces of the basis.
    face: u8,
    point: i32,
    wrapping: DWRITE_WORD_WRAPPING,
}

struct Format {
    key: FormatKey,
    /// Distinguishes texts made with different formats; never reused.
    id: u32,
    object: IDWriteTextFormat,
    /// Extra per-range families applied directly on layouts when DirectWrite 2 font fallback
    /// is unavailable (Windows 7).
    extra_families: Vec<font::Family>,
}

struct Entry {
    format: u32,
    text: Box<[u16]>,
    size: Size,
    /// Ink sticking out before the first glyph; the text is moved in by this much.
    lead: f32,
    /// Dropped once the masks are made: they are all it is needed for, and much smaller.
    object: Option<IDWriteTextLayout>,
    /// Box the masks are for, or going to be.
    fitted: Size,
    /// The masks, and the antialiasing they were made with. A text with colour glyphs has a
    /// picture for each colour it is shown in.
    inks: Vec<(AntiAliasMode, Rc<Ink>)>,
    used: u32,
}

/// The keys are hashes already.
#[derive(Default)]
struct NoHash(u64);
impl Hasher for NoHash {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _: &[u8]) {}
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
}

pub struct TextEngine {
    /// None only on systems without a usable DirectWrite; the window then has boxes of plausible
    /// size, but no letters.
    factory: Option<IDWriteFactory>,
    /// Present on Windows 8.1, 10, and 11; absent on Windows 7.
    factory2: Option<IDWriteFactory2>,
    basis: Basis,
    points: Points,
    formats: Vec<Format>,
    /// Format in use for each `Font`.
    current: [Option<(u32, IDWriteTextFormat)>; 4],
    next_id: u32,
    texts: HashMap<u64, Entry, BuildHasherDefault<NoHash>>,
    /// Bytes of ink in `texts`, or a little more than that.
    ink_bytes: usize,
    clock: u32,
    rasterizer: Option<Rasterizer>,
    color_text: ColorText,
}

pub fn create_factory() -> Result<IDWriteFactory> {
    type Create = unsafe extern "system" fn(
        DWRITE_FACTORY_TYPE,
        *const GUID,
        *mut Option<IUnknown>,
    ) -> HRESULT;
    let f = crate::sys::system_proc(w!("dwrite.dll"), c"DWriteCreateFactory")
        .ok_or_else(windows::core::Error::from_thread)?;
    let mut out = None;
    // SAFETY: documented signature; base IDWriteFactory works on Windows 7 RTM through 11.
    unsafe {
        let f: Create = std::mem::transmute(f);
        f(DWRITE_FACTORY_TYPE_SHARED, &IDWriteFactory::IID, &mut out).ok()?;
    }
    out.ok_or_else(windows::core::Error::empty)?.cast()
}

impl TextEngine {
    pub fn new() -> Self {
        let factory = create_factory().ok();
        let factory2 = factory.as_ref().and_then(|f| f.cast::<IDWriteFactory2>().ok());
        TextEngine {
            rasterizer: factory.as_ref().and_then(|f| Rasterizer::new(f).ok()),
            color_text: ColorText::default(),
            factory,
            factory2,
            basis: Basis::default(),
            points: Points::default(),
            formats: Vec::new(),
            current: Default::default(),
            next_id: 0,
            texts: HashMap::default(),
            ink_bytes: 0,
            clock: 0,
        }
    }

    /// Points to pixels.
    fn font_scale(&self) -> f32 {
        self.basis.dpi as f32 / 72.0
    }

    /// Adopts fonts and wrapping of a style. Cheap when nothing relevant has changed.
    pub fn configure(&mut self, style: &UIStyle, dpi: u32) {
        let points = Points {
            label: style.label_font_point,
            text: style.font_point,
            comment: style.comment_font_point,
        };
        let b = &self.basis;
        let same = b.dpi == dpi
            && b.vertical == is_vertical_text(style.layout_type)
            && b.left_to_right == style.vertical_text_left_to_right
            && b.linespacing == style.linespacing
            && b.baseline == style.baseline
            && b.max_width == style.max_width
            && b.max_height == style.max_height
            && b.points == points
            && b.face == style.font_face
            && b.label_face == style.label_font_face
            && b.comment_face == style.comment_font_face;
        if same {
            return;
        }
        self.basis = Basis {
            dpi,
            vertical: is_vertical_text(style.layout_type),
            left_to_right: style.vertical_text_left_to_right,
            linespacing: style.linespacing,
            baseline: style.baseline,
            max_width: style.max_width,
            max_height: style.max_height,
            points,
            face: style.font_face.clone(),
            label_face: style.label_font_face.clone(),
            comment_face: style.comment_font_face.clone(),
        };
        self.texts.clear();
        self.ink_bytes = 0;
        self.formats.clear();
        self.select_formats(points);
    }

    /// `InitFontFormats`
    fn select_formats(&mut self, points: Points) {
        self.points = points;
        let limit = if self.basis.vertical { self.basis.max_height } else { self.basis.max_width };
        let (text, preedit) = if limit == 0 {
            (DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_NO_WRAP)
        } else {
            (DWRITE_WORD_WRAPPING_WHOLE_WORD, DWRITE_WORD_WRAPPING_CHARACTER)
        };
        self.current = [
            self.format(FormatKey { face: 0, point: points.text, wrapping: preedit }),
            self.format(FormatKey { face: 0, point: points.text, wrapping: text }),
            self.format(FormatKey { face: 1, point: points.label, wrapping: text }),
            self.format(FormatKey { face: 2, point: points.comment, wrapping: text }),
        ];
    }

    fn format(&mut self, key: FormatKey) -> Option<(u32, IDWriteTextFormat)> {
        if let Some(f) = self.formats.iter().find(|f| f.key == key) {
            return Some((f.id, f.object.clone()));
        }
        let (object, extra_families) = self.create_format(&key)?;
        if self.formats.len() >= MAX_FORMATS {
            self.formats.remove(0);
        }
        self.next_id += 1;
        self.formats.push(Format {
            key,
            id: self.next_id,
            object: object.clone(),
            extra_families,
        });
        Some((self.next_id, object))
    }

    fn create_format(&self, key: &FormatKey) -> Option<(IDWriteTextFormat, Vec<font::Family>)> {
        let b = &self.basis;
        let face = [&b.face, &b.label_face, &b.comment_face][key.face as usize];
        if key.point <= 0 || face.is_empty() {
            return None;
        }
        let face = font::parse(&String::from_utf16_lossy(face));
        let factory = self.factory.as_ref()?;
        let build = || -> Result<(IDWriteTextFormat, Vec<font::Family>)> {
            unsafe {
                let scale = self.font_scale();
                let mut extra_families = Vec::new();
                let format: IDWriteTextFormat = if let Some(factory2) = &self.factory2 {
                    // Windows 8.1/10/11: a family that does not exist sends every character
                    // through the fallback list, which is where the fonts of the user are.
                    let format: IDWriteTextFormat1 = factory2
                        .CreateTextFormat(
                            w!("_InvalidFontName_"),
                            None,
                            DWRITE_FONT_WEIGHT(face.weight),
                            DWRITE_FONT_STYLE(face.style),
                            DWRITE_FONT_STRETCH(face.stretch),
                            key.point as f32 * scale,
                            w!(""),
                        )?
                        .cast()?;
                    let builder = factory2.CreateFontFallbackBuilder()?;
                    for family in &face.families {
                        let range = DWRITE_UNICODE_RANGE { first: family.first, last: family.last };
                        let name = HSTRING::from(&family.name);
                        // A family DirectWrite refuses is a typing mistake in the configuration;
                        // the remaining ones still apply.
                        let _ = builder.AddMapping(
                            &[range],
                            &[name.as_ptr()],
                            None,
                            PCWSTR::null(),
                            PCWSTR::null(),
                            1.0,
                        );
                    }
                    // Without the fonts of the system those of the user still work.
                    if let Ok(system) = factory2.GetSystemFontFallback() {
                        let _ = builder.AddMappings(&system);
                    }
                    format.SetFontFallback(&builder.CreateFontFallback()?)?;
                    format.cast()?
                } else {
                    // Windows 7: IDWriteFactory2 / IDWriteFontFallback do not exist, so name the
                    // primary configured family directly and apply secondary ranges on the layout.
                    let primary = face
                        .families
                        .iter()
                        .find(|f| f.first == 0 && f.last >= 0xffff)
                        .or_else(|| face.families.first())
                        .map(|f| f.name.as_str())
                        .unwrap_or("Microsoft YaHei");
                    if face.families.len() > 1 {
                        extra_families = face.families.clone();
                    }
                    factory.CreateTextFormat(
                        &HSTRING::from(primary),
                        None,
                        DWRITE_FONT_WEIGHT(face.weight),
                        DWRITE_FONT_STYLE(face.style),
                        DWRITE_FONT_STRETCH(face.stretch),
                        key.point as f32 * scale,
                        w!(""),
                    )?
                };
                format.SetWordWrapping(key.wrapping)?;
                if b.vertical {
                    // The reading direction comes first: DirectWrite refuses parallel ones.
                    // Top-to-bottom requires Win7 Platform Update or Win8+; ignore failure on
                    // unpatched Win7 RTM so text still renders.
                    if format.SetReadingDirection(DWRITE_READING_DIRECTION_TOP_TO_BOTTOM).is_ok() {
                        let _ = format.SetFlowDirection(if b.left_to_right {
                            DWRITE_FLOW_DIRECTION_LEFT_TO_RIGHT
                        } else {
                            DWRITE_FLOW_DIRECTION_RIGHT_TO_LEFT
                        });
                    }
                }
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                if b.linespacing != 0 && b.baseline != 0 {
                    let spacing = scale * (b.linespacing as f32 / 100.0);
                    let baseline =
                        if b.vertical { spacing / 2.0 } else { scale * (b.baseline as f32 / 100.0) };
                    format.SetLineSpacing(
                        DWRITE_LINE_SPACING_METHOD_UNIFORM,
                        key.point as f32 * spacing,
                        key.point as f32 * baseline,
                    )?;
                }
                Ok((format, extra_families))
            }
        };
        build().ok()
    }

    /// `GetTextSize`, and at the same time the object that will draw the text.
    fn create_entry(&self, text: &[u16], font: Font) -> Option<Entry> {
        let (id, format) = self.current[font as usize].as_ref()?;
        let factory = self.factory.as_ref()?;
        let b = &self.basis;
        let extra = self
            .formats
            .iter()
            .find(|f| f.id == *id)
            .map(|f| f.extra_families.as_slice())
            .unwrap_or(&[]);
        let make = || -> Result<Entry> {
            unsafe {
                // The limits are not scaled by the DPI here, while the layouts scale them.
                let (max_w, max_h) = (b.max_width as f32, b.max_height as f32);
                let (w, h) = if b.vertical { (0.0, max_h) } else { (max_w, 0.0) };
                let object = factory.CreateTextLayout(text, format, w, h)?;
                if !extra.is_empty() {
                    apply_range_families(&object, text, extra);
                }
                let mut m = DWRITE_TEXT_METRICS::default();
                object.GetMetrics(&mut m)?;
                let mut size = Size {
                    cx: to_px(m.widthIncludingTrailingWhitespace.ceil()),
                    cy: to_px(m.height.ceil()),
                };
                let (w, h) = if b.vertical {
                    (
                        m.widthIncludingTrailingWhitespace,
                        if b.max_height == 0 { m.height } else { max_h },
                    )
                } else {
                    (
                        if b.max_width == 0 { m.widthIncludingTrailingWhitespace } else { max_w },
                        m.height,
                    )
                };
                object.SetMaxWidth(w)?;
                object.SetMaxHeight(h)?;
                let over = object.GetOverhangMetrics()?;
                let extra = |v: f32| if v > 0.0 { to_px(v + 1.0) } else { 0 };
                size.cx += extra(over.left) + extra(over.right);
                size.cy += extra(over.top) + extra(over.bottom);
                object.SetMaxWidth(size.cx as f32)?;
                object.SetMaxHeight(size.cy as f32)?;
                Ok(Entry {
                    format: *id,
                    text: text.into(),
                    object: Some(object),
                    size,
                    lead: if b.vertical { over.top } else { over.left }.max(0.0),
                    fitted: size,
                    inks: Vec::new(),
                    used: self.clock,
                })
            }
        };
        make().ok()
    }

    /// Key of the entry for a text, which is created if need be.
    fn entry(&mut self, text: &[u16], font: Font) -> Option<u64> {
        let id = self.current[font as usize].as_ref()?.0;
        let key = hash(text, id);
        let hit = self.texts.get(&key).is_some_and(|e| e.format == id && *e.text == *text);
        if !hit {
            if self.texts.len() >= MAX_TEXTS {
                self.forget_old();
            }
            let entry = self.create_entry(text, font)?;
            self.texts.insert(key, entry);
        }
        let entry = self.texts.get_mut(&key)?;
        entry.used = self.clock;
        Some(key)
    }

    /// Drops the half that has not been shown for longest.
    fn forget_old(&mut self) {
        let clock = self.clock;
        let age = |e: &Entry| clock.wrapping_sub(e.used);
        let mut ages: Vec<u32> = self.texts.values().map(age).collect();
        let middle = ages.len() / 2;
        if ages.is_empty() {
            return;
        }
        let limit = *ages.select_nth_unstable(middle).1;
        // If the current frame alone fills the cache, this starts it over.
        self.texts.retain(|_, e| age(e) < limit);
        let inks = self.texts.values().flat_map(|e| &e.inks);
        self.ink_bytes = inks.map(|(_, ink)| ink.bytes()).sum();
    }

    /// Marks the beginning of a frame for the bookkeeping of the cache.
    pub fn next_frame(&mut self) {
        self.clock = self.clock.wrapping_add(1);
    }

    /// Back to the state of a new engine, except for the factory.
    pub fn reset(&mut self) {
        self.basis = Basis::default();
        self.formats.clear();
        self.current = Default::default();
        self.texts = HashMap::default();
        self.ink_bytes = 0;
    }

    /// `_TextOut`: the masks of a text for a rectangle the layout reserved for it, relative to
    /// the corner of that rectangle.
    pub fn ink(
        &mut self,
        rc: Rect,
        text: &[u16],
        font: Font,
        mode: AntiAliasMode,
        color: i32,
    ) -> Option<Rc<Ink>> {
        let vertical = self.basis.vertical;
        let size = Size { cx: rc.width().max(0), cy: rc.height().max(0) };
        let key = self.entry(text, font)?;
        let entry = self.texts.get(&key)?;
        if entry.fitted == size {
            let hit = entry.inks.iter().find(|(made_with, ink)| {
                let other = matches!(&**ink, Ink::Picture { color: c, .. } if *c != color);
                *made_with == mode && !other
            });
            if let Some((_, ink)) = hit {
                return Some(ink.clone());
            }
        }
        if entry.object.is_none() {
            // Shown in another box than before, which hardly ever happens.
            let entry = self.create_entry(text, font)?;
            self.texts.insert(key, entry);
        }
        let entry = self.texts.get_mut(&key)?;
        let object = entry.object.take()?;
        if entry.fitted != size {
            unsafe {
                let _ = object.SetMaxWidth(size.cx as f32);
                let _ = object.SetMaxHeight(size.cy as f32);
            }
            entry.fitted = size;
            entry.inks.clear();
        }
        let origin = if vertical { (0.0, entry.lead) } else { (entry.lead, 0.0) };
        let ink = match self.rasterizer.as_ref()?.rasterize(&object, origin, mode) {
            Some(ink) => ink,
            None => {
                let ink = self.color_text.draw(&object, origin, size, mode, color);
                // The next one may be wanted in another colour.
                entry.object = Some(object);
                ink?
            }
        };
        let ink = Rc::new(ink);
        if entry.inks.len() >= 4 {
            entry.inks.remove(0);
        }
        entry.inks.push((mode, ink.clone()));
        self.ink_bytes += ink.bytes();
        if self.ink_bytes > MAX_INK {
            self.forget_old();
        }
        Some(ink)
    }

    /// Opacity by coverage for a text colour. There is no ink without a rasterizer, so the
    /// tables of nothing are never used.
    pub fn gray_table(&mut self, color: i32) -> [u8; 256] {
        self.rasterizer.as_mut().map_or([0; 256], |r| r.gray_table(color))
    }

    pub fn subpixel_tables(&mut self, color: i32) -> [[u8; 256]; 3] {
        self.rasterizer.as_mut().map_or([[0; 256]; 3], |r| r.subpixel_tables(color))
    }

    /// For systems on which DirectWrite cannot measure. Nothing for a font that is switched off.
    fn rough_size(&self, text: &[u16], font: Font) -> Size {
        let b = &self.basis;
        let (point, face) = match font {
            Font::Label => (self.points.label, &b.label_face),
            Font::Comment => (self.points.comment, &b.comment_face),
            Font::Preedit | Font::Text => (self.points.text, &b.face),
        };
        if point <= 0 || face.is_empty() {
            return Size::default();
        }
        let em = to_px(point as f32 * self.font_scale());
        // Letters are about half as wide as ideographs.
        let halves: usize = text.iter().map(|&c| if c < 0x2e80 { 1 } else { 2 }).sum();
        let (along, across) = (to_px(halves as f32 * em as f32 / 2.0), em / 3 * 4);
        if b.vertical { Size { cx: across, cy: along } } else { Size { cx: along, cy: across } }
    }
}

impl Measure for TextEngine {
    fn measure(&mut self, text: &[u16], font: Font) -> Size {
        let key = self.entry(text, font);
        match key.and_then(|k| self.texts.get(&k)) {
            Some(entry) => entry.size,
            None => self.rough_size(text, font),
        }
    }
    fn points(&self) -> Points {
        // The original recovers the points from the pixel size, rounding down on the way.
        let scale = self.font_scale();
        let there_and_back = |p: i32| if p > 0 { (p as f32 * scale / scale) as i32 } else { 0 };
        Points {
            label: there_and_back(self.points.label),
            text: there_and_back(self.points.text),
            comment: there_and_back(self.points.comment),
        }
    }
    fn set_points(&mut self, points: Points) {
        self.select_formats(points);
    }
}

/// On Windows 7 (without IDWriteFontFallback), apply explicit Unicode-range font families
/// directly onto the layout.
fn apply_range_families(layout: &IDWriteTextLayout, text: &[u16], families: &[font::Family]) {
    let mut i = 0;
    while i < text.len() {
        let (cp, step) = if (0xD800..=0xDBFF).contains(&text[i])
            && i + 1 < text.len()
            && (0xDC00..=0xDFFF).contains(&text[i + 1])
        {
            let hi = u32::from(text[i] - 0xD800);
            let lo = u32::from(text[i + 1] - 0xDC00);
            (0x10000 + (hi << 10) + lo, 2)
        } else {
            (u32::from(text[i]), 1)
        };
        if let Some(fam) = families.iter().find(|f| cp >= f.first && cp <= f.last) {
            let start = i;
            let mut end = i + step;
            while end < text.len() {
                let (next_cp, next_step) = if (0xD800..=0xDBFF).contains(&text[end])
                    && end + 1 < text.len()
                    && (0xDC00..=0xDFFF).contains(&text[end + 1])
                {
                    let hi = u32::from(text[end] - 0xD800);
                    let lo = u32::from(text[end + 1] - 0xDC00);
                    (0x10000 + (hi << 10) + lo, 2)
                } else {
                    (u32::from(text[end]), 1)
                };
                let same = families
                    .iter()
                    .find(|f| next_cp >= f.first && next_cp <= f.last)
                    .is_some_and(|f| f.name == fam.name);
                if !same {
                    break;
                }
                end += next_step;
            }
            let range = DWRITE_TEXT_RANGE {
                startPosition: start as u32,
                length: (end - start) as u32,
            };
            let _ = unsafe { layout.SetFontFamilyName(&HSTRING::from(&fam.name), range) };
            i = end;
        } else {
            i += step;
        }
    }
}

/// Text extents are finite and small; whatever is not must not reach the arithmetic.
fn to_px(v: f32) -> i32 {
    (v as i32).clamp(0, 1_000_000)
}

fn hash(text: &[u16], format: u32) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h = u64::from(format).wrapping_mul(K);
    for &c in text {
        h = (h.rotate_left(5) ^ u64::from(c)).wrapping_mul(K);
    }
    h ^ h >> 32
}
