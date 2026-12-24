// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The look as the settings dialog edits it: port of UIStyleSettings.cpp.
//!
//! Nothing touches the disk before `apply`: edits are kept as overrides on top of the
//! compiled weasel.yaml, and the preview is computed from both.
use rime_config::{Config, CustomSettings, DataDirs, DistributionInfo, Item};
use std::collections::BTreeMap;
use weasel_ipc::*;
use weasel_style::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSchemeInfo {
    pub id: String,
    pub name: String,
    pub author: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorSetting {
    pub key: &'static str,
    /// As written in the file.
    pub value: String,
    /// False when the scheme leaves the color to its fallback.
    pub defined: bool,
}

/// Fonts as the font dialog edits them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fonts {
    pub face: [String; 3],
    pub point: [i32; 3],
}
/// Indices into `Fonts`, in the order the font dialog lists them.
pub const LABEL_FONT: usize = 0;
pub const TEXT_FONT: usize = 1;
pub const COMMENT_FONT: usize = 2;
const FACE_KEYS: [&str; 3] = ["style/label_font_face", "style/font_face", "style/comment_font_face"];
const POINT_KEYS: [&str; 3] = ["style/label_font_point", "style/font_point", "style/comment_font_point"];

const DARK_SCHEME: &str = "style/color_scheme_dark";

type Overrides = BTreeMap<String, String>;

pub struct StyleSettings {
    settings: CustomSettings,
    fonts: Fonts,
    original_fonts: Fonts,
    /// Empty until the user picks one.
    preview_scheme: String,
    color_overrides: BTreeMap<String, Overrides>,
    style_overrides: Overrides,
}

impl StyleSettings {
    pub fn new(dirs: &DataDirs, info: &DistributionInfo) -> StyleSettings {
        let deployed = rime_config::load_deployed(dirs, "weasel").unwrap_or_default();
        let fonts = read_fonts(&deployed);
        StyleSettings {
            settings: CustomSettings::new(dirs, info, "weasel", "Weasel::UIStyleSettings"),
            original_fonts: fonts.clone(),
            fonts,
            preview_scheme: String::new(),
            color_overrides: BTreeMap::new(),
            style_overrides: Overrides::new(),
        }
    }

    pub fn load(&mut self) -> bool {
        self.settings.load()
    }
    /// False when nothing was changed.
    pub fn save(&mut self) -> bool {
        self.settings.save()
    }
    pub fn is_first_run(&self) -> bool {
        self.settings.is_first_run()
    }
    fn config(&self) -> &Config {
        self.settings.config()
    }

    /// Schemes without a name are not offered.
    pub fn preset_color_schemes(&self) -> Vec<ColorSchemeInfo> {
        let Some(schemes) = self.config().get_map("preset_color_schemes") else {
            return Vec::new();
        };
        let text = |s: &Item, key: &str| s.get(key).as_str().map(str::to_string);
        schemes
            .iter()
            .filter_map(|(id, scheme)| {
                Some(ColorSchemeInfo {
                    id: id.to_string(),
                    name: text(scheme, "name")?,
                    author: text(scheme, "author").unwrap_or_default(),
                })
            })
            .collect()
    }

    pub fn active_color_scheme(&self) -> String {
        self.config().get_string("style/color_scheme").unwrap_or_default()
    }

    /// All colors of a scheme sorted by name, including edits of this session.
    pub fn color_settings(&self, scheme: &str) -> Vec<ColorSetting> {
        let overrides = self.color_overrides.get(scheme);
        let mut list: Vec<ColorSetting> = COLOR_KEYS
            .iter()
            .map(|&key| {
                let edited = overrides.and_then(|o| o.get(key)).cloned();
                let value =
                    edited.or_else(|| self.config().get_string(&format!("preset_color_schemes/{scheme}/{key}")));
                ColorSetting { key, defined: value.is_some(), value: value.unwrap_or_default() }
            })
            .collect();
        list.sort_by_key(|c| c.key);
        list
    }

    /// An empty value takes the edit back.
    pub fn set_color(&mut self, scheme: &str, key: &str, value: &str) {
        self.preview_scheme = scheme.to_string();
        let overrides = self.color_overrides.entry(scheme.to_string()).or_default();
        if value.is_empty() {
            overrides.remove(key);
            if overrides.is_empty() {
                self.color_overrides.remove(scheme);
            }
        } else {
            overrides.insert(key.to_string(), value.to_string());
        }
    }

    pub fn select_color_scheme(&mut self, scheme: &str) {
        self.preview_scheme = scheme.to_string();
    }

    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }
    pub fn set_fonts(&mut self, fonts: Fonts) {
        for i in 0..3 {
            let face = &fonts.face[i];
            if *face == self.original_fonts.face[i] {
                self.style_overrides.remove(FACE_KEYS[i]);
            } else {
                self.style_overrides.insert(FACE_KEYS[i].to_string(), face.clone());
            }
            let point = fonts.point[i];
            if point == self.original_fonts.point[i] {
                self.style_overrides.remove(POINT_KEYS[i]);
            } else {
                self.style_overrides.insert(POINT_KEYS[i].to_string(), point.to_string());
            }
        }
        self.fonts = fonts;
    }

    /// What the candidate window would look like with all edits applied.
    pub fn preview_style(&self) -> UIStyle {
        let config = self.config();
        let mut style = UIStyle::default();
        load_ui_style(config, &mut style, true, Some(&self.preview_scheme));
        if let Some(colors) = self.color_overrides.get(&self.preview_scheme) {
            let format = config.get_string(&format!("preset_color_schemes/{}/color_format", self.preview_scheme));
            let format = ColorFormat::from_name(format.as_deref().unwrap_or(""));
            for (key, value) in colors {
                if let (Some(v), Some(field)) = (parse_color_value(value, format), color_field_mut(&mut style, key)) {
                    *field = v as i32;
                }
            }
        }
        for (key, value) in &self.style_overrides {
            set_field_text(&mut style, key, value);
        }
        style
    }

    /// The value the dialog shows for a key, with aliases resolved (`style/horizontal`
    /// becomes a layout type).
    pub fn style_value(&self, info: &StyleKeyInfo) -> String {
        if let Some(v) = self.style_overrides.get(info.key) {
            return v.clone();
        }
        if matches!(info.ty, StyleValueType::Theme) {
            return if info.key == DARK_SCHEME {
                self.config().get_string(DARK_SCHEME).unwrap_or_default()
            } else if self.preview_scheme.is_empty() {
                self.active_color_scheme()
            } else {
                self.preview_scheme.clone()
            };
        }
        field_text(&self.preview_style(), info.key).unwrap_or_default()
    }

    /// False when `value` does not fit the key.
    pub fn set_style_value(&mut self, info: &StyleKeyInfo, value: &str) -> bool {
        match info.ty {
            StyleValueType::Theme if info.key != DARK_SCHEME => {
                self.select_color_scheme(value);
                return true;
            }
            StyleValueType::Boolean if value != "true" && value != "false" => return false,
            StyleValueType::Int if strtol(value).is_none() => return false,
            _ => {}
        }
        self.style_overrides.insert(info.key.to_string(), value.to_string());
        true
    }
    pub fn unset_style_value(&mut self, key: &str) {
        self.style_overrides.remove(key);
    }

    /// Turns all edits into customizations. `originals` are the colors of every scheme the
    /// user looked at, as they were before: only real differences are written.
    pub fn apply(&mut self, originals: &BTreeMap<String, Vec<ColorSetting>>, original_scheme: &str) -> bool {
        self.apply_style() && self.apply_colors(originals, original_scheme)
    }

    fn apply_style(&mut self) -> bool {
        let settings = &mut self.settings;
        for (key, value) in &self.style_overrides {
            let item: Item = match key.as_str() {
                "style/font_face" | "style/label_font_face" | "style/comment_font_face" | "style/label_format"
                | "style/mark_text" | "style/preedit_type" | "style/antialias_mode" | "style/hover_type"
                | "style/layout/type" | "style/layout/align_type" | DARK_SCHEME => value.as_str().into(),
                "style/font_point"
                | "style/label_font_point"
                | "style/comment_font_point"
                | "style/candidate_abbreviate_length" => match strtol(value) {
                    Some(v) => v.into(),
                    None => return false,
                },
                k if k.starts_with("style/layout/") => match strtol(value) {
                    Some(v) => v.into(),
                    None => return false,
                },
                _ => match value.as_str() {
                    "true" => true.into(),
                    "false" => false.into(),
                    _ => return false,
                },
            };
            if !settings.customize(key, item) {
                return false;
            }
            // these older keys would otherwise change the chosen layout again
            if key == "style/layout/type"
                && !(settings.customize("style/fullscreen", false.into())
                    && settings.customize("style/vertical_text", false.into())
                    && settings.customize("style/text_orientation", "".into()))
            {
                return false;
            }
        }
        true
    }

    fn apply_colors(&mut self, originals: &BTreeMap<String, Vec<ColorSetting>>, original_scheme: &str) -> bool {
        if !self.preview_scheme.is_empty()
            && self.preview_scheme != original_scheme
            && !self.settings.customize("style/color_scheme", self.preview_scheme.as_str().into())
        {
            return false;
        }
        for (scheme, overrides) in &self.color_overrides {
            let Some(baseline) = originals.get(scheme) else { continue };
            for (key, value) in overrides {
                let Some(original) = baseline.iter().find(|c| c.key == key) else { continue };
                if original.defined && original.value == *value {
                    continue;
                }
                let path = format!("preset_color_schemes/{scheme}/{key}");
                if !self.settings.customize(&path, value.as_str().into()) {
                    return false;
                }
            }
        }
        true
    }
}

/// `InitFontSettings`: straight from the compiled file, so that the user sees his own text.
fn read_fonts(config: &Config) -> Fonts {
    let point = config.get_int("style/font_point").unwrap_or(12);
    let mut fonts = Fonts {
        face: FACE_KEYS.map(|k| config.get_string(k).unwrap_or_default()),
        point: POINT_KEYS.map(|k| config.get_int(k).unwrap_or(point)),
    };
    if fonts.face[TEXT_FONT].is_empty() {
        fonts.face[TEXT_FONT] = "Microsoft YaHei".to_string();
    }
    for i in [LABEL_FONT, COMMENT_FONT] {
        if fonts.face[i].is_empty() {
            fonts.face[i] = fonts.face[TEXT_FONT].clone();
        }
    }
    fonts
}

/// `strtol(value, &end, 10)` with nothing left over; out-of-range numbers saturate.
pub fn strtol(value: &str) -> Option<i32> {
    let s = value.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(s.parse().unwrap_or(if s.starts_with('-') { i32::MIN } else { i32::MAX }))
}

/// One table for reading and writing: key, kind of value, field.
macro_rules! fields {
    (
        bools { $($bk:literal => $bf:ident,)* }
        ints { $($ik:literal => $if:ident,)* }
        texts { $($tk:literal => $tf:ident,)* }
        enums { $($ek:literal => $ef:ident: { $($name:literal = $variant:path,)* } else $default:literal = $dv:path,)* }
    ) => {
        /// The effective value of a key in a computed style.
        pub fn field_text(s: &UIStyle, key: &str) -> Option<String> {
            Some(match key {
                $($bk => s.$bf.to_string(),)*
                $($ik => s.$if.to_string(),)*
                $($tk => from_w(&s.$tf),)*
                $($ek => match s.$ef { $($variant => $name,)* _ => $default }.to_string(),)*
                _ => return None,
            })
        }
        /// The inverse: applies an edited value. False when the key or the value is unknown.
        pub fn set_field_text(s: &mut UIStyle, key: &str, value: &str) -> bool {
            match key {
                $($bk => s.$bf = value == "true",)*
                $($ik => match strtol(value) { Some(v) => s.$if = v, None => return false },)*
                $($tk => s.$tf = w(value),)*
                $($ek => s.$ef = match value { $($name => $variant,)* _ => $dv },)*
                _ => return false,
            }
            true
        }
    };
}
fields! {
    bools {
        "style/inline_preedit" => inline_preedit,
        "style/display_tray_icon" => display_tray_icon,
        "style/ascii_tip_follow_cursor" => ascii_tip_follow_cursor,
        "style/paging_on_scroll" => paging_on_scroll,
        "style/click_to_capture" => click_to_capture,
        "style/enhanced_position" => enhanced_position,
        "style/vertical_auto_reverse" => vertical_auto_reverse,
        "style/vertical_text_left_to_right" => vertical_text_left_to_right,
        "style/vertical_text_with_wrap" => vertical_text_with_wrap,
        "style/vertical_right_to_left" => vertical_right_to_left,
    }
    ints {
        "style/font_point" => font_point,
        "style/label_font_point" => label_font_point,
        "style/comment_font_point" => comment_font_point,
        "style/candidate_abbreviate_length" => candidate_abbreviate_length,
        "style/layout/border" => border,
        "style/layout/margin_x" => margin_x,
        "style/layout/margin_y" => margin_y,
        "style/layout/spacing" => spacing,
        "style/layout/candidate_spacing" => candidate_spacing,
        "style/layout/hilite_spacing" => hilite_spacing,
        "style/layout/hilite_padding_x" => hilite_padding_x,
        "style/layout/hilite_padding_y" => hilite_padding_y,
        "style/layout/hilited_corner_radius" => round_corner,
        "style/layout/corner_radius" => round_corner_ex,
        "style/layout/shadow_radius" => shadow_radius,
        "style/layout/shadow_offset_x" => shadow_offset_x,
        "style/layout/shadow_offset_y" => shadow_offset_y,
        "style/layout/min_width" => min_width,
        "style/layout/max_width" => max_width,
        "style/layout/min_height" => min_height,
        "style/layout/max_height" => max_height,
        "style/layout/baseline" => baseline,
        "style/layout/linespacing" => linespacing,
    }
    texts {
        "style/font_face" => font_face,
        "style/label_font_face" => label_font_face,
        "style/comment_font_face" => comment_font_face,
        "style/label_format" => label_text_format,
        "style/mark_text" => mark_text,
    }
    enums {
        "style/preedit_type" => preedit_type: {
            "preview" = PreeditType::Preview, "preview_all" = PreeditType::PreviewAll,
        } else "composition" = PreeditType::Composition,
        "style/antialias_mode" => antialias_mode: {
            "cleartype" = AntiAliasMode::ClearType, "grayscale" = AntiAliasMode::Grayscale,
            "aliased" = AntiAliasMode::Aliased, "force_dword" = AntiAliasMode::ForceDword,
        } else "default" = AntiAliasMode::Default,
        "style/hover_type" => hover_type: {
            "semi_hilite" = HoverType::SemiHilite, "hilite" = HoverType::Hilite,
        } else "none" = HoverType::None,
        "style/layout/type" => layout_type: {
            "horizontal" = LayoutType::Horizontal, "vertical_text" = LayoutType::VerticalText,
            "vertical+fullscreen" = LayoutType::VerticalFullscreen,
            "horizontal+fullscreen" = LayoutType::HorizontalFullscreen,
            "vertical_text+fullscreen" = LayoutType::VerticalTextFullscreen,
        } else "vertical" = LayoutType::Vertical,
        "style/layout/align_type" => align_type: {
            "top" = LayoutAlignType::Top, "center" = LayoutAlignType::Center,
        } else "bottom" = LayoutAlignType::Bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_strtol_reads_them() {
        for (s, v) in [
            ("5", Some(5)),
            (" 5", Some(5)),
            ("+5", Some(5)),
            ("-5", Some(-5)),
            ("007", Some(7)),
            ("99999999999", Some(i32::MAX)),
            ("-99999999999", Some(i32::MIN)),
            ("", None),
            ("-", None),
            ("5 ", None),
            ("5px", None),
            ("0x10", None),
            ("1.5", None),
        ] {
            assert_eq!(strtol(s), v, "{s:?}");
        }
    }

    #[test]
    fn every_key_of_the_dialog_reads_and_writes_a_field() {
        for info in STYLE_KEYS {
            let mut s = UIStyle::default();
            let samples: Vec<&str> = match info.ty {
                StyleValueType::Theme => continue,
                StyleValueType::Boolean => vec!["true", "false"],
                StyleValueType::Int => vec!["7", "-3"],
                StyleValueType::Str => vec!["※%s"],
                StyleValueType::Enum(choices) => choices.iter().map(|c| c.value).collect(),
            };
            for v in samples {
                assert!(set_field_text(&mut s, info.key, v), "{}", info.key);
                assert_eq!(field_text(&s, info.key).as_deref(), Some(v), "{}", info.key);
            }
        }
        assert!(!set_field_text(&mut UIStyle::default(), "style/unknown", "1"));
    }
}
