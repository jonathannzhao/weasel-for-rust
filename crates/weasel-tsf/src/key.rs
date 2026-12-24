// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Turns a Windows key message into the X11 keysym and modifier bits the engine expects.
//! Port of `include/KeyEvent.h` and `WeaselTSF/KeyEvent.cpp`.
use weasel_ipc::KeyEvent;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Keysyms the text service itself has to recognise.
pub mod sym {
    pub const UP: u32 = 0xff52;
    pub const DOWN: u32 = 0xff54;
    pub const CAPS_LOCK: u32 = 0xffe5;
}
pub mod mask {
    pub const SHIFT: u32 = 1 << 0;
    pub const LOCK: u32 = 1 << 1;
    pub const CONTROL: u32 = 1 << 2;
    pub const ALT: u32 = 1 << 3;
    /// Folded to 16 bits, see `weasel_ipc::expand_modifiers`.
    pub const RELEASE: u32 = 1 << 14;
}

/// The fields of a key message's `lParam`.
#[derive(Clone, Copy)]
pub struct KeyInfo(pub u32);
impl KeyInfo {
    pub fn scan_code(self) -> u32 {
        self.0 >> 16 & 0xff
    }
    pub fn is_extended(self) -> bool {
        self.0 & 1 << 24 != 0
    }
    pub fn is_key_up(self) -> bool {
        self.0 & 1 << 31 != 0
    }
}

/// `None` for keys the engine has no name for; they belong to the application.
pub fn convert(vkey: u16, info: KeyInfo, state: &[u8; 256]) -> Option<KeyEvent> {
    let down = |vk: VIRTUAL_KEY| state[vk.0 as usize] & 0x80 != 0;
    let mut m = 0;
    if down(VK_SHIFT) {
        m |= mask::SHIFT;
    }
    if state[VK_CAPITAL.0 as usize] & 0x01 != 0 {
        m |= mask::LOCK;
    }
    if down(VK_CONTROL) {
        m |= mask::CONTROL;
    }
    if down(VK_MENU) {
        m |= mask::ALT;
    }
    if info.is_key_up() {
        m |= mask::RELEASE;
    }
    if vkey == VK_CAPITAL.0 && !info.is_key_up() {
        // The engine expects Caps Lock to be reported before the lock state changes, but by
        // the time Windows sends the key the state has changed already.
        m ^= mask::LOCK;
    }
    let keycode = match translate(VIRTUAL_KEY(vkey), info) {
        Some(k) => k,
        None => character(vkey, info, state)?,
    };
    // weasel packs both into 16 bits each
    Some(KeyEvent { keycode: keycode & 0xffff, mask: m })
}

/// The character the key types on the current layout, ignoring Ctrl and Alt.
fn character(vkey: u16, info: KeyInfo, state: &[u8; 256]) -> Option<u32> {
    let mut table = *state;
    table[VK_CONTROL.0 as usize] = 0;
    table[VK_MENU.0 as usize] = 0;
    let mut buf = [0u16; 8];
    // The whole lParam goes in as the scan code, like the original: its low word is the repeat
    // count, so the "key is up" bit never gets set and releases translate as well.
    // Flag 4 (Windows 10 1607) leaves the dead-key state alone. The original passes 0, which
    // swallows a pending accent that belongs to the application.
    let n = unsafe { ToUnicodeEx(vkey as u32, info.0, &table, &mut buf, 4, None) };
    (n == 1).then_some(buf[0] as u32)
}

fn translate(vkey: VIRTUAL_KEY, info: KeyInfo) -> Option<u32> {
    Some(match vkey {
        VK_BACK => 0xff08,
        VK_TAB => 0xff09,
        VK_CLEAR => 0xff0b,
        VK_RETURN => {
            if info.is_extended() {
                0xff8d // keypad
            } else {
                0xff0d
            }
        }
        VK_SHIFT => {
            if info.scan_code() == 0x36 {
                0xffe2
            } else {
                0xffe1
            }
        }
        VK_CONTROL => {
            if info.is_extended() {
                0xffe4
            } else {
                0xffe3
            }
        }
        VK_MENU => 0xffe9,
        VK_PAUSE => 0xff13,
        VK_CAPITAL => sym::CAPS_LOCK,
        VK_KANA => 0xff27,
        VK_KANJI => 0xff21,
        VK_ESCAPE => 0xff1b,
        VK_CONVERT => 0xff23,
        VK_NONCONVERT => 0xff22,
        VK_SPACE => 0x20,
        VK_PRIOR => 0xff55,
        VK_NEXT => 0xff56,
        VK_END => 0xff57,
        VK_HOME => 0xff50,
        VK_LEFT => 0xff51,
        VK_UP => sym::UP,
        VK_RIGHT => 0xff53,
        VK_DOWN => sym::DOWN,
        VK_SELECT => 0xff60,
        VK_PRINT => 0xff61,
        VK_EXECUTE => 0xff62,
        VK_INSERT => 0xff63,
        VK_DELETE => 0xffff,
        VK_HELP => 0xff6a,
        VK_LWIN => 0xffe7,
        VK_RWIN => 0xffe8,
        VIRTUAL_KEY(n @ 0x60..=0x69) => 0xffb0 + (n as u32 - 0x60),
        VK_MULTIPLY => 0xffaa,
        VK_ADD => 0xffab,
        VK_SEPARATOR => 0xffac,
        VK_SUBTRACT => 0xffad,
        VK_DECIMAL => 0xffae,
        VK_DIVIDE => 0xffaf,
        VIRTUAL_KEY(n @ 0x70..=0x87) => 0xffbe + (n as u32 - 0x70),
        VK_NUMLOCK => 0xff7f,
        VK_SCROLL => 0xff14,
        VK_LSHIFT => 0xffe1,
        VK_RSHIFT => 0xffe2,
        VK_LCONTROL => 0xffe3,
        VK_RCONTROL => 0xffe4,
        VK_LMENU => 0xffe9,
        VK_RMENU => 0xffea,
        VK_OEM_AUTO | VK_OEM_ENLW => 0xff2a,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: u32 = 0xc000_0001;
    fn key(vk: VIRTUAL_KEY, lparam: u32, held: &[VIRTUAL_KEY]) -> Option<(u32, u32)> {
        let mut state = [0u8; 256];
        for h in held {
            state[h.0 as usize] = if *h == VK_CAPITAL { 1 } else { 0x80 };
        }
        convert(vk.0, KeyInfo(lparam), &state).map(|k| (k.keycode, k.mask))
    }

    /// The case labels of the original's `TranslateKeycode`, compared with the enum in
    /// `KeyEvent.h` by reading both files, so that a slip in either range shows up here.
    #[test]
    fn every_named_key_matches_the_original_source() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../upstream/weasel/");
        let header = std::fs::read_to_string(format!("{root}include/KeyEvent.h")).unwrap();
        let source = std::fs::read_to_string(format!("{root}WeaselTSF/KeyEvent.cpp")).unwrap();
        let value = |name: &str| -> u32 {
            let line = header.lines().find_map(|l| l.trim().strip_prefix(&format!("{name} = "))).unwrap();
            u32::from_str_radix(line.trim_start_matches("0x").split([',', ' ']).next().unwrap(), 16).unwrap()
        };
        let vk = |name: &str| -> VIRTUAL_KEY {
            let numbered = |prefix: &str, base: u16| {
                name.strip_prefix(prefix).and_then(|n| n.parse::<u16>().ok()).map(|n| VIRTUAL_KEY(base + n))
            };
            numbered("VK_NUMPAD", 0x60).or_else(|| numbered("VK_F", 0x6f)).unwrap_or_else(|| match name {
                "VK_BACK" => VK_BACK, "VK_TAB" => VK_TAB, "VK_CLEAR" => VK_CLEAR, "VK_MENU" => VK_MENU,
                "VK_PAUSE" => VK_PAUSE, "VK_CAPITAL" => VK_CAPITAL, "VK_KANA" => VK_KANA, "VK_KANJI" => VK_KANJI,
                "VK_ESCAPE" => VK_ESCAPE, "VK_CONVERT" => VK_CONVERT, "VK_NONCONVERT" => VK_NONCONVERT,
                "VK_SPACE" => VK_SPACE, "VK_PRIOR" => VK_PRIOR, "VK_NEXT" => VK_NEXT, "VK_END" => VK_END,
                "VK_HOME" => VK_HOME, "VK_LEFT" => VK_LEFT, "VK_UP" => VK_UP, "VK_RIGHT" => VK_RIGHT,
                "VK_DOWN" => VK_DOWN, "VK_SELECT" => VK_SELECT, "VK_PRINT" => VK_PRINT, "VK_EXECUTE" => VK_EXECUTE,
                "VK_INSERT" => VK_INSERT, "VK_DELETE" => VK_DELETE, "VK_HELP" => VK_HELP, "VK_LWIN" => VK_LWIN,
                "VK_RWIN" => VK_RWIN, "VK_MULTIPLY" => VK_MULTIPLY, "VK_ADD" => VK_ADD,
                "VK_SEPARATOR" => VK_SEPARATOR, "VK_SUBTRACT" => VK_SUBTRACT, "VK_DECIMAL" => VK_DECIMAL,
                "VK_DIVIDE" => VK_DIVIDE, "VK_NUMLOCK" => VK_NUMLOCK, "VK_SCROLL" => VK_SCROLL,
                "VK_LSHIFT" => VK_LSHIFT, "VK_RSHIFT" => VK_RSHIFT, "VK_LCONTROL" => VK_LCONTROL,
                "VK_RCONTROL" => VK_RCONTROL, "VK_LMENU" => VK_LMENU, "VK_RMENU" => VK_RMENU,
                "VK_OEM_AUTO" => VK_OEM_AUTO, "VK_OEM_ENLW" => VK_OEM_ENLW,
                other => panic!("{other} is new in the original"),
            })
        };
        let mut checked = 0;
        let mut pending = None;
        for line in source.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix("case VK_").and_then(|l| l.strip_suffix(':')) {
                pending = Some(format!("VK_{name}"));
            } else if let (Some(name), Some(ret)) = (&pending, line.strip_prefix("return ibus::")) {
                assert_eq!(translate(vk(name), KeyInfo(1)), Some(value(ret.trim_end_matches(';'))), "{name}");
                checked += 1;
                pending = None;
            } else if line.contains('{') {
                pending = None; // the three keys that look at lParam, tested below
            }
        }
        assert!(checked > 70, "only {checked} keys found");
    }

    #[test]
    fn keys_that_depend_on_the_message() {
        assert_eq!(key(VK_RETURN, 0x001c_0001, &[]), Some((0xff0d, 0)));
        assert_eq!(key(VK_RETURN, 0x011c_0001, &[]), Some((0xff8d, 0)));
        assert_eq!(key(VK_SHIFT, 0x002a_0001, &[VK_SHIFT]), Some((0xffe1, mask::SHIFT)));
        assert_eq!(key(VK_SHIFT, 0x0036_0001, &[VK_SHIFT]), Some((0xffe2, mask::SHIFT)));
        assert_eq!(key(VK_SHIFT, UP | 0x002a_0000, &[]), Some((0xffe1, mask::RELEASE)));
        assert_eq!(key(VK_CONTROL, 0x011d_0001, &[VK_CONTROL]), Some((0xffe4, mask::CONTROL)));
    }

    #[test]
    fn caps_lock_is_reported_before_it_takes_effect() {
        // switching on: Windows already shows the light as on
        assert_eq!(key(VK_CAPITAL, 0x003a_0001, &[VK_CAPITAL]), Some((sym::CAPS_LOCK, 0)));
        assert_eq!(key(VK_CAPITAL, 0x003a_0001, &[]), Some((sym::CAPS_LOCK, mask::LOCK)));
        assert_eq!(key(VK_CAPITAL, UP | 0x003a_0000, &[VK_CAPITAL]), Some((sym::CAPS_LOCK, mask::LOCK | mask::RELEASE)));
    }

    #[test]
    fn space_and_backspace_are_keysyms_not_characters() {
        // ToUnicodeEx would give U+0008 for Backspace, which the engine does not know
        assert_eq!(key(VK_BACK, 0x000e_0001, &[]), Some((0xff08, 0)));
        assert_eq!(key(VK_SPACE, 0x0039_0001, &[]), Some((0x20, 0)));
        assert_eq!(key(VK_SPACE, 0x0039_0001, &[VK_CONTROL]), Some((0x20, mask::CONTROL)));
        assert_eq!(key(VK_SPACE, UP | 0x0039_0000, &[]), Some((0x20, mask::RELEASE)));
    }

    #[test]
    fn characters_follow_shift_and_ignore_control() {
        let a = VIRTUAL_KEY(b'A' as u16);
        assert_eq!(key(a, 0x001e_0001, &[]), Some((b'a' as u32, 0)));
        assert_eq!(key(a, 0x001e_0001, &[VK_SHIFT]), Some((b'A' as u32, mask::SHIFT)));
        // Ctrl+A arrives as a letter with a modifier, not as U+0001
        assert_eq!(key(a, 0x001e_0001, &[VK_CONTROL]), Some((b'a' as u32, mask::CONTROL)));
        // releases translate too, otherwise the engine never sees them
        assert_eq!(key(a, UP | 0x001e_0000, &[]), Some((b'a' as u32, mask::RELEASE)));
        assert_eq!(key(VK_VOLUME_UP, 0x0130_0001, &[]), None);
    }
}
