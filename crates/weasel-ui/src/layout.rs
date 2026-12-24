// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Where everything goes: pure functions from style, content and text sizes to rectangles.
//!
//! Port of Layout.cpp, StandardLayout.cpp, VerticalLayout.cpp, HorizontalLayout.cpp,
//! VHorizontalLayout.cpp and FullScreenLayout.cpp. The arithmetic follows the original
//! statement by statement, including the places where it looks lopsided: users have tuned
//! their margins and spacings against it. `tests/against_cpp.rs` runs both side by side.

use crate::geom::{Rect, Size};
use crate::outline;
use weasel_ipc::types::{
    Context, INLINE_PREEDIT_CAPABLE, LayoutAlignType, LayoutType, Status, Text, TextAttributeType,
    TextRange, UIStyle,
};

/// Candidates beyond this many are ignored, as in the original.
pub const MAX_CANDIDATES: usize = 100;

/// Style lengths outside this range are cut off, so that sums over a page cannot overflow.
const MAX_LENGTH: i32 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Font {
    Preedit,
    Text,
    Label,
    Comment,
}

/// Font sizes in points, 0 where a font is switched off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Points {
    pub label: i32,
    pub text: i32,
    pub comment: i32,
}

/// The only thing the layouts need to know about fonts.
pub trait Measure {
    /// Pixel size of `text`, overhanging ink included (`D2D::GetTextSize`).
    fn measure(&mut self, text: &[u16], font: Font) -> Size;
    /// Sizes in use now; the full-screen layouts start their search from here.
    fn points(&self) -> Points;
    /// Switches to other sizes; the preedit font follows the text font.
    fn set_points(&mut self, points: Points);
}

/// Facts about the screen the window will be on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Monitor DPI / 96.
    pub scale: f32,
    /// Edge length of the status icon (`SM_CXICON`).
    pub icon: i32,
    pub work_area: Rect,
}

/// Which corners of a highlight are rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RoundInfo {
    pub top_left: bool,
    pub bottom_left: bool,
    pub top_right: bool,
    pub bottom_right: bool,
    /// The highlight reaches the edge of the window and takes over the window's own corners.
    pub hemispherical: bool,
}
impl Default for RoundInfo {
    fn default() -> Self {
        RoundInfo {
            top_left: true,
            bottom_left: true,
            top_right: true,
            bottom_right: true,
            hemispherical: false,
        }
    }
}
impl RoundInfo {
    /// Order as in the tables of the original: left column first.
    const fn from_table(t: [bool; 4], hemispherical: bool) -> Self {
        RoundInfo {
            top_left: t[0],
            bottom_left: t[1],
            top_right: t[2],
            bottom_right: t[3],
            hemispherical,
        }
    }
    const fn flip(&mut self) {
        self.top_left = !self.top_left;
        self.top_right = !self.top_right;
        self.bottom_left = !self.bottom_left;
        self.bottom_right = !self.bottom_right;
    }
}

/// `(int)(value * scale)`: truncation toward zero, also for negative margins.
pub fn scale_px(value: i32, scale: f32) -> i32 {
    (value.clamp(-MAX_LENGTH, MAX_LENGTH) as f32 * scale) as i32
}

pub const fn is_transparent(color: i32) -> bool {
    color as u32 & 0xff00_0000 == 0
}

macro_rules! scaled {
    ($($f:ident),* $(,)?) => {
        /// The lengths of `UIStyle` in device pixels.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct Scaled { $(pub $f: i32),* }
        impl Scaled {
            pub fn new(style: &UIStyle, scale: f32) -> Self {
                Scaled { $($f: scale_px(style.$f, scale)),* }
            }
        }
    };
}
scaled!(
    min_width, min_height, max_width, max_height, border, margin_x, margin_y, spacing,
    candidate_spacing, hilite_spacing, hilite_padding_x, hilite_padding_y, round_corner,
    round_corner_ex, shadow_radius, shadow_offset_x, shadow_offset_y,
);

/// One candidate: the whole line (without hilite padding) and its three texts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    pub rect: Rect,
    pub label: Rect,
    pub text: Rect,
    pub comment: Rect,
    pub round: RoundInfo,
}

/// Preedit or auxiliary text split around its highlighted range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    pub before: Rect,
    pub hilite: Rect,
    pub after: Rect,
}
impl Parts {
    fn offset(&mut self, dx: i32, dy: i32) {
        self.before.offset(dx, dy);
        self.hilite.offset(dx, dy);
        self.after.offset(dx, dy);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub px: Scaled,
    /// Room around the content for shadow and border.
    pub offset_x: i32,
    pub offset_y: i32,
    /// Margins never get smaller than the hilite padding.
    pub margin_x: i32,
    pub margin_y: i32,
    pub mark_width: i32,
    pub mark_height: i32,
    pub mark_gap: i32,
    /// Size of the window.
    pub size: Size,
    /// The visible panel inside the window, without shadow.
    pub content: Rect,
    pub preedit: Rect,
    pub aux: Rect,
    pub preedit_parts: Parts,
    pub aux_parts: Parts,
    /// Highlighted range of the preedit.
    pub range: TextRange,
    pub text_round: RoundInfo,
    pub status_icon: Rect,
    pub prev_page: Rect,
    pub next_page: Rect,
    pub candidates: Vec<Candidate>,
    pub inline_preedit: bool,
    pub show_icon: bool,
}

pub const fn is_fullscreen(layout: LayoutType) -> bool {
    matches!(
        layout,
        LayoutType::VerticalFullscreen
            | LayoutType::HorizontalFullscreen
            | LayoutType::VerticalTextFullscreen
    )
}

pub const fn is_vertical_text(layout: LayoutType) -> bool {
    matches!(layout, LayoutType::VerticalText | LayoutType::VerticalTextFullscreen)
}

/// The range of the last highlighted attribute, or an empty range. Offsets come from another
/// process, so they are confined to the text here once and for all.
pub fn highlighted_range(text: &Text) -> TextRange {
    let len = text.str.len() as i32;
    let found = text.attributes.iter().rev().find(|a| a.ty == TextAttributeType::Highlighted);
    found.map_or_else(TextRange::default, |a| TextRange {
        start: a.range.start.clamp(0, len),
        end: a.range.end.clamp(0, len),
        cursor: a.range.cursor,
    })
}

/// `swprintf(format, label)` for the one argument the format may use. The original has room
/// for 127 characters.
pub fn format_label(label: &[u16], format: &[u16], out: &mut Vec<u16>) {
    out.clear();
    let ch = |i: usize| format.get(i).copied().and_then(|c| char::from_u32(c as u32));
    let mut used = false;
    let mut i = 0;
    while i < format.len() {
        if ch(i) != Some('%') {
            out.push(format[i]);
            i += 1;
            continue;
        }
        if ch(i + 1) == Some('%') {
            out.push(b'%' as u16);
            i += 2;
            continue;
        }
        let start = i;
        i += 1;
        let mut left = false;
        while let Some(c @ ('-' | '+' | ' ' | '#' | '0')) = ch(i) {
            left |= c == '-';
            i += 1;
        }
        let number = |i: &mut usize| {
            let from = *i;
            let mut n = 0usize;
            while let Some(d) = ch(*i).and_then(|c| c.to_digit(10)) {
                n = (n * 10 + d as usize).min(127);
                *i += 1;
            }
            (*i > from).then_some(n)
        };
        let width = number(&mut i).unwrap_or(0);
        let precision = if ch(i) == Some('.') {
            i += 1;
            Some(number(&mut i).unwrap_or(0))
        } else {
            None
        };
        while let Some('l' | 'h' | 'w') = ch(i) {
            i += 1;
        }
        if let Some('s' | 'S') = ch(i) {
            i += 1;
            // Only one argument is passed; a second %s would print stray memory.
            let arg = if used { &[][..] } else { label };
            used = true;
            let arg = &arg[..precision.unwrap_or(arg.len()).min(arg.len())];
            let pad = width.saturating_sub(arg.len());
            if !left {
                out.extend(std::iter::repeat_n(b' ' as u16, pad));
            }
            out.extend_from_slice(arg);
            if left {
                out.extend(std::iter::repeat_n(b' ' as u16, pad));
            }
        } else {
            // Not something a string can be printed with: show it as written.
            out.extend_from_slice(&format[start..i]);
        }
    }
    out.truncate(127);
}

const PREV: [u16; 1] = [b'<' as u16];
const NEXT: [u16; 1] = [b'>' as u16];
const BAR: [u16; 1] = [b'|' as u16];

/// `(have - need) / 2` style centring and flushing of the three texts of a candidate.
fn align(align: LayoutAlignType, room: i32, size: i32) -> i32 {
    match align {
        LayoutAlignType::Top => 0,
        LayoutAlignType::Center => (room - size) / 2,
        LayoutAlignType::Bottom => room - size,
    }
}

struct Job<'a> {
    style: &'a UIStyle,
    ctx: &'a Context,
    screen: &'a Screen,
    m: &'a mut dyn Measure,
    l: Layout,
    /// Number of candidates laid out.
    n: usize,
    /// Highlighted candidate; the first one when the highlight is out of range.
    id: usize,
    label_on: i32,
    text_on: i32,
    comment_on: i32,
    page_enabled: bool,
    vertical_text: bool,
    /// Highlights are checked against this to decide which corners they take over.
    bg: Rect,
    preedit_size: Size,
    aux_size: Size,
    prev_size: Size,
    next_size: Size,
    label_sizes: Vec<Size>,
    text_sizes: Vec<Size>,
    comment_sizes: Vec<Size>,
    /// Font sizes the full-screen search tried last.
    searched: Points,
}

/// Computes the layout the style asks for.
pub fn compute(
    style: &UIStyle,
    ctx: &Context,
    status: &Status,
    screen: &Screen,
    m: &mut dyn Measure,
) -> Layout {
    let mut job = Job::new(style, ctx, status, screen, m);
    if is_fullscreen(style.layout_type) {
        job.full_screen();
    } else {
        job.measure_all();
        job.plain();
    }
    job.l
}

// The loops of the original walk several lists by one index, and so do these.
#[allow(clippy::needless_range_loop)]
impl<'a> Job<'a> {
    fn new(
        style: &'a UIStyle,
        ctx: &'a Context,
        status: &'a Status,
        screen: &'a Screen,
        m: &'a mut dyn Measure,
    ) -> Self {
        let px = Scaled::new(style, screen.scale);
        let n = ctx.cinfo.candies.len().min(MAX_CANDIDATES);
        let id = usize::try_from(ctx.cinfo.highlighted).ok().filter(|&i| i < n).unwrap_or(0);
        let full = is_fullscreen(style.layout_type);
        let (mut offset_x, mut offset_y) = (0, 0);
        if px.shadow_radius != 0 {
            offset_x = px.shadow_offset_x.abs() + px.shadow_radius * 2;
            offset_y = px.shadow_offset_y.abs() + px.shadow_radius * 2;
            if px.shadow_offset_x != 0 || px.shadow_offset_y != 0 {
                offset_x -= px.shadow_radius / 2;
                offset_y -= px.shadow_radius / 2;
            }
        }
        offset_x += px.border * 2;
        offset_y += px.border * 2;
        let inline_preedit = style.inline_preedit
            && style.client_caps & INLINE_PREEDIT_CAPABLE != 0
            && !matches!(
                style.layout_type,
                LayoutType::VerticalFullscreen | LayoutType::HorizontalFullscreen
            );
        let show_icon = ((status.ascii_mode && !style.inline_preedit)
            || !status.composing
            || !ctx.aux.is_empty())
            && !(full && !ctx.aux.is_empty());
        Job {
            style,
            ctx,
            screen,
            m,
            l: Layout {
                px,
                offset_x,
                offset_y,
                margin_x: px.margin_x.abs().max(px.hilite_padding_x),
                margin_y: px.margin_y.abs().max(px.hilite_padding_y),
                mark_width: 4,
                mark_height: 0,
                mark_gap: 8,
                candidates: vec![Candidate::default(); n],
                inline_preedit,
                show_icon,
                ..Layout::default()
            },
            n,
            id,
            label_on: (style.label_font_point > 0) as i32,
            text_on: (style.font_point > 0) as i32,
            comment_on: (style.comment_font_point > 0) as i32,
            page_enabled: !is_transparent(style.prevpage_color)
                && !is_transparent(style.nextpage_color),
            vertical_text: is_vertical_text(style.layout_type),
            bg: Rect::default(),
            preedit_size: Size::default(),
            aux_size: Size::default(),
            prev_size: Size::default(),
            next_size: Size::default(),
            label_sizes: Vec::with_capacity(n),
            text_sizes: Vec::with_capacity(n),
            comment_sizes: Vec::with_capacity(n),
            searched: Points::default(),
        }
    }

    /// Everything except the full-screen wrapper.
    fn plain(&mut self) {
        match self.style.layout_type {
            LayoutType::Vertical | LayoutType::VerticalFullscreen => self.vertical(),
            LayoutType::Horizontal | LayoutType::HorizontalFullscreen => self.horizontal(),
            LayoutType::VerticalText | LayoutType::VerticalTextFullscreen => {
                if self.style.vertical_text_with_wrap {
                    self.vertical_text_wrapped();
                } else {
                    self.vertical_text();
                }
            }
        }
    }

    // ---- shared pieces (StandardLayout.cpp) -------------------------------------------

    fn measure_split(&mut self, text: &Text) -> Size {
        if text.is_empty() {
            return Size::default();
        }
        let range = highlighted_range(text);
        if range.start >= range.end {
            return self.m.measure(&text.str, Font::Preedit);
        }
        let (start, end) = (range.start as usize, range.end as usize);
        let before = self.m.measure(&text.str[..start], Font::Preedit);
        let hilited = self.m.measure(&text.str[start..end], Font::Preedit);
        let after = self.m.measure(&text.str[end..], Font::Preedit);
        let gap = self.l.px.hilite_spacing;
        let gap_after = |extent: i32| if extent > 0 { gap } else { 0 };
        if self.vertical_text {
            Size {
                cx: before.cx.max(hilited.cx).max(after.cx),
                cy: before.cy + gap_after(before.cy) + hilited.cy + gap_after(hilited.cy) + after.cy,
            }
        } else {
            Size {
                cx: before.cx + gap_after(before.cx) + hilited.cx + gap_after(hilited.cx) + after.cx,
                cy: before.cy.max(hilited.cy).max(after.cy),
            }
        }
    }

    /// `StandardLayout::RecalculateSizes`
    fn measure_all(&mut self) {
        let ctx = self.ctx;
        self.preedit_size = self.measure_split(&ctx.preedit);
        self.l.range = highlighted_range(&ctx.preedit);
        self.aux_size = self.measure_split(&ctx.aux);
        self.prev_size = self.m.measure(&PREV, Font::Preedit);
        self.next_size = self.m.measure(&NEXT, Font::Preedit);
        self.label_sizes.clear();
        self.text_sizes.clear();
        self.comment_sizes.clear();
        let mut label = Vec::new();
        for i in 0..self.n {
            let text_of = |list: &'a [Text]| list.get(i).map_or(&[][..], |t| &t.str[..]);
            let mut size = Size::default();
            if self.label_on != 0 {
                format_label(text_of(&ctx.cinfo.labels), &self.style.label_text_format, &mut label);
                size = self.m.measure(&label, Font::Label);
            }
            self.label_sizes.push(size);
            size = Size::default();
            if self.text_on != 0 {
                size = self.m.measure(text_of(&ctx.cinfo.candies), Font::Text);
            }
            self.text_sizes.push(size);
            size = Size::default();
            if self.comment_on != 0 {
                size = self.m.measure(text_of(&ctx.cinfo.comments), Font::Comment);
            }
            self.comment_sizes.push(size);
        }
    }

    fn has_preedit(&self) -> bool {
        !self.l.inline_preedit && !self.ctx.preedit.is_empty()
    }

    /// The comment takes part in the layout: there is one and its color can be seen.
    fn comment_visible(&self, i: usize) -> bool {
        let color = if i == self.id {
            self.style.hilited_comment_text_color
        } else {
            self.style.comment_text_color
        };
        self.comment_on != 0
            && !is_transparent(color)
            && self.ctx.cinfo.comments.get(i).is_some_and(|c| !c.is_empty())
    }

    fn mark_glyph_size(&mut self) -> Size {
        let style = self.style;
        let text = if style.mark_text.is_empty() { &BAR[..] } else { &style.mark_text[..] };
        self.m.measure(text, Font::Text)
    }

    /// The bar is a seventh of the glyph height; line spacing must not make it thicker.
    fn bar_thickness(&self, extent: i32) -> i32 {
        let mut t = extent / 7;
        if self.style.linespacing != 0 && self.style.baseline != 0 {
            t = (t as f32 / (self.style.linespacing as f32 / 100.0)) as i32;
        }
        t.max(6)
    }

    /// Room for the highlight mark in front of a candidate.
    fn mark_metrics(&mut self) -> i32 {
        if is_transparent(self.style.hilited_mark_color) || self.n == 0 {
            self.l.mark_width = 0;
            self.l.mark_height = 0;
            self.l.mark_gap = 0;
            return 0;
        }
        let size = self.mark_glyph_size();
        self.l.mark_width = size.cx;
        self.l.mark_height = size.cy;
        let bar = self.style.mark_text.is_empty();
        if bar && self.vertical_text {
            self.l.mark_height = self.bar_thickness(self.l.mark_width);
        } else if bar {
            self.l.mark_width = self.bar_thickness(self.l.mark_height);
        }
        let extent = if self.vertical_text { self.l.mark_height } else { self.l.mark_width };
        self.l.mark_gap = if bar { extent } else { extent + self.l.px.hilite_spacing };
        self.l.mark_gap
    }

    /// Width and height of the pair of page arrows.
    fn page_indicator(&mut self) -> (i32, i32) {
        if !self.page_enabled {
            return (0, 0);
        }
        let (prev, next) = if self.l.inline_preedit {
            (Size::default(), Size::default())
        } else {
            (self.prev_size, self.next_size)
        };
        let px = &self.l.px;
        if self.vertical_text {
            (
                prev.cx.max(next.cx),
                prev.cy + next.cy + px.hilite_spacing + px.hilite_padding_y * 2,
            )
        } else {
            (
                prev.cx + next.cx + px.hilite_spacing + px.hilite_padding_x * 2,
                prev.cy.max(next.cy),
            )
        }
    }

    fn status_icon_offset(&self, extent: i32) -> i32 {
        if self.l.show_icon && self.screen.icon >= extent {
            (self.screen.icon - extent) / 2
        } else {
            0
        }
    }

    /// Places the preedit or auxiliary text and advances `width` / `height` past it.
    fn inline_rect(
        &self,
        size: Size,
        is_preedit: bool,
        (pgw, pgh): (i32, i32),
        base: i32,
        width: &mut i32,
        height: &mut i32,
    ) -> Rect {
        let l = &self.l;
        if self.vertical_text {
            let szx = if is_preedit { size.cx.max(pgw) } else { size.cx };
            let szy = if is_preedit { pgh } else { size.cy };
            let x = self.status_icon_offset(szx);
            let rect = Rect::at(*width + x, base, size);
            *width += size.cx + x * 2 + l.px.spacing;
            *height = (*height).max(l.offset_y + l.margin_y + size.cy + szy);
            if l.show_icon && is_preedit {
                *height += self.screen.icon;
            }
            rect
        } else {
            let szx = if is_preedit { pgw } else { 0 };
            let szy = if is_preedit { size.cy.max(pgh) } else { size.cy };
            let y = self.status_icon_offset(szy);
            let rect = Rect::at(base, *height + y, size);
            *height += size.cy + 2 * y + l.px.spacing;
            *width = (*width).max(l.margin_x * 2 + size.cx + szx);
            if l.show_icon && is_preedit {
                *width += self.screen.icon;
            }
            rect
        }
    }

    /// Status icon: centred on the preedit or auxiliary text and pushed to the far edge, or
    /// alone in the window when there is no text.
    fn place_status_icon(&mut self, width: &mut i32, height: &mut i32) {
        let icon = self.screen.icon;
        let l = &mut self.l;
        if l.show_icon {
            let text = if !l.preedit.is_null() { l.preedit } else { l.aux };
            if self.vertical_text {
                let (mut top, mut middle) = (0, 0);
                if !text.is_null() {
                    top = text.bottom + l.px.spacing;
                    middle = (text.left + text.right) / 2;
                }
                if top != 0 && middle != 0 {
                    let bottom_alignment = *height - l.margin_y - icon;
                    if top > bottom_alignment {
                        *height = top + icon + l.margin_y;
                    } else {
                        top = bottom_alignment;
                    }
                    l.status_icon = Rect::new(
                        middle - icon / 2 + 1,
                        top,
                        middle + icon / 2 + 1,
                        top + icon + 1,
                    );
                } else {
                    l.status_icon = Rect::new(0, 0, icon, icon).moved(l.offset_x, l.offset_y);
                    *width = icon;
                    *height =
                        if self.style.vertical_text_with_wrap { l.offset_y } else { 0 } + icon;
                }
            } else {
                let (mut left, mut middle) = (0, 0);
                if !text.is_null() {
                    left = text.right + l.px.spacing;
                    middle = (text.top + text.bottom) / 2;
                }
                if left != 0 && middle != 0 {
                    let right_alignment = *width - l.margin_x - icon;
                    if left > right_alignment {
                        *width = left + icon + l.margin_x;
                    } else {
                        left = right_alignment;
                    }
                    l.status_icon = Rect::new(
                        left,
                        middle - icon / 2 + 1,
                        left + icon,
                        middle + icon / 2 + 1,
                    );
                } else {
                    l.status_icon = Rect::new(0, 0, icon, icon).moved(l.offset_x, l.offset_y);
                    *width = icon;
                    *height = icon;
                }
            }
        }
        if is_fullscreen(self.style.layout_type) {
            l.status_icon.offset(-l.px.border, -l.px.border);
        }
    }

    /// Splits a laid-out text into the parts before, in and after its highlighted range.
    fn split_rects(&mut self, base: Rect, text: &Text) -> Parts {
        let mut parts = Parts::default();
        if base.left >= base.right || base.top >= base.bottom || text.is_empty() {
            return parts;
        }
        let range = highlighted_range(text);
        if range.start >= range.end {
            return parts;
        }
        let (start, end) = (range.start as usize, range.end as usize);
        let gap = self.l.px.hilite_spacing;
        let vertical_text = self.vertical_text;
        let (mut x, mut y) = (base.left, base.top);
        let mut place = |size: Size| {
            if size.cx <= 0 || size.cy <= 0 {
                return Rect::default();
            }
            if vertical_text {
                let r = Rect::new(base.left, y, base.right, y + size.cy);
                y += size.cy + gap;
                r
            } else {
                let r = Rect::new(x, base.top, x + size.cx, base.bottom);
                x += size.cx + gap;
                r
            }
        };
        if start > 0 {
            parts.before = place(self.m.measure(&text.str[..start], Font::Preedit));
        }
        parts.hilite = place(self.m.measure(&text.str[start..end], Font::Preedit));
        if end < text.str.len() {
            parts.after = place(self.m.measure(&text.str[end..], Font::Preedit));
        }
        parts
    }

    fn split_texts(&mut self) {
        let ctx = self.ctx;
        self.l.preedit_parts = self.split_rects(self.l.preedit, &ctx.preedit);
        self.l.aux_parts = self.split_rects(self.l.aux, &ctx.aux);
    }

    /// Page arrows of the layouts whose lines run from left to right.
    fn place_page_arrows(&mut self, pgw: i32) {
        if !(self.page_enabled && self.n > 0 && !self.style.inline_preedit) {
            return;
        }
        let l = &mut self.l;
        let x = l.size.cx - l.offset_x - l.margin_x + l.px.hilite_padding_x - pgw;
        let y = (l.preedit.top + l.preedit.bottom) / 2 - self.prev_size.cy / 2;
        l.prev_page = Rect::at(x, y, self.prev_size);
        l.next_page = Rect::at(l.prev_page.right + l.px.hilite_spacing, y, self.next_size);
        if l.show_icon {
            l.prev_page.offset(-self.screen.icon, 0);
            l.next_page.offset(-self.screen.icon, 0);
        }
    }

    /// Page arrows of the vertical-text layouts, one below the other.
    fn place_page_arrows_vertical(&mut self, pgh: i32) {
        if !(self.page_enabled && self.n > 0 && !self.style.inline_preedit) {
            return;
        }
        let l = &mut self.l;
        let y = l.size.cy - l.offset_y - l.margin_y + l.px.hilite_padding_y - pgh;
        let x = (l.preedit.left + l.preedit.right) / 2 - self.prev_size.cx / 2;
        l.prev_page = Rect::at(x, y, self.prev_size);
        l.next_page = Rect::at(x, l.prev_page.bottom + l.px.hilite_spacing, self.next_size);
        if l.show_icon {
            l.prev_page.offset(0, -self.screen.icon);
            l.next_page.offset(0, -self.screen.icon);
        }
    }

    /// The highlight `rc` touches the window edge or pokes out of its rounded corners.
    fn over_window(&self, rc: Rect) -> bool {
        let px = &self.l.px;
        let d = px.round_corner as f32 * 0.414_213_56;
        let bg = self.bg;
        let (left, top) = (rc.left as f32 + d, rc.top as f32 + d);
        let (right, bottom) = (rc.right as f32 - d, rc.bottom as f32 - d);
        let r = px.round_corner_ex as f32;
        [(left, top), (left, bottom), (right, bottom), (right, top)]
            .iter()
            .any(|&(x, y)| !outline::contains(bg, r, x, y))
            || rc.left <= bg.left
            || rc.right >= bg.right
            || rc.top <= bg.top
            || rc.bottom >= bg.bottom
    }

    fn padded(&self, rc: Rect) -> Rect {
        rc.inflated(self.l.px.hilite_padding_x, self.l.px.hilite_padding_y)
    }

    /// Decides which corners of the highlights are round (`_PrepareRoundInfo`).
    fn round_corners(&mut self) {
        let shape = match self.style.layout_type {
            LayoutType::Vertical | LayoutType::VerticalFullscreen => 0,
            LayoutType::Horizontal | LayoutType::HorizontalFullscreen => 1,
            LayoutType::VerticalText | LayoutType::VerticalTextFullscreen => 2,
        };
        let inline = self.style.inline_preedit;
        let mirrored = self.style.vertical_text_left_to_right
            && self.style.layout_type == LayoutType::VerticalText;
        let n = self.n;
        let mut text_hemi = false;
        if !inline {
            text_hemi = self.over_window(self.padded(self.l.preedit));
            let table = if !text_hemi {
                [true; 4]
            } else if shape == 2 {
                [n == 0, false, true, false]
            } else {
                [true, n == 0, false, false]
            };
            let mut round = RoundInfo::from_table(table, text_hemi);
            if mirrored {
                std::mem::swap(&mut round.top_left, &mut round.top_right);
            }
            self.l.text_round = round;
        }
        if n == 0 {
            return;
        }
        if !text_hemi && !self.over_window(self.padded(self.l.candidates[0].rect)) {
            return;
        }
        const T: bool = true;
        const F: bool = false;
        // [layout][inline preedit][first, middle, last, only]
        const ROUND: [[[[bool; 4]; 4]; 2]; 3] = [
            [
                [[F, F, F, F], [F, F, F, F], [F, T, F, T], [F, T, F, T]],
                [[T, F, T, F], [F, F, F, F], [F, T, F, T], [T, T, T, T]],
            ],
            [
                [[F, T, F, F], [F, F, F, F], [F, F, F, T], [F, T, F, T]],
                [[T, T, F, F], [F, F, F, F], [F, F, T, T], [T, T, T, T]],
            ],
            [
                [[F, F, F, F], [F, F, F, F], [T, T, F, F], [F, F, T, T]],
                [[F, F, T, T], [F, F, F, F], [T, T, F, F], [T, T, T, T]],
            ],
        ];
        for i in 0..n {
            let kind = if n == 1 {
                3
            } else if i == 0 {
                0
            } else if i == n - 1 {
                2
            } else {
                1
            };
            let hemi = self.over_window(self.padded(self.l.candidates[i].rect));
            self.l.candidates[i].round =
                RoundInfo::from_table(ROUND[shape][inline as usize][kind], hemi);
        }
        if mirrored && n > 1 {
            self.l.candidates[n - 1].round.flip();
            if inline {
                self.l.candidates[0].round.flip();
            }
        }
    }

    // ---- VerticalLayout.cpp -----------------------------------------------------------

    /// Top and bottom of a candidate line: the extent of its non-empty texts.
    fn line_extent(c: &Candidate) -> (i32, i32) {
        let (mut top, mut bottom) = (c.text.top, c.text.bottom);
        if c.label.height() > 0 {
            top = top.min(c.label.top);
            bottom = c.label.bottom.max(c.text.bottom);
        }
        if c.comment.height() > 0 {
            top = top.min(c.comment.top);
            bottom = bottom.max(c.comment.bottom);
        }
        (top, bottom)
    }

    fn vertical(&mut self) {
        let (n, label_on, text_on) = (self.n, self.label_on, self.text_on);
        let (offx, offy) = (self.l.offset_x, self.l.offset_y);
        let (mx, my) = (self.l.margin_x, self.l.margin_y);
        let px = self.l.px;
        let space = px.hilite_spacing;
        let (mut width, mut height) = (0, my);

        let base_offset = self.mark_metrics();
        let page = self.page_indicator();

        if self.has_preedit() {
            let r = self.inline_rect(self.preedit_size, true, page, mx, &mut width, &mut height);
            self.l.preedit = r.moved(offx, offy);
        }
        if !self.ctx.aux.is_empty() {
            let r = self.inline_rect(self.aux_size, false, page, mx, &mut width, &mut height);
            self.l.aux = r.moved(offx, offy);
        }

        // Comments start in one column, right of the widest candidate that has a comment.
        let mut comment_shift = 0;
        let mut max_candidate_width = 0;
        let mut max_comment_width = 0;
        for i in 0..n {
            if i > 0 {
                height += px.candidate_spacing;
            }
            let mut w = mx + base_offset;
            let mut h = 0;
            let mut c = Candidate::default();

            let size = self.label_sizes[i];
            c.label = Rect::at(w, height, size).moved(offx, offy);
            let label_width = (size.cx + space) * label_on;
            w += label_width;
            h = size.cy.max(h);

            let size = self.text_sizes[i];
            c.text = Rect::at(w, height, size).moved(offx, offy);
            w += size.cx * text_on;
            h = size.cy.max(h);
            max_candidate_width =
                max_candidate_width.max(base_offset + label_width + size.cx * text_on);

            if self.comment_visible(i) {
                w += space;
                comment_shift = comment_shift.max(w);
                let size = self.comment_sizes[i];
                c.comment = Rect::at(0, height, size).moved(offx, offy);
                w += size.cx;
                h = size.cy.max(h);
                max_comment_width = max_comment_width.max(size.cx);
            }
            let align_type = self.style.align_type;
            c.label.offset(0, align(align_type, h, c.label.height()));
            c.text.offset(0, align(align_type, h, c.text.height()));
            c.comment.offset(0, align(align_type, h, c.comment.height()));
            self.l.candidates[i] = c;
            width = width.max(w);
            height += h;
        }
        width = width.max(max_candidate_width.max(comment_shift + max_comment_width) + 2 * mx);

        for c in &mut self.l.candidates {
            // The extent is taken before the comment moves sideways, which cannot change it.
            let (top, bottom) = Self::line_extent(c);
            c.comment.offset(mx + comment_shift, 0);
            c.rect = Rect::new(mx + offx, top, width - mx + offx, bottom);
        }

        // Preedit and auxiliary text left a gap for candidates that never came.
        if n == 0 && (self.has_preedit() || !self.ctx.aux.is_empty()) {
            height -= px.spacing;
        }
        height += my;
        if n > 0 {
            width = width.max(px.min_width);
            height = height.max(px.min_height);
        }
        self.place_status_icon(&mut width, &mut height);
        for c in &mut self.l.candidates {
            let right = c.rect.right.max(c.rect.left - mx + width - mx);
            c.comment.offset(right - c.rect.right, 0);
            c.rect.right = right;
        }
        self.l.size = Size { cx: width + offx * 2, cy: height + offy * 2 };
        self.place_page_arrows(page.0);
        self.split_texts();

        if self.style.vertical_right_to_left {
            for c in &mut self.l.candidates {
                c.label.offset(c.rect.right - c.label.right, 0);
                c.text.offset(c.label.left - px.spacing - c.text.right, 0);
                c.comment.offset(c.rect.left - c.comment.left, 0);
            }
        }
        self.finish_background();
        self.round_corners();
    }

    /// The panel proper, and the slightly smaller area highlights are compared with.
    fn finish_background(&mut self) {
        let l = &mut self.l;
        let whole = Rect::new(0, 0, l.size.cx, l.size.cy);
        self.bg = whole.inflated(-(l.offset_x + 1), -(l.offset_y + 1));
        l.content = whole.inflated(-l.offset_x, -l.offset_y);
    }

    // ---- HorizontalLayout.cpp ---------------------------------------------------------

    fn horizontal(&mut self) {
        let (n, id) = (self.n, self.id);
        let (offx, offy) = (self.l.offset_x, self.l.offset_y);
        let (mx, my) = (self.l.margin_x, self.l.margin_y);
        let px = self.l.px;
        let left_edge = offx + mx;
        let (mut width, mut height) = (left_edge, offy + my);

        let base_offset = self.mark_metrics();
        let page = self.page_indicator();

        if self.has_preedit() {
            self.l.preedit =
                self.inline_rect(self.preedit_size, true, page, left_edge, &mut width, &mut height);
        }
        if !self.ctx.aux.is_empty() {
            self.l.aux =
                self.inline_rect(self.aux_size, false, page, left_edge, &mut width, &mut height);
        }

        let mut row = 0;
        let mut row_of = vec![0usize; n];
        if n > 0 {
            let mut max_right = 0;
            let mut row_height = vec![0; n];
            let mut row_top = vec![0; n];
            let mut w = left_edge;
            for i in 0..n {
                if i > 0 {
                    w += px.candidate_spacing;
                }
                if i == id {
                    w += base_offset;
                }
                let mut c = Candidate::default();
                let label = self.label_sizes[i];
                c.label = Rect::at(w, height, label);
                w += label.cx + px.hilite_spacing;
                let text = self.text_sizes[i];
                c.text = Rect::at(w, height, text);
                w += text.cx;
                let mut extent = label.cx + text.cx + px.hilite_spacing;
                if self.comment_visible(i) {
                    let comment = self.comment_sizes[i];
                    w += px.hilite_spacing;
                    c.comment = Rect::at(w, height, comment);
                    w += comment.cx;
                    extent += comment.cx + px.hilite_spacing;
                } else {
                    // Marks the right end of the candidate below.
                    c.comment = Rect::new(w, height, w, height + text.cy);
                }
                let base_left = c.label.left - if i == id { base_offset } else { 0 };
                if i > 0
                    && px.max_width > 0
                    && base_left > left_edge
                    && c.comment.right - offx + mx > px.max_width
                {
                    // Too wide: this candidate opens the next row.
                    max_right = max_right.max(self.l.candidates[i - 1].comment.right);
                    w = left_edge + if i == id { base_offset } else { 0 };
                    let dx = w - c.label.left;
                    let dy = row_height[row] + px.candidate_spacing;
                    c.label.offset(dx, dy);
                    c.text.offset(dx, dy);
                    c.comment.offset(dx, dy);
                    max_right = max_right.max(c.comment.right);
                    row_top[row] = height;
                    height += dy;
                    w += extent;
                    row += 1;
                } else {
                    max_right = max_right.max(w);
                }
                row_top[row] = height;
                row_height[row] = c
                    .label
                    .height()
                    .max(c.text.height())
                    .max(c.comment.height())
                    .max(row_height[row]);
                row_of[i] = row;
                self.l.candidates[i] = c;
            }
            for (i, c) in self.l.candidates.iter_mut().enumerate() {
                let base_left = c.label.left - if i == id { base_offset } else { 0 };
                let (top, h) = (row_top[row_of[i]], row_height[row_of[i]]);
                c.rect = Rect::new(base_left, top, c.comment.right, top + h);
                let align_type = self.style.align_type;
                c.label.offset(0, align(align_type, h, c.label.height()));
                c.text.offset(0, align(align_type, h, c.text.height()));
                c.comment.offset(0, align(align_type, h, c.comment.height()));
            }
            height = row_top[row] + row_height[row] - offy;
            width = width.max(max_right);
        } else {
            if self.has_preedit() || !self.ctx.aux.is_empty() {
                height -= px.spacing;
            }
            height -= offy;
            width += px.hilite_spacing + px.border;
        }

        width += mx;
        height += my;
        if n > 0 {
            width = width.max(px.min_width);
            height = height.max(px.min_height);
        }
        // The last candidate of every row reaches to the right margin.
        for i in 0..n {
            if i == n - 1 || row_of[i] < row_of[i + 1] {
                self.l.candidates[i].rect.right = width - mx;
            }
        }
        self.place_status_icon(&mut width, &mut height);
        self.l.size = Size { cx: width + offx, cy: height + 2 * offy };
        self.finish_background();
        self.place_page_arrows(page.0);

        self.round_corners();
        if row > 0 {
            let inline = self.style.inline_preedit;
            let c = &mut self.l.candidates;
            c[0].round.bottom_left = !c[0].round.hemispherical;
            c[n - 1].round.top_right = !c[n - 1].round.hemispherical;
            for i in 1..n {
                // First candidate of a row other than the first one.
                if c[i].round.hemispherical && row_of[i - 1] + 1 == row_of[i] {
                    if row_of[i] == row {
                        c[i].round.bottom_left = true;
                    }
                    let first_row = row_of[i - 1] == 0;
                    c[i - 1].round.top_right =
                        (first_row && inline) || !c[i - 1].round.hemispherical;
                }
            }
        }
        self.split_texts();
    }

    // ---- VHorizontalLayout.cpp --------------------------------------------------------

    /// How far the texts of a column move sideways. Columns run from right to left unless
    /// `vertical_text_left_to_right` is set, which turns "top" and "bottom" around.
    fn column_shift(&self, room: i32, size: i32) -> i32 {
        let ltr = self.style.vertical_text_left_to_right;
        match self.style.align_type {
            LayoutAlignType::Center => (room - size) / 2,
            LayoutAlignType::Bottom if ltr => room - size,
            LayoutAlignType::Top if !ltr => room - size,
            _ => 0,
        }
    }

    fn vertical_text(&mut self) {
        let (n, label_on, text_on) = (self.n, self.label_on, self.text_on);
        let (offx, offy) = (self.l.offset_x, self.l.offset_y);
        let (mx, my) = (self.l.margin_x, self.l.margin_y);
        let px = self.l.px;
        let (mut height, mut width) = (offy, offx + mx);
        let top_edge = offy + my;

        let base_offset = self.mark_metrics();
        let page = self.page_indicator();

        if self.has_preedit() {
            self.l.preedit =
                self.inline_rect(self.preedit_size, true, page, top_edge, &mut width, &mut height);
        }
        if !self.ctx.aux.is_empty() {
            self.l.aux =
                self.inline_rect(self.aux_size, false, page, top_edge, &mut width, &mut height);
        }

        let mut w = width;
        let mut column_width = vec![0; n];
        let mut max_comment_height = 0;
        let mut max_content_bottom = 0;
        for i in 0..n {
            let mut h = top_edge + base_offset;
            let mut c = Candidate::default();
            let label = self.label_sizes[i];
            c.label = Rect::at(w, h, label);
            h += label.cy * label_on;
            max_content_bottom = max_content_bottom.max(h);
            h += px.hilite_spacing * label_on;
            let text = self.text_sizes[i];
            c.text = Rect::at(w, h, text);
            h += text.cy * text_on;
            max_content_bottom = max_content_bottom.max(h);
            let mut wid = label.cx.max(text.cx).max(0);
            if self.comment_visible(i) {
                let comment = self.comment_sizes[i];
                c.comment = Rect::at(w, 0, comment);
                wid = wid.max(comment.cx);
            } else {
                c.comment = Rect::new(w, 0, w, 0);
            }
            column_width[i] = wid;
            max_comment_height = max_comment_height.max(c.comment.height());
            w += wid + px.candidate_spacing;
            self.l.candidates[i] = c;
        }
        if n > 0 {
            w -= px.candidate_spacing;
        }
        width = width.max(w) + mx;

        if n > 0 {
            for i in 0..n {
                let mut c = self.l.candidates[i];
                let room = column_width[i];
                c.label.offset(self.column_shift(room, c.label.width()), 0);
                c.text.offset(self.column_shift(room, c.text.width()), 0);
                c.comment.offset(
                    self.column_shift(room, c.comment.width()),
                    max_content_bottom + px.hilite_spacing,
                );
                c.rect = Rect::new(
                    c.label.left.min(c.text.left).min(c.comment.left),
                    c.label.top - base_offset,
                    c.label.right.max(c.text.right).max(c.comment.right),
                    c.comment.top + max_comment_height,
                );
                self.l.candidates[i] = c;
            }
            let first = self.l.candidates[0].rect;
            height = height.max(offy + first.height() + my);
            if first.top - my + height > first.bottom {
                for c in &mut self.l.candidates {
                    c.rect.bottom = first.top - offy - my + height;
                }
            }
            if !self.style.vertical_text_left_to_right {
                let base_left = if self.has_preedit() {
                    self.l.preedit.left
                } else if !self.ctx.aux.is_empty() {
                    self.l.aux.left
                } else {
                    self.l.candidates[0].rect.left
                };
                let mut next_left = base_left;
                for c in self.l.candidates.iter_mut().rev() {
                    let dx = next_left - c.rect.left;
                    c.rect.offset(dx, 0);
                    c.label.offset(dx, 0);
                    c.text.offset(dx, 0);
                    c.comment.offset(dx, 0);
                    next_left = c.rect.right + px.candidate_spacing;
                }
                self.texts_to_the_right();
            }
        } else {
            width -= px.spacing;
        }

        height += my;
        if n > 0 {
            width = width.max(px.min_width);
            height = height.max(px.min_height);
        }
        self.place_status_icon(&mut width, &mut height);
        for c in &mut self.l.candidates {
            let bottom = c.rect.bottom.max(height - my);
            c.comment.offset(0, bottom - c.comment.bottom);
            c.rect.bottom = bottom;
        }
        self.l.size = Size { cx: width + offx, cy: height + offy };
        self.place_page_arrows_vertical(page.1);
        self.finish_background();
        self.split_texts();
        self.round_corners();
    }

    /// With right-to-left columns the preedit and auxiliary text sit right of the first
    /// candidate.
    fn texts_to_the_right(&mut self) {
        let Some(first) = self.l.candidates.first() else { return };
        let x = first.rect.right + self.l.px.spacing;
        if self.has_preedit() {
            self.l.preedit.offset(x - self.l.preedit.left, 0);
        }
        if !self.ctx.aux.is_empty() {
            self.l.aux.offset(x - self.l.aux.left, 0);
        }
    }

    fn vertical_text_wrapped(&mut self) {
        let (n, id) = (self.n, self.id);
        let (label_on, text_on, comment_on) = (self.label_on, self.text_on, self.comment_on);
        let (offx, offy) = (self.l.offset_x, self.l.offset_y);
        let (mx, my) = (self.l.margin_x, self.l.margin_y);
        let px = self.l.px;
        let icon = self.screen.icon;
        let show_icon = self.l.show_icon;
        let (mut height, mut width) = (offy, offx + mx);
        let top_edge = offy + my;

        let marked = !is_transparent(self.style.hilited_mark_color);
        if marked && n > 0 {
            self.mark_metrics();
        }
        let base_offset = if marked { self.l.mark_gap } else { 0 };

        // Unlike the other layouts this one reserves room for the arrows even when the
        // preedit is inline.
        let (pgw, pgh) = if self.page_enabled {
            (
                self.prev_size.cx.max(self.next_size.cx),
                self.prev_size.cy
                    + self.next_size.cy
                    + px.hilite_spacing
                    + px.hilite_padding_y * 2,
            )
        } else {
            (0, 0)
        };

        if self.has_preedit() {
            let size = self.preedit_size;
            let x = self.status_icon_offset(size.cx.max(pgw));
            self.l.preedit = Rect::at(width + x, top_edge, size);
            width += size.cx + x * 2 + px.spacing;
            height = height.max(top_edge + size.cy + pgh);
            if show_icon {
                height += icon;
            }
        }
        if !self.ctx.aux.is_empty() {
            let size = self.aux_size;
            let x = self.status_icon_offset(size.cx);
            self.l.aux = Rect::at(width + x, top_edge, size);
            width += size.cx + x * 2 + px.spacing;
            height = height.max(top_edge + size.cy);
        }

        let mut col = 0;
        let mut col_of = vec![0usize; n];
        if n > 0 {
            let mut max_bottom = 0;
            let mut col_width = vec![0; n];
            let mut col_left = vec![0; n];
            let mut h = top_edge;
            for i in 0..n {
                if i > 0 {
                    h += px.candidate_spacing;
                }
                if i == id {
                    h += base_offset;
                }
                let mut c = Candidate::default();
                let label = self.label_sizes[i];
                c.label = Rect::new(width, h, width + label.cx, h + label.cy * label_on);
                h += label.cy * label_on + px.hilite_spacing;
                let text = self.text_sizes[i];
                c.text = Rect::new(width, h, width + text.cx, h + text.cy * text_on);
                h += text.cy * text_on;
                let mut extent =
                    label.cy * label_on + (text.cy + px.hilite_spacing) * text_on;
                if self.comment_visible(i) {
                    let comment = self.comment_sizes[i];
                    h += px.hilite_spacing;
                    c.comment = Rect::at(width, h, comment);
                    h += comment.cy;
                    extent += (comment.cy + px.hilite_spacing) * comment_on;
                } else {
                    c.comment = Rect::new(width, h, width + text.cx, h);
                }
                let base_top = c.label.top - if i == id { base_offset } else { 0 };
                if i > 0
                    && px.max_height > 0
                    && base_top > top_edge
                    && c.comment.bottom - offy + my > px.max_height
                {
                    max_bottom = max_bottom.max(self.l.candidates[i - 1].comment.bottom);
                    h = top_edge + if i == id { base_offset } else { 0 };
                    let dy = h - c.label.top;
                    let dx = col_width[col] + px.candidate_spacing;
                    c.label.offset(dx, dy);
                    c.text.offset(dx, dy);
                    c.comment.offset(dx, dy);
                    max_bottom = max_bottom.max(c.comment.bottom);
                    col_left[col] = width;
                    width += dx;
                    h += extent;
                    col += 1;
                } else {
                    max_bottom = max_bottom.max(h);
                }
                col_left[col] = width;
                col_width[col] = c
                    .label
                    .width()
                    .max(c.text.width())
                    .max(c.comment.width())
                    .max(col_width[col]);
                col_of[i] = col;
                self.l.candidates[i] = c;
            }

            for i in 0..n {
                let mut c = self.l.candidates[i];
                let base_top = c.label.top - if i == id { base_offset } else { 0 };
                let (left, room) = (col_left[col_of[i]], col_width[col_of[i]]);
                c.rect = Rect::new(left, base_top, left + room, c.comment.bottom);
                c.label.offset(self.column_shift(room, c.label.width()), 0);
                c.text.offset(self.column_shift(room, c.text.width()), 0);
                c.comment.offset(self.column_shift(room, c.comment.width()), 0);
                // The last candidate of every column reaches to the bottom margin.
                if i == n - 1 || col_of[i] < col_of[i + 1] {
                    c.rect.bottom = height.max(max_bottom);
                }
                self.l.candidates[i] = c;
            }
            width = col_left[col] + col_width[col] - offx;
            height = height.max(max_bottom);
        } else {
            width -= px.spacing + offx;
        }

        if !self.style.vertical_text_left_to_right && n > 0 {
            let base_left = if self.has_preedit() {
                self.l.preedit.left
            } else if !self.ctx.aux.is_empty() {
                self.l.aux.left
            } else {
                self.l.candidates[0].rect.left
            };
            // Columns are lined up from the last one, which becomes the leftmost.
            let mut shift = vec![0; col + 1];
            let mut next_left = base_left;
            for k in (0..=col).rev() {
                let first = col_of.iter().position(|&c| c == k).unwrap_or(0);
                let rect = self.l.candidates[first].rect;
                shift[k] = next_left - rect.left;
                next_left = rect.right + shift[k] + px.candidate_spacing;
            }
            for (i, c) in self.l.candidates.iter_mut().enumerate() {
                let dx = shift[col_of[i]];
                c.rect.offset(dx, 0);
                c.label.offset(dx, 0);
                c.text.offset(dx, 0);
                c.comment.offset(dx, 0);
            }
            self.texts_to_the_right();
        }

        width += mx;
        height += my;
        if n > 0 {
            width = width.max(px.min_width);
            height = height.max(px.min_height);
        }
        self.place_status_icon(&mut width, &mut height);
        self.l.size = Size { cx: width + 2 * offx, cy: height + offy };
        self.finish_background();
        self.place_page_arrows_vertical(pgh);

        self.round_corners();
        self.round_wrapped_columns(col, &col_of);
        self.split_texts();
    }

    /// Corner rounding of the wrapped vertical-text layout: only the outermost columns touch
    /// the corners of the window.
    fn round_wrapped_columns(&mut self, col: usize, col_of: &[usize]) {
        let n = self.n;
        let Some(first) = self.l.candidates.first() else { return };
        let hemi = first.round.hemispherical;
        let inline = self.style.inline_preedit;
        // Everything below is written for left-to-right columns; mirrored otherwise.
        let mirror = !self.style.vertical_text_left_to_right;
        for i in 0..n {
            let mut r = self.l.candidates[i].round;
            r.hemispherical = hemi;
            if hemi {
                if mirror {
                    std::mem::swap(&mut r.top_left, &mut r.top_right);
                    std::mem::swap(&mut r.bottom_left, &mut r.bottom_right);
                }
                if col_of[i] == col {
                    r.top_right = false;
                    r.bottom_right = false;
                }
                if col_of[i] == 0 {
                    r.top_left = false;
                    r.bottom_left = false;
                }
                if i == 0 {
                    r.top_left = inline;
                    if col == 0 {
                        r.top_right = true;
                    }
                }
                if i == n - 1 {
                    r.bottom_right = true;
                    if col == 0 {
                        r.bottom_left = inline;
                    }
                }
                if col_of[i] == col && col > 0 && i > 0 && col_of[i - 1] == col - 1 {
                    r.top_right = true;
                }
                if col_of[i] == 0 && col > 0 && i + 1 < n && col_of[i + 1] == 1 {
                    r.bottom_left = inline;
                }
                if mirror {
                    std::mem::swap(&mut r.top_left, &mut r.top_right);
                    std::mem::swap(&mut r.bottom_left, &mut r.bottom_right);
                }
            }
            self.l.candidates[i].round = r;
        }
    }

    // ---- FullScreenLayout.cpp ---------------------------------------------------------

    fn full_screen(&mut self) {
        let work = self.screen.work_area;
        if self.ctx.is_empty() {
            let (mut width, mut height) = (0, 0);
            self.place_status_icon(&mut width, &mut height);
            self.l.size = Size { cx: self.l.status_icon.right, cy: self.l.status_icon.bottom };
            return;
        }
        let blank = self.l.clone();
        let mut step = 32;
        // The limit is for content that never fits, or never fills the screen; the original
        // hangs there.
        for _ in 0..200 {
            self.l = blank.clone();
            self.measure_all();
            self.plain();
            if !self.adjust_font_size(work, &mut step) {
                break;
            }
        }

        let l = &mut self.l;
        let dx = (work.width() - l.size.cx) / 2;
        let dy = (work.height() - l.size.cy) / 2;
        l.preedit.offset(dx, dy);
        l.aux.offset(dx, dy);
        if self.style.layout_type == LayoutType::VerticalTextFullscreen
            && !self.ctx.aux.is_empty()
        {
            // Only the text as a whole is centred, its highlighted parts are not.
            let aux_center_x = (l.aux.left + l.aux.right) / 2;
            let aux_center_y = (l.aux.top + l.aux.bottom) / 2;
            l.aux.offset(work.width() / 2 - aux_center_x, work.height() / 2 - aux_center_y);
        }
        l.prev_page.offset(dx, dy);
        l.next_page.offset(dx, dy);
        for c in &mut l.candidates {
            c.rect.offset(dx, dy);
            c.label.offset(dx, dy);
            c.text.offset(dx, dy);
            c.comment.offset(dx, dy);
            // Corners are only ever prepared for the inner layout and not taken over.
            c.round = RoundInfo::default();
        }
        l.text_round = RoundInfo::default();
        if !l.status_icon.is_null() {
            l.status_icon.offset(dx, dy);
        }
        l.preedit_parts.offset(dx, dy);
        l.aux_parts.offset(dx, dy);
        l.size = Size { cx: work.width(), cy: work.height() };
        l.content =
            Rect::new(0, 0, work.width(), work.height()).inflated(-l.offset_x, -l.offset_y);
    }

    /// One step of the search for the largest font that still fits; false when done.
    fn adjust_font_size(&mut self, work: Rect, step: &mut i32) -> bool {
        if *step == 0 {
            return false;
        }
        let points = self.m.points();
        let before = *step;
        let room_x = work.width() - self.l.offset_x * 2;
        let room_y = work.height() - self.l.offset_y * 2;
        let size = self.l.size;
        if size.cx > room_x || size.cy > room_y {
            if *step > 0 {
                *step = -(*step >> 1);
            }
        } else if size.cx <= room_x * 31 / 32 && size.cy <= room_y * 31 / 32 {
            if *step < 0 {
                *step = -*step >> 1;
            }
        } else {
            return false;
        }
        let step = *step;
        // 2000 points fill any screen; content without visible text would grow for ever.
        let moved = |p: i32| (p + step).clamp(1, 2000);
        let next = Points {
            label: moved(points.label),
            text: moved(points.text),
            comment: moved(points.comment),
        };
        // The same sizes and the same step again: this would go on for ever.
        let stuck = next == self.searched && step == before;
        self.searched = next;
        self.m.set_points(next);
        !stuck
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weasel_ipc::types::{TextAttribute, w};

    /// Letters half as wide as high. An empty text has the height of its line, as with
    /// DirectWrite, and a font that is switched off has no size at all.
    struct Letters {
        points: Points,
        measured: usize,
    }
    impl Letters {
        fn new(style: &UIStyle) -> Self {
            let points = Points {
                label: style.label_font_point,
                text: style.font_point,
                comment: style.comment_font_point,
            };
            Letters { points, measured: 0 }
        }
    }
    impl Measure for Letters {
        fn measure(&mut self, text: &[u16], font: Font) -> Size {
            self.measured += 1;
            let p = match font {
                Font::Label => self.points.label,
                Font::Comment => self.points.comment,
                Font::Preedit | Font::Text => self.points.text,
            };
            Size { cx: p / 2 * text.len() as i32, cy: p }
        }
        fn points(&self) -> Points {
            self.points
        }
        fn set_points(&mut self, points: Points) {
            self.points = points;
        }
    }

    fn style(layout: LayoutType) -> UIStyle {
        UIStyle {
            layout_type: layout,
            align_type: LayoutAlignType::Center,
            font_face: w("a"),
            label_font_face: w("a"),
            comment_font_face: w("a"),
            font_point: 20,
            label_font_point: 16,
            comment_font_point: 12,
            label_text_format: w("%s."),
            margin_x: 12,
            margin_y: 10,
            spacing: 8,
            candidate_spacing: 6,
            hilite_spacing: 4,
            hilite_padding_x: 5,
            hilite_padding_y: 3,
            border: 2,
            round_corner: 4,
            round_corner_ex: 6,
            comment_text_color: -1,
            hilited_comment_text_color: -1,
            ..UIStyle::default()
        }
    }

    /// Two candidates, the second one with a comment.
    fn content() -> Context {
        let mut ctx = Context { preedit: Text::new(w("ni hao")), ..Context::default() };
        ctx.cinfo.candies = vec![Text::new(w("你好")), Text::new(w("泥"))];
        ctx.cinfo.comments = vec![Text::new(w("")), Text::new(w("abc"))];
        ctx.cinfo.labels = vec![Text::new(w("1")), Text::new(w("2"))];
        ctx
    }

    fn composing() -> Status {
        Status { composing: true, ..Status::default() }
    }

    const SCREEN: Screen =
        Screen { scale: 1.0, icon: 32, work_area: Rect::new(0, 0, 1920, 1040) };

    fn lay_out(style: &UIStyle, ctx: &Context, status: &Status, screen: &Screen) -> Layout {
        compute(style, ctx, status, screen, &mut Letters::new(style))
    }

    const fn rc(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect::new(left, top, right, bottom)
    }

    // The numbers in the following tests were worked out by hand from the C++ code.

    #[test]
    fn vertical() {
        let l = lay_out(&style(LayoutType::Vertical), &content(), &composing(), &SCREEN);
        assert_eq!((l.offset_x, l.offset_y), (4, 4));
        assert_eq!(l.size, Size { cx: 96, cy: 102 });
        assert_eq!(l.content, rc(4, 4, 92, 98));
        assert_eq!(l.preedit, rc(16, 14, 76, 34));
        let [a, b] = l.candidates[..] else { panic!("two candidates") };
        assert_eq!((a.rect, a.label, a.text), (rc(16, 42, 80, 62), rc(16, 44, 32, 60), rc(36, 42, 56, 62)));
        assert_eq!((b.rect, b.label, b.text), (rc(16, 68, 80, 88), rc(16, 70, 32, 86), rc(36, 68, 46, 88)));
        assert_eq!(b.comment, rc(62, 72, 80, 84));
        assert_eq!((a.round, l.text_round), (RoundInfo::default(), RoundInfo::default()));
        assert!(!l.show_icon);
    }

    #[test]
    fn horizontal() {
        let mut s = style(LayoutType::Horizontal);
        let l = lay_out(&s, &content(), &composing(), &SCREEN);
        assert_eq!((l.size, l.content), (Size { cx: 130, cy: 76 }, rc(4, 4, 126, 72)));
        assert_eq!(l.preedit, rc(16, 14, 76, 34));
        let [a, b] = l.candidates[..] else { panic!("two candidates") };
        assert_eq!((a.rect, a.label, a.text), (rc(16, 42, 56, 62), rc(16, 44, 32, 60), rc(36, 42, 56, 62)));
        assert_eq!((b.rect, b.label, b.text), (rc(62, 42, 114, 62), rc(62, 44, 78, 60), rc(82, 42, 92, 62)));
        assert_eq!(b.comment, rc(96, 46, 114, 58));

        // Too narrow for both: the second candidate opens a new row.
        s.max_width = 100;
        let l = lay_out(&s, &content(), &composing(), &SCREEN);
        assert_eq!(l.size, Size { cx: 100, cy: 102 });
        let [a, b] = l.candidates[..] else { panic!("two candidates") };
        assert_eq!((a.rect, b.rect), (rc(16, 42, 84, 62), rc(16, 68, 84, 88)));
        assert_eq!((b.label, b.text), (rc(16, 70, 32, 86), rc(36, 68, 46, 88)));
        assert_eq!(b.comment, rc(50, 72, 68, 84));
    }

    #[test]
    fn minimum_size_stretches_the_lines() {
        let mut s = style(LayoutType::Vertical);
        (s.min_width, s.min_height) = (200, 150);
        let l = lay_out(&s, &content(), &composing(), &SCREEN);
        assert_eq!(l.size, Size { cx: 208, cy: 158 });
        // Highlights and comments follow the right margin.
        assert_eq!(l.candidates[1].rect, rc(16, 68, 192, 88));
        assert_eq!(l.candidates[1].comment.right, 192);
        // Without candidates the minimum does not count.
        let ctx = Context { preedit: Text::new(w("ni hao")), ..Context::default() };
        let l = lay_out(&s, &ctx, &composing(), &SCREEN);
        assert_eq!(l.size, Size { cx: 92, cy: 48 });
    }

    #[test]
    fn a_shadow_makes_room_for_itself() {
        let mut s = style(LayoutType::Vertical);
        s.shadow_radius = 4;
        let plain = lay_out(&s, &content(), &composing(), &SCREEN);
        assert_eq!((plain.offset_x, plain.offset_y), (12, 12));
        (s.shadow_offset_x, s.shadow_offset_y, s.border) = (3, -2, 2);
        let screen = Screen { scale: 1.5, ..SCREEN };
        let l = lay_out(&s, &content(), &composing(), &screen);
        assert_eq!((l.px.shadow_radius, l.px.shadow_offset_x, l.px.shadow_offset_y), (6, 4, -3));
        assert_eq!((l.offset_x, l.offset_y), (4 + 12 - 3 + 6, 3 + 12 - 3 + 6));
    }

    #[test]
    fn an_icon_alone_and_an_icon_beside_text() {
        let s = style(LayoutType::Vertical);
        let idle = Status::default();
        let l = lay_out(&s, &Context::default(), &idle, &SCREEN);
        assert_eq!((l.show_icon, l.size), (true, Size { cx: 40, cy: 40 }));
        assert_eq!(l.status_icon, rc(4, 4, 36, 36));
        // A tip: the icon is higher than the text, which moves to its middle. The offset of 4
        // counts twice on the right, as in the original.
        let ctx = Context { aux: Text::new(w("tip")), ..Context::default() };
        let l = lay_out(&s, &ctx, &idle, &SCREEN);
        assert_eq!(l.aux, rc(16, 20, 46, 40));
        assert_eq!(l.status_icon, rc(54, 15, 86, 47));
        assert_eq!(l.size, Size { cx: 106, cy: 60 });
    }

    #[test]
    fn page_arrows_share_the_preedit_line() {
        let mut s = style(LayoutType::Vertical);
        (s.prevpage_color, s.nextpage_color) = (-1, -1);
        s.min_width = 200;
        let l = lay_out(&s, &content(), &composing(), &SCREEN);
        // 10 + 10 wide, 4 apart, up to the edge of the highlights.
        assert_eq!((l.prev_page, l.next_page), (rc(163, 14, 173, 34), rc(177, 14, 187, 34)));
    }

    #[test]
    fn marked_text_is_split() {
        let s = style(LayoutType::Vertical);
        let mut ctx = content();
        ctx.preedit = Text::new(w("ab cde f"));
        ctx.preedit.attributes.push(TextAttribute {
            ty: TextAttributeType::Highlighted,
            range: TextRange { start: 3, end: 6, cursor: 6 },
        });
        let l = lay_out(&s, &ctx, &composing(), &SCREEN);
        // Three parts with a gap of 4 between them.
        assert_eq!(l.preedit, rc(16, 14, 16 + 80 + 8, 34));
        let p = l.preedit_parts;
        assert_eq!((p.before, p.hilite, p.after), (rc(16, 14, 46, 34), rc(50, 14, 80, 34), rc(84, 14, 104, 34)));
        // Ranges from another process may be nonsense.
        ctx.preedit.attributes[0].range = TextRange { start: -5, end: 99, cursor: 0 };
        assert_eq!(highlighted_range(&ctx.preedit), TextRange { start: 0, end: 8, cursor: 0 });
        ctx.preedit.attributes[0].range = TextRange { start: 7, end: 2, cursor: 0 };
        let l = lay_out(&s, &ctx, &composing(), &SCREEN);
        assert_eq!((l.preedit.width(), l.preedit_parts), (80, Parts::default()));
    }

    #[test]
    fn columns_of_vertical_text_run_to_the_left() {
        let mut s = style(LayoutType::VerticalText);
        // Upright letters: the measurer knows nothing of columns, so only the order matters.
        let l = lay_out(&s, &content(), &composing(), &SCREEN);
        assert!(l.candidates[0].rect.left > l.candidates[1].rect.right);
        assert!(l.preedit.left >= l.candidates[0].rect.right);
        s.vertical_text_left_to_right = true;
        let l = lay_out(&s, &content(), &composing(), &SCREEN);
        assert!(l.candidates[0].rect.right < l.candidates[1].rect.left);
        assert!(l.preedit.right <= l.candidates[0].rect.left);
    }

    #[test]
    fn full_screen_fills_the_screen_and_comes_to_an_end() {
        for layout in [
            LayoutType::VerticalFullscreen,
            LayoutType::HorizontalFullscreen,
            LayoutType::VerticalTextFullscreen,
        ] {
            let mut s = style(layout);
            let mut m = Letters::new(&s);
            let l = compute(&s, &content(), &composing(), &SCREEN, &mut m);
            assert_eq!(l.size, Size { cx: 1920, cy: 1040 }, "{layout:?}");
            assert!(m.points.text > 20, "{layout:?}: the letters grow to {}", m.points.text);
            // Content that cannot fit: the original searches for ever.
            let mut ctx = content();
            ctx.cinfo.candies = vec![Text::new(w(&"很长".repeat(400))); 60];
            ctx.cinfo.comments = vec![Text::default(); 60];
            ctx.cinfo.labels = vec![Text::new(w("1")); 60];
            for work_area in [rc(0, 0, 300, 200), rc(0, 0, 1, 1), Rect::default()] {
                let screen = Screen { work_area, scale: 2.5, ..SCREEN };
                let mut m = Letters::new(&s);
                compute(&s, &ctx, &composing(), &screen, &mut m);
                assert!(m.measured < 100_000, "{layout:?}: {} texts measured", m.measured);
            }
            s.label_font_point = 0;
            s.comment_font_point = 0;
            lay_out(&s, &ctx, &composing(), &SCREEN);
        }
    }

    #[test]
    fn nonsense_is_survived() {
        let mut s = style(LayoutType::Vertical);
        for huge in [i32::MAX, i32::MIN] {
            (s.margin_x, s.margin_y, s.spacing, s.candidate_spacing) = (huge, huge, huge, huge);
            (s.hilite_spacing, s.hilite_padding_x, s.hilite_padding_y) = (huge, huge, huge);
            (s.min_width, s.max_width, s.min_height, s.max_height) = (huge, huge, huge, huge);
            (s.border, s.shadow_radius, s.shadow_offset_x) = (huge, huge, huge);
            (s.round_corner, s.round_corner_ex) = (huge, huge);
            let mut ctx = content();
            // Fewer labels and comments than candidates, and a highlight out of range.
            ctx.cinfo.labels.clear();
            ctx.cinfo.comments.truncate(1);
            for highlighted in [i32::MIN, -1, 1, 2, i32::MAX] {
                ctx.cinfo.highlighted = highlighted;
                for layout in 0..6 {
                    s.layout_type = LayoutType::from(layout);
                    for wrap in [false, true] {
                        s.vertical_text_with_wrap = wrap;
                        lay_out(&s, &ctx, &composing(), &SCREEN);
                        lay_out(&s, &Context::default(), &Status::default(), &SCREEN);
                    }
                }
            }
        }
    }

    #[test]
    fn labels_are_formatted_like_printf() {
        let format = |format: &str, label: &str| {
            let mut out = Vec::new();
            format_label(&w(label), &w(format), &mut out);
            String::from_utf16(&out).expect("text")
        };
        assert_eq!(format("%s.", "1"), "1.");
        assert_eq!(format("%%%s%%", "1"), "%1%");
        assert_eq!(format("[%3s|%-3s]", "1"), "[  1|   ]");
        assert_eq!(format("%.1s", "12"), "1");
        assert_eq!(format("%ls", "12"), "12");
        assert_eq!(format("%d and 100%", "1"), "%d and 100%");
        assert_eq!(format("", "1"), "");
        assert_eq!(format("%999999999999s", "1").len(), 127);
    }
}
