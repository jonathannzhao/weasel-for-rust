// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Every sentence the settings program shows, in the three languages of the original's
//! resource file. Only the product name differs, so that nobody confuses the two programs.
use weasel_style::{Label, UiLang};
use windows::Win32::Globalization::GetThreadUILanguage;

/// The language chosen at start-up with `SetThreadUILanguage`.
pub fn ui_lang() -> UiLang {
    UiLang::from_langid(unsafe { GetThreadUILanguage() })
}

macro_rules! texts {
    ($($name:ident: $hans:expr, $hant:expr, $en:expr;)+) => {
        $(pub const $name: Label = Label::new($hans, $hant, $en);)+
        /// For tests: all of them, by name.
        pub const ALL: &[(&str, Label)] = &[$((stringify!($name), $name)),+];
    };
}

texts! {
    WEASEL: "【Rust 小狼毫】", "【Rust 小狼毫】", "Weasel for Rust";
    SAD: ":-(", ":-(", ":-(";
    HAPPY: ":-)", ":-)", ":-)";
    NOT_REGULAR: "小狼毫不是这般用法", "小狼毫不是這般用法", "Weasel is not used in this way.";
    DEPLOYING_RESTARTREQ:
        "正在执行另一项部署任务，方才所做的修改将在输入法再次启动后生效。",
        "正在執行另一項部署任務，方纔所做的修改將在輸入法再次啓動後生效。",
        "Another deployment task is in progress, the changes will take effect after the input method is restarted.";
    DEPLOYING_WAIT:
        "正在执行另一项部署任务，请稍候再试。",
        "正在執行另一項部署任務，請稍候再試。",
        "Another deployment task is in progress, please try again later.";
    SEL_EXPORT_DICT_NAME:
        "请在左列选择要导出的词典名称。",
        "請在左列選擇要導出的詞典名稱。",
        "Please select the dictionary name to export in the left column.";
    ERR_EXPORT_SYNC_UV:
        "未能完成导出操作。会不会是同步文件夹无法访问？",
        "未能完成導出操作。會不會是同步文件夾無法訪問？",
        "Failed to complete the export operation. Could the sync folder be inaccessible?";
    ERR_EXPORT_UNKNOWN:
        "不知哪里出错了，未能完成导出操作。",
        "不知道哪裏出錯了，未能完成導出操作。",
        "Something went wrong and failed to complete the export operation.";
    ERR_EXPORT_SNAP_LOST:
        "咦，输出的快照文件找不着了。",
        "啛，輸出的快照文件找不着了。",
        "The exported snapshot file cannot be found.";
    ERR_UNKNOWN:
        "不知哪里出错了，未能完成操作。",
        "不知道哪裏出錯了，未能完成操作。",
        "Something went wrong and failed to complete the operation.";
    ERR_SUCCESS: "完成了。", "完成了。", "Completed";
    ERR_EXPORT_FILE_LOST:
        "咦，导出的文件找不着了。",
        "啛，導出的文件找不着了。",
        "The exported file cannot be found.";
    SEL_IMPORT_DICT_NAME:
        "请在左列选择要导入的词典名称。",
        "請在左列選擇要導入的詞典名稱。",
        "Please select the dictionary name to import in the left column.";
    ERR_AT_LEAST_ONE_SEL: "至少要选用一项吧。", "至少要選用一項吧。", "Please choose at least one option.";
    SCHEMA_NAME: "方案名称", "方案名稱", "Schema Name";
    OPEN: "打开", "開啓", "Open";
    SAVE_AS: "另存为", "另存新檔", "Save As";
    ALL_FILES: "所有文件", "所有檔案", "All files";
    TXT_FILES: "文本文档", "文字文件", "Text documents";
    IMPORTED: "导入了", "導入了", "Imported";
    EXPORTED: "导出了", "導出了", "Exported";
    RECORD_COUNT: "条记录。", "條記錄。", "records";
    DICT_SNAPSHOT: "词典快照", "詞典快照", "Snapshot text file";
    KCSS_DICT_SNAPSHOT: "KCSS格式词典快照", "KCSS格式詞典快照", "KCSS snapshot file";
    HELP:
        "小狼毫部署应用的命令行参数：\n\n/?  - 显示帮助信息\n/help  - 显示帮助信息\n/deploy  - 更新工作区\n/dict  - 管理词典\n/learn  - 从文章里学\n/sync  - 同步用户数据\n/install  - 安装小狼毫（初始部署）",
        "小狼毫部署應用的命令行參數：\n\n/?  - 顯示幫助信息\n/help  - 顯示幫助信息\n/deploy  - 更新工作區\n/dict  - 管理詞典\n/learn  - 從文章裏學\n/sync  - 同步用戶數據\n/install  - 安裝小狼毫（初始部署）",
        "Command line parameters for Weasel Deployer:\n\n/?  - Display help information\n/help  - Display help information\n/deploy  - Update workspace\n/dict  - Manage dictionaries\n/learn  - Learn from texts\n/sync  - Synchronize user data\n/install  - Install Weasel (initial deployment)";

    // The original shows these three in simplified Chinese whatever the language is.
    STYLE_SETTINGS: "样式设置", "樣式設定", "Style settings";
    ERR_SAVE_STYLE: "保存样式设置失败。", "儲存樣式設定失敗。", "The style settings could not be saved.";
    ERR_STYLE_VALUE: "输入的值无效。", "輸入的值無效。", "This value is not valid.";
    COLOR_SETTINGS: "颜色设置", "顏色設定", "Color settings";
    ERR_COLOR_VALUE:
        "颜色值格式无效。请输入普通整数，或 3、4、6、8 位十六进制颜色值，可带 # 或 0x 前缀。",
        "顏色值格式無效。請輸入普通整數，或 3、4、6、8 位十六進位顏色值，可帶 # 或 0x 前綴。",
        "This is not a color. Enter an integer, or 3, 4, 6 or 8 hexadecimal digits after # or 0x.";

    SWITCHER_CAPTION: "【Rust 小狼毫】方案选单设定", "【Rust 小狼毫】方案選單設定", "Weasel for Rust - Select Schemas";
    SWITCHER_PROMPT: "请勾选所需的输入方案：", "請勾選所需的輸入方案：", "Schemas: ";
    SWITCHER_DETAILS:
        "选中列表中的输入方案以查看简介",
        "選中列表中的輸入方案以查看簡介",
        "Select a schema in the list to view an introduction";
    SWITCHER_HOTKEYS:
        "在小狼毫里，以下快捷键可唤出方案选单，以切换模式或选用其他输入方案。",
        "在小狼毫裏，以下快捷鍵可喚出方案選單，以切換模式或選用其他輸入方案。",
        "The following shortcut keys can call up the schema menu";
    GET_SCHEMATA: "获取更多输入方案...", "獲取更多輸入方案...", "Get more input schemas...";
    // The mark of the Chinese mode, which the original uses as its OK button.
    OK_MARK: "中", "中", "OK";

    STYLE_CAPTION: "【Rust 小狼毫】界面风格设定", "【Rust 小狼毫】介面風格設定", "Weasel for Rust - Select a Theme";
    STYLE_PROMPT: "请选取你最喜欢的配色：", "請選取你喜歡的配色：", "Themes: ";
    SET_COLOR: "修改", "修改", "Set";
    SELECT_FONT: "设定字体...", "設定字體...", "Set font...";
    SET_STYLE: "设置", "設定", "Set";

    DICT_CAPTION: "【Rust 小狼毫】用户词典管理", "【Rust 小狼毫】用戶詞典管理", "Weasel for Rust - Dictionary Manager";
    DICT_LIST: "用户词典列表：", "用戶詞典列表：", "Dictionary List: ";
    DICT_SNAPSHOT_HELP:
        "当你需要将包含输入习惯的用户词典迁移到另一份配备了Rime输入法的系统，请在左列选中词典名称，「输出词典快照」，将快照文件传到另一系统上，「合入词典快照」。快照文件中的词条将合并到其所属的词典中。",
        "當你需要將包含輸入習慣的用戶詞典遷移到另一份配備了Rime輸入法的系統，請在左列選中詞典名稱，「輸出詞典快照」，將快照文件傳到另一系統上，「合入詞典快照」。快照文件中的詞條將合併到其所屬的詞典中。",
        "When you need to migrate a user dictionary containing input habits to another system equipped with Rime input method, please select the dictionary name in the left column.";
    DICT_BACKUP_HELP: "", "", "[Output Snapshot] It transfers snapshot files to another system.";
    DICT_RESTORE_HELP:
        "", "",
        "[Merge Snapshot] It merges the entries from the snapshot file into the dictionary where they belong.";
    DICT_TABLE_HELP:
        "「导出文本码表」，是为输入方案制作者设计的功能，将使用期间新造的词组以Rime词典中的码表格式导出，以便查看、编辑。「导入文本码表」可用于将其他来源的词库整理成TSV格式后导入到Rime。在Rime输入法之间转移数据，请使用词典快照。",
        "「導出文本碼表」，是爲輸入方案製作者設計的功能，將使用期間新造的詞組以Rime詞典中的碼表格式導出，以便查看、編輯。「導入文本碼表」可用於將其他來源的詞庫整理成TSV格式後導入到Rime。在Rime輸入法之間轉移數據，請用詞典快照。",
        "[Export Text Table] It is a function designed for input schema makers. It can export the newly created phrases during use in the table format of the Rime dictionary for easy viewing and editing.";
    DICT_IMPORT_HELP:
        "", "",
        "[Import Text Table] It can be used to organize lexicon from other sources into TSV format and then import it into Rime. To transfer data between Rime input methods, use a Dictionary Snapshot.";
    BACKUP: "输出词典快照", "輸出詞典快照", "Output Snapshot";
    RESTORE: "合入词典快照", "合入詞典快照", "Merge Snapshot";
    EXPORT: "导出文本码表", "導出文本碼表", "Export Text Table";
    IMPORT: "导入文本码表", "導入文本碼表", "Import Text Table";

    TEXTS_CAPTION: "【Rust 小狼毫】从文章里学", "【Rust 小狼毫】從文章裏學", "Weasel for Rust - Learn from Texts";
    TEXTS_LIST: "学过的文章：", "學過的文章：", "It has learned from: ";
    TEXTS_HELP:
        "把你写过的文章加进来，比如正在写的论文。小狼毫会记下里面的词、术语和常接在一起的话，再写同一类东西，很多话能直接打出来。\n\n只认纯文本，Word 文档请先另存为纯文本。文章改过以后再加一次，就换成新的一版。\n\n文章只放在这台电脑的用户文件夹里，不会传出去。",
        "把你寫過的文章加進來，比如正在寫的論文。小狼毫會記下裏面的詞、術語和常接在一起的話，再寫同一類東西，很多話能直接打出來。\n\n只認純文本，Word 文檔請先另存為純文本。文章改過以後再加一次，就換成新的一版。\n\n文章只放在這臺電腦的用戶文件夾裏，不會傳出去。",
        "Add texts that you have written, such as the thesis you are working on. Weasel learns their words, their terms and what usually follows what, and much of it comes up at once when you write more of that kind.\n\nPlain texts only; save a Word document as plain text first. Add a text again after you have changed it.\n\nThe texts stay in your user folder on this computer.";
    TEXTS_ADD: "加入文章…", "加入文章…", "Add texts…";
    TEXTS_FORGET: "忘掉这一篇", "忘掉這一篇", "Forget this one";
    TEXTS_LEARNING: "正在学…", "正在學…", "Learning…";
    TEXTS_LEARNED:
        "学好了。{} 篇文章，{} 个汉字，记下你常用的词 {} 个，词典里没有的术语 {} 个",
        "學好了。{} 篇文章，{} 個漢字，記下你常用的詞 {} 個，詞典裏沒有的術語 {} 個",
        "Done. Texts: {}. Chinese characters: {}. Words that you often use: {}. Terms that the dictionary does not have: {}";
    TEXTS_EXAMPLES: "，比如{}", "，比如{}", ", for example {}";
    TEXTS_LEFT_OUT:
        "太长了，还有 {} 个汉字没有看。",
        "太長了，還有 {} 個漢字沒有看。",
        " That is a lot, {} characters were not read.";
    TEXTS_NONE: "没有文章可学，以前学的都忘掉了。", "沒有文章可學，以前學的都忘掉了。", "There are no texts. What was learned is forgotten.";
    TEXTS_FAILED:
        "没有学成。原因写在日志里，从菜单的「日志文件夹」打开。",
        "沒有學成。原因寫在日誌裏，從選單的「日誌文件夾」打開。",
        "That did not work. The log tells why, see \"Log folder\" in the menu.";
    TEXTS_UNREADABLE: "这个文件打不开。", "這個檔案打不開。", "This file cannot be read.";
    TEXTS_NOT_PLAIN:
        "这不是纯文本。Word 文档请先另存为纯文本（.txt）。",
        "這不是純文本。Word 文檔請先另存為純文本（.txt）。",
        "This is not a plain text. Save a Word document as plain text (.txt) first.";
    TEXTS_NOT_WRITTEN: "放不进用户文件夹。", "放不進用戶文件夾。", "It cannot be copied to the user folder.";
    TEXTS_NO_SCHEMA:
        "眼下选用的输入方案都不会从文章里学。请在「输入法设定」里选上「神经拼音」。",
        "眼下選用的輸入方案都不會從文章裏學。請在「輸入法設定」裏選上「神经拼音」。",
        "None of the selected schemas learns from texts. Select 神经拼音 in the settings.";

    FONT_CAPTION: "【Rust 小狼毫】字体设置", "【Rust 小狼毫】字體設定", "Weasel for Rust - Font Setting";
    FONT_NAME: "字体名称", "字體名稱", "Font Name";
    FONT_RANGE: "使能范围设定", "使能範圍設定", "Enable Range";
    FONT_APPEND: "追加字体", "追加字體", "Append Font";
    FONT_PREVIEW: "预览内容", "預覽內容", "Preview Text";
    CANCEL: "取消", "取消", "Cancel";
    CONFIRM: "确认", "確認", "OK";
}
