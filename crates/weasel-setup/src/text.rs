// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Every sentence the setup program shows, in the three languages of the original's resource
//! file, with this product's name.
use weasel_style::Label;

macro_rules! texts {
    ($($name:ident: $hans:expr, $hant:expr, $en:expr;)+) => {
        $(pub const $name: Label = Label::new($hans, $hant, $en);)+
        /// For tests: all of them, by name.
        pub const ALL: &[(&str, Label)] = &[$((stringify!($name), $name)),+];
    };
}

texts! {
    CAPTION: "【Rust 小狼毫】安装选项", "【Rust 小狼毫】安裝選項", "Weasel for Rust - Setup Options";
    LANGUAGE: "输入语言", "輸入語言", "Input Language";
    USER_FOLDER: "用户文件夹", "用戶資料夾", "User Folder";
    DEFAULT_LOCATION: "使用默认位置", "使用默認位置", "Default Location";
    CUSTOM_LOCATION: "我来指定位置", "我來指定位置", "Specify Location";
    SELECT: "选择", "選擇", "Select";
    REMOVE: "删除", "刪除", "Delete";
    INSTALL: "安装", "安裝", "Install";
    MODIFY: "修改文件夹", "修改資料夾", "Modify Folder";

    INSTALL_FAILED: "安装失败", "安裝失敗", "Install Failed";
    INSTALLED: "安装完成", "安裝完成", "Setup";
    INSTALLED_INFO: "可以使【Rust 小狼毫】写字了 :)", "可以使【Rust 小狼毫】寫字了 :)", "Installation completed";
    UNINSTALLED: "卸载完成", "卸載完成", "Setup";
    UNINSTALLED_INFO: "Rust 小狼毫 :)", "Rust 小狼毫 :)", "Uninstall completed";
    UNINSTALL_FAILED: "卸载失败", "卸載失敗", "Uninstall Failed";
    MODIFIED: "修改成功", "修改成功", "Modified successfully";
    MODIFIED_INFO:
        "修改用户文件夹位置成功:)",
        "修改用戶資料夾位置成功:)",
        "Modified the user folder location successfully";
    MISSING_FILE: "安装包不完整，缺少：", "安裝包不完整，缺少：", "The package is incomplete. Missing:";
    LANGUAGE_NOT_FOUND:
        "首选语言中没有所选中文语言。Rust 小狼毫已安装，请在 Windows 设置中添加该语言和 Rust 小狼毫输入法。",
        "慣用語言中沒有所選中文語言。Rust 小狼毫已安裝，請在 Windows 設定中新增該語言和 Rust 小狼毫輸入法。",
        "The selected Chinese language is missing from your preferred languages. Weasel for Rust was installed; add the language and Weasel for Rust in Windows Settings.";
    KEYBOARD_FAILED:
        "无法自动添加 Rust 小狼毫输入法，请在 Windows 设置中手动添加。",
        "無法自動新增 Rust 小狼毫輸入法，請在 Windows 設定中手動新增。",
        "Weasel for Rust was installed, but could not be added to your input methods. Add it in Windows Settings.";
    // The rest is not in the original: there, NSIS asks, shows progress and offers to restart.
    INSTALLING: "正在安装，请稍候……", "正在安裝，請稍候……", "Installing, please wait...";
    UNINSTALLING: "正在卸载，请稍候……", "正在卸載，請稍候……", "Uninstalling, please wait...";
    CONFIRM_UNINSTALL:
        "确定要卸载 Rust 小狼毫吗？\n\n用户文件夹里的词典和设定会保留。",
        "確定要卸載 Rust 小狼毫嗎？\n\n用戶資料夾裏的詞典和設定會保留。",
        "Uninstall Weasel for Rust?\n\nThe dictionaries and settings in your user folder are kept.";
    AFTER_RESTART:
        "有些程序还在使用旧文件，重新启动电脑后会自动清理。",
        "有些程式還在使用舊檔案，重新啓動電腦後會自動清理。",
        "Some programs still use the old files. They are removed when the computer restarts.";
    MIGRATING:
        "正在搬运官方小狼毫的设定和词典，请稍候……",
        "正在搬運官方小狼毫的設定和詞典，請稍候……",
        "Taking over settings and dictionaries from Weasel, please wait...";
    MIGRATED:
        "已搬来官方小狼毫的设定和词典：{files} 个文件，{dictionaries} 部用户词典，{records} 条记录。",
        "已搬來官方小狼毫的設定和詞典：{files} 個檔案，{dictionaries} 部用戶詞典，{records} 條記錄。",
        "Taken over from Weasel: {files} files, {dictionaries} user dictionaries, {records} records.";
    MIGRATION_KEPT:
        "{kept} 个文件两边内容不同，保留了 Rust 小狼毫这边的，清单在日志里。",
        "{kept} 個檔案兩邊內容不同，保留了 Rust 小狼毫這邊的，清單在日誌裏。",
        "{kept} files differ between the two. Those of Weasel for Rust were kept; the log lists them.";
    RECENT_MAY_BE_MISSING:
        "官方小狼毫没有在 10 秒内退出，可能缺最近的记录。请退出它，再运行 WeaselRsSetup.exe /migrate 补上。",
        "官方小狼毫沒有在 10 秒內退出，可能缺最近的記錄。請退出它，再執行 WeaselRsSetup.exe /migrate 補上。",
        "Weasel did not quit within 10 seconds, so the latest records may be missing. Quit it and run WeaselRsSetup.exe /migrate to add them.";
    DAMAGED_DICTIONARIES:
        "读不出来或不完整的用户词典：",
        "讀不出來或不完整的用戶詞典：",
        "User dictionaries that are damaged or cannot be read:";
    MIGRATION_FAILED:
        "没有搬成官方小狼毫的设定和词典，Rust 小狼毫的用户文件夹保持原样。原因：",
        "沒有搬成官方小狼毫的設定和詞典，Rust 小狼毫的用戶資料夾保持原樣。原因：",
        "Settings and dictionaries of Weasel could not be taken over. The user folder of Weasel for Rust is unchanged. Reason:";
    NOTHING_TO_MIGRATE:
        "没有找到官方小狼毫的用户文件夹，没有可搬的东西。",
        "沒有找到官方小狼毫的用戶資料夾，沒有可搬的東西。",
        "There is no user folder of Weasel, so there is nothing to take over.";
    HELP:
        "Rust 小狼毫安装应用的命令行参数：\n\n/?  - 显示帮助信息\n/help  - 显示帮助信息\n/u  - 卸载 Rust 小狼毫，不询问\n/uninstall  - 卸载 Rust 小狼毫\n/i  - 安装 Rust 小狼毫\n/s  - 安装 Rust 小狼毫（简体中文）\n/t  - 安装 Rust 小狼毫（繁体中文）\n/hk  - 安装 Rust 小狼毫（繁体中文，香港）\n/mc  - 安装 Rust 小狼毫（繁体中文，澳门）\n/sg  - 安装 Rust 小狼毫（简体中文，新加坡）\n/ls  - 设置 Rust 小狼毫语言为简体中文\n/lt  - 设置 Rust 小狼毫语言为繁体中文\n/le  - 设置 Rust 小狼毫语言为英文\n/eu  - 启用自动检查更新\n/du  - 禁用自动检查更新\n/toggleime  - 切换IME开启/关闭(ctrl+space)\n/toggleascii  - 切换ASCII开启/关闭(ctrl+space)\n/testing  - 设置更新通道为测试版\n/release  - 设置更新通道为正式版\n/userdir:<dir>  - 设置用户文件夹位置\n/migrate  - 再从官方小狼毫搬一次设定和词典，并入现有的\n--dry-run  - 只列出将要做的改动，什么也不改\n",
        "Rust 小狼毫安裝應用的命令行參數：\n\n/?  - 顯示幫助信息\n/help  - 顯示幫助信息\n/u  - 卸載 Rust 小狼毫，不詢問\n/uninstall  - 卸載 Rust 小狼毫\n/i  - 安裝 Rust 小狼毫\n/s  - 安裝 Rust 小狼毫（簡體中文）\n/t  - 安裝 Rust 小狼毫（繁體中文）\n/hk  - 安裝 Rust 小狼毫（繁體中文，香港）\n/mc  - 安裝 Rust 小狼毫（繁體中文，澳門）\n/sg  - 安裝 Rust 小狼毫（簡體中文，新加坡）\n/ls  - 設定 Rust 小狼毫語言為簡體中文\n/lt  - 設定 Rust 小狼毫語言為繁體中文\n/le  - 設定 Rust 小狼毫語言為英文\n/eu  - 啟用自動檢查更新\n/du  - 禁用自動檢查更新\n/toggleime  - 切換IME開啟/關閉(ctrl+space)\n/toggleascii  - 切換ASCII開啟/關閉(ctrl+space)\n/testing  - 設定更新通道為測試版\n/release  - 設定更新通道為正式版\n/userdir:<dir>  - 設定用戶資料夾位置\n/migrate  - 再從官方小狼毫搬一次設定和詞典，併入現有的\n--dry-run  - 只列出將要做的改動，什麼也不改\n",
        "Usage: WeaselRsSetup.exe [options]\n/? or /help  - Show this help message\n/u - Uninstall Weasel for Rust without asking\n/uninstall - Uninstall Weasel for Rust\n/i - Install Weasel for Rust\n/s - Install Weasel for Rust (Simplified Chinese)\n/t - Install Weasel for Rust (Traditional Chinese)\n/hk - Install Weasel for Rust (Traditional Chinese, Hong Kong)\n/mc - Install Weasel for Rust (Traditional Chinese, Macao)\n/sg - Install Weasel for Rust (Simplified Chinese, Singapore)\n/ls - Set Weasel for Rust language to Simplified Chinese\n/lt - Set Weasel for Rust language to Traditional Chinese\n/le - Set Weasel for Rust language to English\n/eu - Enable automatic update check\n/du - Disable automatic update check\n/toggleime - Toggle IME on open/close(ctrl+space)\n/toggleascii - Toggle ASCII on open/close(ctrl+space)\n/testing - Set update channel to testing\n/release - Set update channel to release\n/userdir:<dir> - Set user directory\n/migrate - Take over settings and dictionaries from Weasel once more, merging them\n--dry-run - Only list the changes, make none\n";
}
