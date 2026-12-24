// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use std::io::Write;

/// `UserDbValue`: commits, decayed frequency estimate, last-used tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Value {
    pub commits: i32,
    pub dee: f64,
    pub tick: u64,
}

impl Value {
    /// `UserDbValue::Unpack` on a fresh value; `None` where C++ returns false.
    pub fn parse(s: &[u8]) -> Option<Value> {
        let mut v = Value::default();
        v.unpack(s).then_some(v)
    }

    /// `UserDbValue::Unpack`. On failure the fields read before the bad one
    /// stay set, which is what every librime caller goes on to use.
    pub fn unpack(&mut self, s: &[u8]) -> bool {
        for field in s.split(|&b| b == b' ') {
            let Some(eq) = field.iter().position(|&b| b == b'=') else {
                continue;
            };
            let v = &field[eq + 1..];
            match &field[..eq] {
                b"c" => match stoi(v) {
                    Some(c) => self.commits = c,
                    None => return false,
                },
                b"d" => match stod(v) {
                    // std::min(10000.0, x) yields 10000 for NaN
                    Stod::Ok(d) => self.dee = if d < 10000.0 { d } else { 10000.0 },
                    Stod::Range => self.dee = 0.0,
                    Stod::Invalid => return false,
                },
                b"t" => match stoul(v) {
                    Some(t) => self.tick = t,
                    None => return false,
                },
                _ => {}
            }
        }
        true
    }

    /// `UserDbValue::Pack`.
    pub fn format(&self) -> String {
        let mut out = Vec::with_capacity(32);
        self.format_into(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    pub(crate) fn format_into(&self, out: &mut Vec<u8>) {
        // writing into a Vec cannot fail
        let _ = write!(out, "c={} d=", self.commits);
        format_g(self.dee, out);
        let _ = write!(out, " t={}", self.tick);
    }

    /// The value as it reads back after being stored: `dee` keeps 6 digits.
    pub fn as_stored(mut self) -> Value {
        if let Some(d) = six_digits(self.dee) {
            self.dee = d;
        } else if self.dee != 0.0 {
            let mut s = Vec::with_capacity(16);
            format_g(self.dee, &mut s);
            self.dee = match stod(&s) {
                Stod::Ok(d) if d < 10000.0 => d,
                Stod::Ok(_) => 10000.0,
                _ => 0.0,
            };
        }
        self
    }
}

/// The number that `%g` and reading it again make of `d`, for usual numbers that are not close
/// to the middle between two results.
fn six_digits(d: f64) -> Option<f64> {
    const LIMITS: [(f64, f64); 7] = [(1e2, 1e3), (1e1, 1e4), (1e0, 1e5), (1e-1, 1e6), (1e-2, 1e7), (1e-3, 1e8), (1e-4, 1e9)];
    if d >= 1e3 {
        return None;
    }
    let scale = LIMITS.iter().find(|l| d >= l.0)?.1;
    let scaled = d * scale; // off by less than 1e-9
    let whole = scaled.trunc();
    let rest = scaled - whole;
    // both are exact, so the division is rounded as if from the decimal number
    ((rest - 0.5).abs() > 1e-6).then(|| (whole + (rest > 0.5) as u8 as f64) / scale)
}
#[cfg(test)]
#[test]
fn six_digits_like_printf() {
    let mut seed = 1u64;
    let mut quick = 0;
    for i in 0..400_000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let d = match i % 4 {
            0 => (seed >> 11) as f64 / (1u64 << 53) as f64 * 200.0,
            1 => ((seed >> 40) as f64 / 1000.0).exp2().recip(),
            2 => (seed >> 44) as f64 / 1024.0,
            _ => ((seed >> 50) as f64) / 100.0 + 0.000005 * (seed & 7) as f64,
        };
        let mut s = Vec::new();
        format_g(d, &mut s);
        let slow: f64 = std::str::from_utf8(&s).unwrap().parse().unwrap();
        if let Some(q) = six_digits(d) {
            quick += 1;
            assert_eq!(q.to_bits(), slow.to_bits(), "{d:?}");
        }
    }
    assert!(quick > 200_000, "{quick}");
}

/// C++ `ostream << double` with default flags, i.e. printf `%g`.
fn format_g(d: f64, out: &mut Vec<u8>) {
    if d == 0.0 {
        out.extend_from_slice(if d.is_sign_negative() { b"-0" } else { b"0" });
        return;
    }
    if !d.is_finite() {
        let s: &[u8] = match (d.is_nan(), d.is_sign_negative()) {
            (true, false) => b"nan",
            (true, true) => b"-nan(ind)",
            (false, false) => b"inf",
            (false, true) => b"-inf",
        };
        out.extend_from_slice(s);
        return;
    }
    let mut buf = [0u8; 40];
    let mut cur = std::io::Cursor::new(&mut buf[..]);
    let _ = write!(cur, "{d:.5e}");
    let len = cur.position() as usize;
    let sci = &buf[..len];
    let e = sci.iter().position(|&b| b == b'e').unwrap_or(len);
    let exp: i32 = std::str::from_utf8(&sci[(e + 1).min(len)..])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !(-4..6).contains(&exp) {
        out.extend_from_slice(trim_zeros(&sci[..e]));
        let sign = if exp < 0 { '-' } else { '+' };
        let _ = write!(out, "e{sign}{:02}", exp.unsigned_abs());
    } else {
        let start = out.len();
        let _ = write!(out, "{:.*}", (5 - exp) as usize, d);
        let kept = trim_zeros(&out[start..]).len();
        out.truncate(start + kept);
    }
}

/// Drops trailing fraction zeros and a then-bare decimal point.
fn trim_zeros(mut s: &[u8]) -> &[u8] {
    if s.contains(&b'.') {
        while let [rest @ .., b'0'] = s {
            s = rest;
        }
        if let [rest @ .., b'.'] = s {
            s = rest;
        }
    }
    s
}

/// Leading C whitespace and sign, as `strtol` and friends accept them.
fn sign_prefix(mut s: &[u8]) -> (bool, &[u8]) {
    while let [b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c, rest @ ..] = s {
        s = rest;
    }
    match s {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, s),
    }
}

/// Leading decimal digits; `None` if there are none or they exceed `limit`.
fn magnitude(s: &[u8], limit: u64) -> Option<u64> {
    let mut n = 0u64;
    let mut any = false;
    for &b in s.iter().take_while(|b| b.is_ascii_digit()) {
        any = true;
        n = n * 10 + u64::from(b - b'0');
        if n > limit {
            return None;
        }
    }
    any.then_some(n)
}

/// `std::stoi`: trailing junk is ignored.
pub(crate) fn stoi(s: &[u8]) -> Option<i32> {
    let (neg, rest) = sign_prefix(s);
    let n = magnitude(rest, if neg { 1 << 31 } else { (1 << 31) - 1 })? as i64;
    Some(if neg { -n } else { n } as i32)
}

/// `std::stoul` as built for Windows, where `unsigned long` is 32 bits.
pub(crate) fn stoul(s: &[u8]) -> Option<u64> {
    let (neg, rest) = sign_prefix(s);
    let n = magnitude(rest, u64::from(u32::MAX))? as u32;
    Some(u64::from(if neg { n.wrapping_neg() } else { n }))
}

enum Stod {
    Ok(f64),
    Range,
    Invalid,
}

/// `std::stod` as built for Windows: longest numeric prefix; overflow and
/// underflow all the way to zero are errors, denormals are kept.
fn stod(s: &[u8]) -> Stod {
    let (neg, s) = sign_prefix(s);
    let signed = |d: f64| if neg { -d } else { d };
    let starts = |w: &[u8]| s.len() >= w.len() && s[..w.len()].eq_ignore_ascii_case(w);
    if starts(b"inf") {
        return Stod::Ok(signed(f64::INFINITY));
    }
    if starts(b"nan") {
        return Stod::Ok(signed(f64::NAN));
    }
    if starts(b"0x") && s.get(2).is_some_and(u8::is_ascii_hexdigit) {
        return hex_float(&s[2..]).map_or(Stod::Range, |d| Stod::Ok(signed(d)));
    }
    let digits = |from: usize| s[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut end = digits(0);
    let mut mantissa = end;
    if s.get(end) == Some(&b'.') {
        let frac = digits(end + 1);
        mantissa += frac;
        end += 1 + frac;
    }
    if mantissa == 0 {
        return Stod::Invalid;
    }
    let nonzero = s[..end].iter().any(|b| (b'1'..=b'9').contains(b));
    if matches!(s.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let n = digits((end + 1 + sign).min(s.len()));
        if n > 0 {
            end += 1 + sign + n;
        }
    }
    match std::str::from_utf8(&s[..end])
        .ok()
        .and_then(|t| t.parse::<f64>().ok())
    {
        Some(d) if d.is_infinite() || (nonzero && d == 0.0) => Stod::Range,
        Some(d) => Stod::Ok(signed(d)),
        None => Stod::Invalid,
    }
}

fn hex_float(s: &[u8]) -> Option<f64> {
    let mut m = 0f64;
    let mut scale = 0i32;
    let mut dot = false;
    let mut i = 0;
    while let Some(&b) = s.get(i) {
        match (b as char).to_digit(16) {
            Some(h) => {
                m = m * 16.0 + f64::from(h);
                if dot {
                    scale = scale.saturating_sub(4);
                }
            }
            None if b == b'.' && !dot => dot = true,
            None => break,
        }
        i += 1;
    }
    if matches!(s.get(i), Some(b'p' | b'P')) {
        let (neg, rest) = sign_prefix(&s[i + 1..]);
        if let Some(e) = magnitude(rest, 100_000) {
            scale = scale.saturating_add(if neg { -(e as i32) } else { e as i32 });
        }
    }
    let d = m * 2f64.powi(scale);
    d.is_finite().then_some(d)
}
