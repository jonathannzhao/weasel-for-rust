// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The clock, the random numbers and the old encodings of the operating system.

/// `time(nullptr)`
pub fn unix_time() -> i64 {
    seconds(std::time::SystemTime::now())
}

/// Whole seconds since 1970, as `to_time_t` gives them.
pub fn seconds(t: std::time::SystemTime) -> i64 {
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

struct LocalTime {
    year: u16,
    /// From 1.
    month: u16,
    /// From 0, which is Sunday.
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
}

#[cfg(windows)]
fn local_time() -> LocalTime {
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: writes one SYSTEMTIME.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    LocalTime {
        year: t.wYear,
        month: t.wMonth,
        weekday: t.wDayOfWeek,
        day: t.wDay,
        hour: t.wHour,
        minute: t.wMinute,
        second: t.wSecond,
    }
}

/// The program runs on Windows. Elsewhere it is only tested, and UTC will do.
#[cfg(not(windows))]
fn local_time() -> LocalTime {
    let (days, rest) = (unix_time().div_euclid(86_400), unix_time().rem_euclid(86_400));
    // days since 0000-03-01, in eras of 400 years: the leap day comes last in each year
    let (era, day_of_era) = ((days + 719_468).div_euclid(146_097), (days + 719_468).rem_euclid(146_097));
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let march_based = (5 * day_of_year + 2) / 153;
    let month = if march_based < 10 { march_based + 3 } else { march_based - 9 };
    LocalTime {
        year: (year + era * 400 + i64::from(month <= 2)) as u16,
        month: month as u16,
        weekday: (days + 4).rem_euclid(7) as u16,
        day: (day_of_year - (153 * march_based + 2) / 5 + 1) as u16,
        hour: (rest / 3600) as u16,
        minute: (rest / 60 % 60) as u16,
        second: (rest % 60) as u16,
    }
}

/// Local time as `ctime` prints it, without the line break: "Thu Jan  1 12:00:00 2026".
pub fn ctime() -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let t = local_time();
    let day = DAYS[usize::from(t.weekday) % 7];
    let month = MONTHS[usize::from(t.month.wrapping_sub(1)) % 12];
    format!("{day} {month} {:2} {:02}:{:02}:{:02} {}", t.day, t.hour, t.minute, t.second, t.year)
}

/// Today as in the names of log files: ".20261223".
pub fn log_date() -> String {
    let t = local_time();
    format!(".{:04}{:02}{:02}", t.year, t.month, t.day)
}

#[cfg(windows)]
fn fill_random(b: &mut [u8; 16]) -> bool {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    // SAFETY: fills the 16 bytes of `b`; this generator needs no handle.
    unsafe { BCryptGenRandom(std::ptr::null_mut(), b.as_mut_ptr(), b.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) >= 0 }
}

#[cfg(not(windows))]
fn fill_random(b: &mut [u8; 16]) -> bool {
    use std::io::Read;
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(b)).is_ok()
}

/// A version 4 UUID like those of boost::uuids::random_generator.
pub fn random_uuid() -> String {
    let mut b = [0u8; 16];
    if !fill_random(&mut b) {
        // It never fails in practice. The hasher's keys come from the same source by another way.
        use std::hash::{BuildHasher, Hasher};
        for half in b.chunks_mut(8) {
            half.copy_from_slice(&std::hash::RandomState::new().build_hasher().finish().to_le_bytes());
        }
    }
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let u = random_uuid();
        assert_eq!(u.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        assert_eq!(u.as_bytes()[14], b'4');
        assert!(b"89ab".contains(&u.as_bytes()[19]));
        assert_ne!(u, random_uuid());
        let c = ctime();
        assert_eq!((c.len(), c.trim().len()), (24, 24), "{c}");
        assert!(c.ends_with(&log_date()[1..5]));
        // the date agrees with the clock to within the difference of a time zone
        let day: i64 = log_date()[7..].parse().expect("a day");
        assert!((1..=31).contains(&day));
    }
}

/// A text in the encoding that Chinese programs used before UTF-8. `None` if it is something else.
#[cfg(windows)]
pub fn from_gb18030(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    // GB18030, which not every system has, and GBK
    const PAGES: [u32; 2] = [54936, 936];
    let n = i32::try_from(bytes.len()).ok().filter(|n| *n > 0)?;
    PAGES.into_iter().find_map(|page| {
        // SAFETY: the first call only counts, the second one writes no more than there is room for.
        let units = unsafe {
            let len = MultiByteToWideChar(page, MB_ERR_INVALID_CHARS, bytes.as_ptr(), n, std::ptr::null_mut(), 0);
            let mut units = vec![0u16; usize::try_from(len).ok().filter(|n| *n > 0)?];
            (MultiByteToWideChar(page, MB_ERR_INVALID_CHARS, bytes.as_ptr(), n, units.as_mut_ptr(), len) == len).then_some(units)?
        };
        String::from_utf16(&units).ok()
    })
}
#[cfg(not(windows))]
pub fn from_gb18030(_: &[u8]) -> Option<String> {
    None
}
