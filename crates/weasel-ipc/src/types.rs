// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Port of weasel's `include/WeaselIPCData.h`. All strings are UTF-16 because both
//! consumers (TSF ranges and DirectWrite) take UTF-16; the server converts once.

pub type WString = Vec<u16>;

pub fn w(s: &str) -> WString {
    s.encode_utf16().collect()
}
pub fn from_w(s: &[u16]) -> String {
    String::from_utf16_lossy(s)
}

/// Offsets are in UTF-16 code units. `cursor == -1` means "no cursor".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRange {
    pub start: i32,
    pub end: i32,
    pub cursor: i32,
}
impl Default for TextRange {
    fn default() -> Self {
        TextRange { start: 0, end: 0, cursor: -1 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum TextAttributeType {
    #[default]
    None = 0,
    Highlighted = 1,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextAttribute {
    pub range: TextRange,
    pub ty: TextAttributeType,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub str: WString,
    pub attributes: Vec<TextAttribute>,
}
impl Text {
    pub fn new(s: WString) -> Self {
        Text { str: s, attributes: Vec::new() }
    }
    pub fn clear(&mut self) {
        self.str.clear();
        self.attributes.clear();
    }
    pub fn is_empty(&self) -> bool {
        self.str.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CandidateInfo {
    pub current_page: i32,
    pub is_last_page: bool,
    pub total_pages: i32,
    pub highlighted: i32,
    pub candies: Vec<Text>,
    pub comments: Vec<Text>,
    pub labels: Vec<Text>,
}
impl CandidateInfo {
    pub fn clear(&mut self) {
        *self = Default::default();
    }
    pub fn is_empty(&self) -> bool {
        self.candies.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub preedit: Text,
    pub aux: Text,
    pub cinfo: CandidateInfo,
}
impl Context {
    pub fn clear(&mut self) {
        *self = Default::default();
    }
    pub fn is_empty(&self) -> bool {
        self.preedit.is_empty() && self.aux.is_empty() && self.cinfo.is_empty()
    }
}

/// Which icon a state tip shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum IconType {
    #[default]
    Schema = 0,
    FullShape = 1,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub schema_name: WString,
    pub schema_id: WString,
    pub ascii_mode: bool,
    pub composing: bool,
    /// Maintenance mode: input is suspended while deploying.
    pub disabled: bool,
    pub full_shape: bool,
    pub ty: IconType,
}
impl Status {
    pub fn reset(&mut self) {
        *self = Default::default();
    }
}

macro_rules! int_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $n:literal),+ $(,)? } default $d:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(i32)]
        pub enum $name { $($v = $n),+ }
        impl Default for $name { fn default() -> Self { $name::$d } }
        impl From<i32> for $name {
            fn from(v: i32) -> Self { match v { $($n => $name::$v,)+ _ => $name::$d } }
        }
    };
}
int_enum!(AntiAliasMode { Default = 0, ClearType = 1, Grayscale = 2, Aliased = 3, ForceDword = -1 } default Default);
int_enum!(PreeditType { Composition = 0, Preview = 1, PreviewAll = 2 } default Composition);
int_enum!(HoverType { None = 0, SemiHilite = 1, Hilite = 2 } default None);
int_enum!(LayoutType {
    Vertical = 0, Horizontal = 1, VerticalText = 2, VerticalFullscreen = 3,
    HorizontalFullscreen = 4, VerticalTextFullscreen = 5,
} default Vertical);
int_enum!(LayoutAlignType { Bottom = 0, Center = 1, Top = 2 } default Bottom);

pub const INLINE_PREEDIT_CAPABLE: i32 = 1;

/// One macro lists every field once, so the struct, the codec and the equality test
/// can never drift apart.
macro_rules! ui_style {
    (
        strings { $($s:ident),* $(,)? }
        bools { $($b:ident),* $(,)? }
        enums { $($e:ident : $et:ident),* $(,)? }
        ints { $($i:ident),* $(,)? }
    ) => {
        /// Port of `weasel::UIStyle`. Colors are 0xAABBGGRR, as in the original.
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct UIStyle {
            $(pub $s: WString,)*
            $(pub $b: bool,)*
            $(pub $e: $et,)*
            $(pub $i: i32,)*
        }
        impl UIStyle {
            fn zeroed() -> Self {
                UIStyle { $($s: Vec::new(),)* $($b: false,)* $($e: Default::default(),)* $($i: 0,)* }
            }
            pub fn encode(&self, w: &mut crate::codec::Writer) {
                $(w.str(&self.$s);)*
                $(w.bool(self.$b);)*
                $(w.i32(self.$e as i32);)*
                $(w.i32(self.$i);)*
            }
            pub fn decode(r: &mut crate::codec::Reader) -> Option<Self> {
                Some(UIStyle {
                    $($s: r.str()?,)*
                    $($b: r.bool()?,)*
                    $($e: r.i32()?.into(),)*
                    $($i: r.i32()?,)*
                })
            }
        }
    };
}
ui_style! {
    strings {
        font_face, label_font_face, comment_font_face,
        current_zhung_icon, current_ascii_icon, current_half_icon, current_full_icon,
        label_text_format, mark_text,
    }
    bools {
        inline_preedit, display_tray_icon, ascii_tip_follow_cursor, paging_on_scroll,
        enhanced_position, click_to_capture, vertical_text_left_to_right, vertical_text_with_wrap,
        vertical_right_to_left, vertical_auto_reverse,
    }
    enums {
        hover_type: HoverType, antialias_mode: AntiAliasMode, preedit_type: PreeditType,
        layout_type: LayoutType, align_type: LayoutAlignType,
    }
    ints {
        font_point, label_font_point, comment_font_point, candidate_abbreviate_length,
        min_width, max_width, min_height, max_height, border, margin_x, margin_y, spacing,
        candidate_spacing, hilite_spacing, hilite_padding_x, hilite_padding_y, round_corner,
        round_corner_ex, shadow_radius, shadow_offset_x, shadow_offset_y,
        text_color, candidate_text_color, candidate_back_color, candidate_shadow_color,
        candidate_border_color, label_text_color, comment_text_color, back_color, shadow_color,
        border_color, hilited_text_color, hilited_back_color, hilited_shadow_color,
        hilited_candidate_text_color, hilited_candidate_back_color, hilited_candidate_shadow_color,
        hilited_candidate_border_color, hilited_label_text_color, hilited_comment_text_color,
        hilited_mark_color, prevpage_color, nextpage_color,
        client_caps, baseline, linespacing,
    }
}
impl Default for UIStyle {
    fn default() -> Self {
        // Non-zero defaults of the C++ constructor.
        UIStyle { label_text_format: w("%s."), ..UIStyle::zeroed() }
    }
}
