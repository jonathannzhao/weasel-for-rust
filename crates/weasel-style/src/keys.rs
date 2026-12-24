// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Port of `include/WeaselStyleKeys.h`: the `style/...` keys the settings dialog offers.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiLang {
    Hans,
    Hant,
    English,
}
impl UiLang {
    /// Taiwan, Hong Kong and Macau read traditional characters; every other Chinese variant
    /// simplified ones; everybody else gets English.
    pub fn from_langid(id: u16) -> UiLang {
        const CHINESE: u16 = 0x04;
        if id & 0x3ff != CHINESE {
            return UiLang::English;
        }
        match id >> 10 {
            0x01 | 0x03 | 0x05 => UiLang::Hant,
            _ => UiLang::Hans,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Label {
    pub hans: &'static str,
    pub hant: &'static str,
    pub en: &'static str,
}
impl Label {
    pub const fn new(hans: &'static str, hant: &'static str, en: &'static str) -> Self {
        Label { hans, hant, en }
    }
    pub fn get(&self, lang: UiLang) -> &'static str {
        match lang {
            UiLang::Hans => self.hans,
            UiLang::Hant => self.hant,
            UiLang::English => self.en,
        }
    }
}

pub struct StyleChoice {
    /// What the configuration file says.
    pub value: &'static str,
    pub label: Label,
}

/// Decides which editor the dialog shows for a key.
#[derive(Clone, Copy)]
pub enum StyleValueType {
    Boolean,
    Enum(&'static [StyleChoice]),
    Int,
    Str,
    /// The id of a color scheme.
    Theme,
}

pub struct StyleKeyInfo {
    pub key: &'static str,
    pub label: Label,
    pub ty: StyleValueType,
}

const fn choice(value: &'static str, hans: &'static str, hant: &'static str, en: &'static str) -> StyleChoice {
    StyleChoice { value, label: Label::new(hans, hant, en) }
}
const fn key(
    key: &'static str,
    hans: &'static str,
    hant: &'static str,
    en: &'static str,
    ty: StyleValueType,
) -> StyleKeyInfo {
    StyleKeyInfo { key, label: Label::new(hans, hant, en), ty }
}

use StyleValueType::*;

const LAYOUT_TYPES: &[StyleChoice] = &[
    choice("vertical", "竖直", "垂直", "Vertical"),
    choice("horizontal", "水平", "水平", "Horizontal"),
    choice("vertical_text", "竖直 + 文字竖排", "垂直 + 直書", "Vertical text"),
    choice("vertical+fullscreen", "竖直 + 全屏", "垂直 + 全螢幕", "Vertical + fullscreen"),
    choice("horizontal+fullscreen", "水平 + 全屏", "水平 + 全螢幕", "Horizontal + fullscreen"),
    choice("vertical_text+fullscreen", "竖直 + 文字竖排 + 全屏", "直書 + 全螢幕", "Vertical text + fullscreen"),
];
const ALIGN_TYPES: &[StyleChoice] = &[
    choice("top", "顶部", "頂部", "Top"),
    choice("center", "居中", "居中", "Center"),
    choice("bottom", "底部", "底部", "Bottom"),
];
const PREEDIT_TYPES: &[StyleChoice] = &[
    choice("composition", "编码", "編碼", "Composition"),
    choice("preview", "预览", "預覽", "Preview"),
    choice("preview_all", "预览全部", "預覽全部", "Preview all"),
];
const ANTIALIAS_MODES: &[StyleChoice] = &[
    choice("default", "默认", "預設", "Default"),
    choice("cleartype", "ClearType", "ClearType", "ClearType"),
    choice("grayscale", "灰度", "灰階", "Grayscale"),
    choice("aliased", "无抗锯齿", "無抗鋸齒", "Aliased"),
    choice("force_dword", "强制 DWORD 对齐", "強制 DWORD 對齊", "Force DWORD alignment"),
];
const HOVER_TYPES: &[StyleChoice] = &[
    choice("none", "无", "無", "None"),
    choice("semi_hilite", "半高亮", "半高亮", "Semi highlight"),
    choice("hilite", "高亮", "高亮", "Highlight"),
];

/// In the order the dialog shows them.
pub const STYLE_KEYS: &[StyleKeyInfo] = &[
    key("style/color_scheme", "配色方案", "配色方案", "Color scheme", Theme),
    key("style/color_scheme_dark", "暗色主题", "暗色主題", "Dark theme", Theme),
    key("style/layout/type", "布局方向", "佈局方向", "Layout direction", Enum(LAYOUT_TYPES)),
    key("style/layout/align_type", "对齐方式", "對齊方式", "Alignment", Enum(ALIGN_TYPES)),
    key("style/preedit_type", "编码显示方式", "編碼顯示方式", "Preedit display", Enum(PREEDIT_TYPES)),
    key("style/antialias_mode", "字体渲染", "字型渲染", "Font rendering", Enum(ANTIALIAS_MODES)),
    key("style/hover_type", "悬停效果", "懸停效果", "Hover effect", Enum(HOVER_TYPES)),
    key("style/inline_preedit", "内联编码", "內聯編碼", "Inline preedit", Boolean),
    key("style/display_tray_icon", "显示托盘图标", "顯示系統匣圖示", "Show tray icon", Boolean),
    key(
        "style/ascii_tip_follow_cursor",
        "英文提示跟随光标",
        "英文提示跟隨游標",
        "ASCII tip follows cursor",
        Boolean,
    ),
    key("style/paging_on_scroll", "滚轮翻页", "滾輪翻頁", "Page on scroll", Boolean),
    key("style/click_to_capture", "点击截屏", "點擊截屏", "Click to capture", Boolean),
    key("style/enhanced_position", "增强定位", "增強定位", "Enhanced positioning", Boolean),
    key("style/vertical_auto_reverse", "竖直自动换向", "垂直自動換向", "Vertical auto reverse", Boolean),
    key("style/vertical_text_left_to_right", "竖排从左到右", "直書從左到右", "Vertical text LTR", Boolean),
    key("style/vertical_text_with_wrap", "竖排自动换行", "直書自動換行", "Vertical text wrap", Boolean),
    key("style/vertical_right_to_left", "竖直布局从右到左", "垂直佈局從右到左", "Vertical layout RTL", Boolean),
    key("style/candidate_abbreviate_length", "候选缩写长度", "候選縮寫長度", "Candidate abbreviation length", Int),
    key("style/label_format", "序号格式", "序號格式", "Label format", Str),
    key("style/mark_text", "标记文本", "標記文本", "Mark text", Str),
    key("style/layout/border", "边框宽度", "邊框寬度", "Border width", Int),
    key("style/layout/margin_x", "左右边距", "左右邊距", "Horizontal margin", Int),
    key("style/layout/margin_y", "上下边距", "上下邊距", "Vertical margin", Int),
    key("style/layout/spacing", "间距", "間距", "Spacing", Int),
    key("style/layout/candidate_spacing", "候选间距", "候選間距", "Candidate spacing", Int),
    key("style/layout/hilite_spacing", "高亮间距", "高亮間距", "Highlight spacing", Int),
    key("style/layout/hilite_padding_x", "高亮内边距（水平）", "高亮內邊距（水平）", "Highlight padding (X)", Int),
    key("style/layout/hilite_padding_y", "高亮内边距（垂直）", "高亮內邊距（垂直）", "Highlight padding (Y)", Int),
    key("style/layout/hilited_corner_radius", "高亮圆角半径", "高亮圓角半徑", "Highlight corner radius", Int),
    key("style/layout/corner_radius", "圆角半径", "圓角半徑", "Corner radius", Int),
    key("style/layout/shadow_radius", "阴影半径", "陰影半徑", "Shadow radius", Int),
    key("style/layout/shadow_offset_x", "阴影水平偏移", "陰影水平偏移", "Shadow offset X", Int),
    key("style/layout/shadow_offset_y", "阴影垂直偏移", "陰影垂直偏移", "Shadow offset Y", Int),
    key("style/layout/min_width", "最小宽度", "最小寬度", "Min width", Int),
    key("style/layout/max_width", "最大宽度", "最大寬度", "Max width", Int),
    key("style/layout/min_height", "最小高度", "最小高度", "Min height", Int),
    key("style/layout/max_height", "最大高度", "最大高度", "Max height", Int),
    key("style/layout/baseline", "基线偏移（%）", "基線偏移（%）", "Baseline (%)", Int),
    key("style/layout/linespacing", "行距（%）", "行距（%）", "Line spacing (%)", Int),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        for (id, lang) in [
            (0x0804, UiLang::Hans),
            (0x1004, UiLang::Hans),
            (0x0004, UiLang::Hans),
            (0x0404, UiLang::Hant),
            (0x0c04, UiLang::Hant),
            (0x1404, UiLang::Hant),
            (0x0409, UiLang::English),
            (0x0411, UiLang::English),
        ] {
            assert_eq!(UiLang::from_langid(id), lang, "{id:04x}");
        }
    }
}
