// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What went wrong, for the user who opens the log folder. One file per run, created with the
//! first line, so that an uneventful run leaves nothing behind.
use crate::place::LOG_NAME;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// A component that complains at every key must not fill the disk.
const MAX_BYTES: usize = 4 << 20;

pub struct Log {
    dir: PathBuf,
    file: Mutex<Option<(File, usize)>>,
}

fn now() -> SYSTEMTIME {
    unsafe { GetLocalTime() }
}
fn day(t: &SYSTEMTIME) -> String {
    format!("{:04}{:02}{:02}", t.wYear, t.wMonth, t.wDay)
}

impl Log {
    pub fn new(dir: &Path) -> Log {
        Log { dir: dir.to_path_buf(), file: Mutex::new(None) }
    }

    pub fn write(&self, message: &str) {
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let t = now();
        if guard.is_none() {
            let _ = std::fs::create_dir_all(&self.dir);
            let name = format!(
                "{LOG_NAME}.INFO.{}-{:02}{:02}{:02}.{}.log",
                day(&t),
                t.wHour,
                t.wMinute,
                t.wSecond,
                std::process::id()
            );
            *guard = File::options().append(true).create(true).open(self.dir.join(name)).ok().map(|f| (f, 0));
        }
        if let Some((file, written)) = guard.as_mut().filter(|f| f.1 < MAX_BYTES) {
            let line = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}\r\n",
                t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, message
            );
            *written += line.len();
            let _ = file.write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_on_demand() {
        let dir = std::env::temp_dir().join(format!("weasel-rs-log-test-{}", std::process::id()));
        let log = Log::new(&dir);
        assert!(!dir.exists(), "nothing to say, no file");
        log.write("something happened");
        let names: Vec<_> =
            std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        // the deployer removes the ones of earlier days by this pattern
        assert!(names[0].starts_with(LOG_NAME) && names[0].ends_with(".log"), "{names:?}");
        let text = std::fs::read_to_string(dir.join(&names[0])).unwrap();
        assert!(text.contains("something happened"), "{text}");
        drop(log);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
