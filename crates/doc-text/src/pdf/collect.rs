// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Turns the drawing instructions of one page into the glyphs that stand on it.
//!
//! A PDF has no words, only glyphs put at places; what a person reads is the
//! order of those places. So each glyph is kept with where it starts and how
//! large it is, and the ordering is left to `layout`.
use hayro_font::UNITS_PER_EM;
use hayro_interpret::font::{Glyph as PdfGlyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::object::Dict;
use hayro_interpret::hayro_syntax::page::Page;
use hayro_interpret::kurbo::BezPath;
use hayro_interpret::util::{RectExt, TransformExt};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, RenderContent, SoftMask,
};
use std::collections::HashSet;

/// What a page holds before its lines are made.
#[derive(Default)]
pub struct RawPage {
    pub glyphs: Vec<Glyph>,
    pub height: f32,
    /// Glyphs the font could not map to Unicode. If they are most of the
    /// page, its text is garbage rather than words.
    pub unmapped: u32,
    /// The largest single picture on the page, as a share of the page area.
    pub picture_share: f32,
}

/// One shown glyph. Positions are in a top-left origin, y growing downwards,
/// the space a viewer draws in, so a line is a nearly constant `y`.
#[derive(Clone)]
pub struct Glyph {
    pub text: Text,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    /// How far the next glyph stands, in page units. Real widths keep the
    /// letters of a word together and the words apart.
    pub advance: f32,
    pub vertical: bool,
    /// Where the glyph was drawn in the content stream. Most producers write
    /// the text in reading order, which is the best guide when the page has
    /// no clear columns.
    pub sequence: u32,
}

/// Almost every glyph is one character; keeping the rare longer string out of
/// line avoids an allocation for each of the millions of glyphs of a book.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Text {
    Char(char),
    Str(Box<str>),
}

impl Text {
    pub fn chars(&self) -> TextChars<'_> {
        match self {
            Text::Char(c) => TextChars::One(Some(*c)),
            Text::Str(s) => TextChars::Many(s.chars()),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Text::Char(_) => false,
            Text::Str(s) => s.is_empty(),
        }
    }

    /// One character, for the many decisions that only need the common case.
    pub fn first(&self) -> Option<char> {
        match self {
            Text::Char(c) => Some(*c),
            Text::Str(s) => s.chars().next(),
        }
    }

    pub fn last(&self) -> Option<char> {
        match self {
            Text::Char(c) => Some(*c),
            Text::Str(s) => s.chars().next_back(),
        }
    }
}

pub enum TextChars<'a> {
    One(Option<char>),
    Many(std::str::Chars<'a>),
}

impl Iterator for TextChars<'_> {
    type Item = char;
    fn next(&mut self) -> Option<char> {
        match self {
            TextChars::One(c) => c.take(),
            TextChars::Many(it) => it.next(),
        }
    }
}

impl From<BfString> for Text {
    fn from(s: BfString) -> Self {
        match s {
            BfString::Char(c) => Text::Char(c),
            BfString::String(s) => {
                // The same character can arrive as a string or as a char
                // depending on how the font maps it; one form keeps the
                // duplicate check honest and saves an allocation.
                let mut chars = s.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Text::Char(c),
                    _ => Text::Str(s.into_boxed_str()),
                }
            }
        }
    }
}

/// A marked-content frame. Running heads are often marked `Artifact`, and
/// `ActualText` replaces the glyphs of a ligature or a symbol.
struct Frame {
    artifact: bool,
    actual: Option<Actual>,
}

struct Actual {
    text: String,
    at: Option<(f32, f32, f32, bool)>,
}

struct Collector {
    glyphs: Vec<Glyph>,
    frames: Vec<Frame>,
    artifacts: u32,
    unmapped: u32,
    /// Signatures of the runs already taken. Word draws a fake bold by
    /// showing the same text twice at the same place, sometimes as two runs
    /// with a whole line between them, so the duplicate is recognised by
    /// where and what it is, not by standing next to its twin.
    runs: HashSet<u64>,
    sequence: u32,
    width: f32,
    height: f32,
    picture_share: f32,
}

impl Collector {
    fn new(width: f32, height: f32) -> Self {
        Self {
            glyphs: Vec::new(),
            frames: Vec::new(),
            artifacts: 0,
            unmapped: 0,
            runs: HashSet::new(),
            sequence: 0,
            width,
            height,
            picture_share: 0.0,
        }
    }

    fn artifact(&self) -> bool {
        self.artifacts > 0
    }

    fn actual_mut(&mut self) -> Option<&mut Actual> {
        self.frames.iter_mut().rev().find_map(|f| f.actual.as_mut())
    }
}

/// A value that is equal for two runs showing the same characters at the same
/// places. A hash collision would only drop a run of text, so the positions
/// are rounded to an eighth of a point and the character codes are used; the
/// chance is negligible and comparing whole runs would cost more.
fn signature_mix(mut h: u64, value: u64) -> u64 {
    h ^= value;
    h = h.wrapping_mul(0x100_0000_01b3);
    h.rotate_left(27)
}

impl<'a> Device<'a> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}

    fn push_clip_path(&mut self, _: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        if self.artifact() {
            return;
        }
        let horizontal = matches!(
            run.writing_mode(),
            hayro_interpret::hayro_cmap::WritingMode::Horizontal
        );
        let vertical = !horizontal;
        let mut signature = signature_mix(0x9E37_79B9_7F4A_7C15, run.glyphs().len() as u64);
        signature = signature_mix(signature, horizontal as u64);

        // The glyphs wait here until the whole run is known not to be the
        // second copy of a fake bold; then they are kept and numbered.
        let mut pending: Vec<Glyph> = Vec::with_capacity(run.glyphs().len());
        let mut unmapped = 0_u32;
        let mut actual = None;
        let mut sequence = self.sequence;
        for glyph in run.glyphs() {
            let transform = props.transform * glyph.transform();
            let c = transform.as_coeffs();
            signature = signature_mix(signature, (c[4] * 8.0).round() as i64 as u64);
            signature = signature_mix(signature, (c[5] * 8.0).round() as i64 as u64);
            signature = signature_mix(signature, (c[0].abs() * 100.0).round() as u64);
            signature = signature_mix(signature, glyph.char_code() as u64);

            // The glyph transform already contains one em; its scale times
            // the units of the font is the size a reader sees.
            let scale =
                ((c[0] * c[0] + c[1] * c[1]).sqrt()).max((c[2] * c[2] + c[3] * c[3]).sqrt());
            let size = (scale * UNITS_PER_EM as f64) as f32;
            let size = if size.is_finite() && size > 0.1 {
                size
            } else {
                1.0
            };
            let x = c[4] as f32;
            let y = c[5] as f32;
            if !x.is_finite() || !y.is_finite() {
                continue;
            }

            if self.actual_mut().is_some() {
                if actual.is_none() {
                    actual = Some((x, y, size, vertical));
                }
                continue;
            }

            let Some(unicode) = glyph.as_unicode() else {
                unmapped = unmapped.saturating_add(1);
                continue;
            };
            let text = Text::from(unicode);
            if text.is_empty() {
                continue;
            }
            let advance = match &**glyph {
                PdfGlyph::Outline(outline) => outline.advance_width(),
                PdfGlyph::Type3(type3) => type3.advance_width(),
            }
            .map(|em| (em as f64 * scale) as f32)
            .filter(|a| a.is_finite() && *a > 0.0)
            .unwrap_or(0.0);
            sequence = sequence.saturating_add(1);
            pending.push(Glyph {
                text,
                x,
                y,
                size,
                advance,
                vertical,
                sequence,
            });
        }

        if !self.runs.insert(signature) {
            return;
        }
        self.unmapped = self.unmapped.saturating_add(unmapped);
        self.sequence = sequence;
        self.glyphs.extend(pending);
        if let Some((x, y, size, vertical)) = actual
            && let Some(frame) = self.actual_mut()
            && frame.at.is_none()
        {
            frame.at = Some((x, y, size, vertical));
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        if self.artifact() {
            return;
        }
        // The interpreter has divided the page by the image's pixel count; a
        // pixel is one unit of the transform, so the pixels give the area.
        let c = props.transform.as_coeffs();
        let unit = (c[0] * c[3] - c[1] * c[2]).abs();
        let pixels = image.width() as f64 * image.height() as f64;
        let area = unit * pixels;
        let page = (self.width as f64 * self.height as f64).max(1.0);
        let share = (area / page).min(4.0) as f32;
        if share > self.picture_share {
            self.picture_share = share;
        }
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}

    fn begin_marked_content(&mut self, tag: &[u8], properties: Option<&Dict<'_>>) {
        let artifact = tag == b"Artifact";
        let actual = if !artifact && !self.artifact() {
            properties
                .and_then(|d| {
                    d.get::<hayro_interpret::hayro_syntax::object::String<'_>>(b"ActualText")
                })
                .map(|s| Actual {
                    text: decode_text_string(s.as_bytes()),
                    at: None,
                })
        } else {
            None
        };
        if artifact {
            self.artifacts = self.artifacts.saturating_add(1);
        }
        self.frames.push(Frame { artifact, actual });
    }

    fn end_marked_content(&mut self) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        if frame.artifact {
            self.artifacts = self.artifacts.saturating_sub(1);
        }
        if let Some(actual) = frame.actual
            && !actual.text.is_empty()
            && let Some((x, y, size, vertical)) = actual.at
        {
            self.sequence = self.sequence.saturating_add(1);
            self.glyphs.push(Glyph {
                text: Text::Str(actual.text.into_boxed_str()),
                x,
                y,
                size,
                advance: 0.0,
                vertical,
                sequence: self.sequence,
            });
        }
    }
}

/// A PDF text string is UTF-16BE when it starts with a byte order mark, and
/// PDFDocEncoding (close enough to Latin-1 for the few symbols used here)
/// otherwise.
fn decode_text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest
            .chunks_exact(2)
            .map(|p| u16::from_be_bytes([p[0], p[1]]));
        char::decode_utf16(units).filter_map(Result::ok).collect()
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units = rest
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]));
        char::decode_utf16(units).filter_map(Result::ok).collect()
    } else {
        bytes.iter().map(|&b| b as char).collect()
    }
}

/// Reads one page. Never fails: a page that cannot be interpreted is empty,
/// which the caller counts as a picture if it has one.
pub fn page<'a>(page: &Page<'a>, cache: &InterpreterCache<'a>) -> RawPage {
    let crop = page.intersected_crop_box();
    let width = (crop.x1 - crop.x0).abs() as f32;
    let height = (crop.y1 - crop.y0).abs() as f32;
    let mut collector = Collector::new(width, height);
    let settings = InterpreterSettings {
        render_content: RenderContent::PAGE,
        ..Default::default()
    };
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        crop.to_kurbo(),
        cache,
        page.xref(),
        settings,
    );
    hayro_interpret::interpret_page(page, &mut context, &mut collector);
    RawPage {
        glyphs: collector.glyphs,
        height,
        unmapped: collector.unmapped,
        picture_share: collector.picture_share,
    }
}
