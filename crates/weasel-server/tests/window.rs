// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The window of the real program: tips come, are drawn, go by themselves and disturb nobody.
//! In a sandbox it is not on the visible part of the desktop.
mod common;
use common::*;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use weasel_ipc::*;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, IsWindowVisible};

type Act = fn(&mut Typist);

/// Makes the server show one tip of each kind and calls `look` while it is on show.
fn each_tip(name: &str, mut look: impl FnMut(&'static str, HWND)) {
    let site = Site::with(name, &WEASEL.replace("time: 1200", "time: 600"));
    let server = Process::start(&site.place, &[]);
    let (mut t, _) = Typist::connect(&site.place.pipe, "notepad.exe");
    t.send(Request::UpdateInputPosition(Rect { left: 200, top: 200, right: 201, bottom: 220 }));
    let window = || windows_of(&server, "WeaselRsPanel.").first().copied();
    let is_visible = || window().is_some_and(|w| unsafe { IsWindowVisible(w) }.as_bool());
    wait_until("there is a window", || window().is_some());
    assert!(!is_visible(), "nothing to say yet");

    let steps: [(&str, Act); 4] = [
        ("option", |t| _ = t.key('t' as u32, CONTROL)),
        ("ascii", |t| _ = t.send(Request::TrayCommand(40013))),
        ("chinese", |t| _ = t.send(Request::TrayCommand(40014))),
        ("schema", |t| _ = t.key('g' as u32, CONTROL)),
    ];
    for (what, act) in steps {
        act(&mut t);
        wait_until("a tip", is_visible);
        let window = window().unwrap();
        look(what, window);
        assert_ne!(unsafe { GetForegroundWindow() }, window, "it takes the focus from somebody");
        wait_until("it goes by itself", || !is_visible());
    }
}

#[test]
fn tips_come_and_go() {
    let mut seen = Vec::new();
    each_tip("tips", |what, _| seen.push(what));
    assert_eq!(seen, ["option", "ascii", "chinese", "schema"]);
}

/// Leaves the pictures in `shots`, to be looked at.
#[test]
#[ignore = "needs a real display with Direct2D"]
fn tips_are_drawn() {
    let shots = scratch().join("shots");
    std::fs::create_dir_all(&shots).unwrap();
    let mut pictures = HashMap::new();
    each_tip("shots", |what, window| {
        std::thread::sleep(Duration::from_millis(150)); // until it is on the screen
        let p = capture(window);
        println!("{what}: {} x {}", p.width, p.height);
        p.save(&shots.join(format!("{what}.png")));
        pictures.insert(what, p);
    });
    const BORDER: u32 = 0x0078d7;
    let light = |p: u32| p == 0xffffff;
    let dark = |p: u32| p.to_be_bytes()[1..].iter().all(|c| *c < 0x70);

    let option = &pictures["option"];
    assert!(option.share(light) > 0.5, "the background");
    assert!((0.01..0.5).contains(&option.share(dark)), "the text: {}", option.share(dark));
    assert!(option.pixels.iter().filter(|p| **p & 0xffffff == BORDER).count() > 100, "the border");
    let (ascii, chinese) = (&pictures["ascii"], &pictures["chinese"]);
    assert!(ascii.share(|p| !light(p)) > 0.02 && chinese.share(|p| !light(p)) > 0.02, "icons");
    assert!(ascii.pixels != chinese.pixels, "one for each mode");
    assert!(pictures["schema"].share(|p| p == 0x202020) > 0.5, "the look of the other schema");
}

struct Picture {
    width: i32,
    height: i32,
    /// 0xAARRGGBB, top row first.
    pixels: Vec<u32>,
}

/// What the window shows, asked from the window itself.
fn capture(window: HWND) -> Picture {
    let mut rc = RECT::default();
    unsafe {
        GetWindowRect(window, &mut rc).unwrap();
        let (width, height) = (rc.right - rc.left, rc.bottom - rc.top);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, bitmap.into());
        // with what DirectComposition shows, too
        const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
        assert!(PrintWindow(window, dc, PW_RENDERFULLCONTENT).as_bool());
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(bits as *const u32, (width * height) as usize).to_vec();
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        Picture { width, height, pixels }
    }
}

impl Picture {
    /// The part of the pixels that `f` applies to, without the frame. The window is a bit larger than what one sees of
    /// it, because its size only takes certain steps; the rest stays empty.
    fn share(&self, f: impl Fn(u32) -> bool) -> f64 {
        const FRAME: i32 = 6;
        let at = |x: i32, y: i32| self.pixels[(y * self.width + x) as usize] & 0xffffff;
        let right = (0..self.width).rev().find(|&x| (0..self.height).any(|y| at(x, y) != 0)).unwrap_or(0);
        let bottom = (0..self.height).rev().find(|&y| (0..self.width).any(|x| at(x, y) != 0)).unwrap_or(0);
        let (mut hits, mut all) = (0, 0);
        for y in FRAME..=bottom - FRAME {
            for x in FRAME..=right - FRAME {
                all += 1;
                hits += f(at(x, y)) as i32;
            }
        }
        hits as f64 / all.max(1) as f64
    }

    /// Writes a PNG file without compression.
    fn save(&self, path: &Path) {
        let mut raw = Vec::new();
        for row in self.pixels.chunks(self.width as usize) {
            raw.push(0);
            row.iter().for_each(|p| raw.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
        }
        let crc = |data: &[u8]| {
            !data.iter().fold(!0u32, |c, b| {
                (0..8).fold(c ^ *b as u32, |c, _| if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 })
            })
        };
        let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), x| {
            let a = (a + *x as u32) % 65521;
            (a, (b + a) % 65521)
        });
        let mut z = vec![0x78, 1];
        let blocks = raw.chunks(0xffff).count();
        for (i, block) in raw.chunks(0xffff).enumerate() {
            z.push((i + 1 == blocks) as u8);
            z.extend((block.len() as u16).to_le_bytes());
            z.extend((!(block.len() as u16)).to_le_bytes());
            z.extend(block);
        }
        z.extend((b << 16 | a).to_be_bytes());
        let mut header = Vec::new();
        header.extend(self.width.to_be_bytes());
        header.extend(self.height.to_be_bytes());
        header.extend([8, 2, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        for (name, data) in [(b"IHDR", header), (b"IDAT", z), (b"IEND", Vec::new())] {
            let body = [&name[..], &data].concat();
            out.extend((data.len() as u32).to_be_bytes());
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        std::fs::write(path, out).unwrap();
    }
}
