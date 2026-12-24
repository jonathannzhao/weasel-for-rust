// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Text <-> number conversions with the exact leniency of the C runtime calls librime makes.

/// strto* see a C string: everything after an embedded NUL is invisible.
fn c_str(s: &str) -> &[u8] {
    let b = s.as_bytes();
    &b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]
}

fn skip_space(b: &[u8]) -> usize {
    b.iter().take_while(|c| matches!(c, b' ' | 9..=13)).count()
}

/// `strtoul(s, nullptr, 10)` with the 32-bit `unsigned long` of Windows: leading blanks and a sign are
/// accepted, garbage gives 0, overflow saturates.
pub(crate) fn strtoul10(s: &str) -> u32 {
    let b = c_str(s);
    let mut i = skip_space(b);
    let negative = b.get(i) == Some(&b'-');
    if matches!(b.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let mut v: u32 = 0;
    while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
        v = match v.checked_mul(10).and_then(|v| v.checked_add(u32::from(d - b'0'))) {
            Some(v) => v,
            None => return u32::MAX,
        };
        i += 1;
    }
    if negative { v.wrapping_neg() } else { v }
}

/// `ConfigValue::GetInt`: "0x.." as unsigned 32-bit hex if the whole text is hex, otherwise `std::stoi`,
/// which ignores whatever follows the digits ("30 seconds" is 30, and "0x1z" is 0).
pub(crate) fn parse_int(s: &str) -> Option<i32> {
    let b = c_str(s);
    if let Some(hex) = b.strip_prefix(b"0x")
        && hex.iter().all(u8::is_ascii_hexdigit)
        && !hex.is_empty()
    {
        let digits = hex.iter().filter_map(|&c| (c as char).to_digit(16));
        // strtoul returns ULONG_MAX on overflow, and that is then narrowed to int.
        let v = digits.fold(0u64, |v, d| (v << 4 | u64::from(d)).min(1 << 40));
        return Some(u32::try_from(v).unwrap_or(u32::MAX) as i32);
    }
    let mut i = skip_space(b);
    let negative = b.get(i) == Some(&b'-');
    if matches!(b.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let v = b[i..i + digits].iter().fold(0i64, |v, d| (v * 10 + i64::from(d - b'0')).min(1 << 40));
    i32::try_from(if negative { -v } else { v }).ok()
}

/// `std::stod`: the longest valid prefix, nothing if there is none or if it is out of range.
pub(crate) fn parse_double(s: &str) -> Option<f64> {
    let b = c_str(s);
    let start = skip_space(b);
    let mut i = start;
    let negative = b.get(i) == Some(&b'-');
    if matches!(b.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let sign = if negative { -1.0 } else { 1.0 };
    let rest = &b[i..];
    let starts = |word: &[u8]| rest.len() >= word.len() && rest[..word.len()].eq_ignore_ascii_case(word);
    if starts(b"inf") {
        return Some(sign * f64::INFINITY);
    }
    if starts(b"nan") {
        return Some(f64::NAN);
    }
    if starts(b"0x")
        && let Some((v, mantissa_is_zero)) = parse_hex_double(&rest[2..])
    {
        return (v.is_finite() && (v != 0.0 || mantissa_is_zero)).then_some(sign * v);
    }
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let int_digits = digits(i);
    let mut end = i + int_digits;
    let mut frac_digits = 0;
    if b.get(end) == Some(&b'.') {
        frac_digits = digits(end + 1);
        if int_digits + frac_digits > 0 {
            end += 1 + frac_digits;
        }
    }
    if int_digits + frac_digits == 0 {
        return None;
    }
    let mantissa_is_zero = b[i..end].iter().all(|c| matches!(c, b'0' | b'.'));
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let signed = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let n = digits(end + 1 + signed);
        if n > 0 {
            end += 1 + signed + n;
        }
    }
    let v: f64 = std::str::from_utf8(&b[start..end]).ok()?.parse().ok()?;
    // stod throws out_of_range for overflow and for underflow to zero.
    (v.is_finite() && (v != 0.0 || mantissa_is_zero)).then_some(v)
}

/// Hexadecimal floating point after the "0x", and whether all digits are zero; `None` when there are none.
fn parse_hex_double(b: &[u8]) -> Option<(f64, bool)> {
    let (mut mantissa, mut exponent, mut sticky, mut any, mut dot) = (0u64, 0i32, false, false, false);
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'.' && !dot {
            dot = true;
        } else if let Some(d) = (c as char).to_digit(16) {
            any = true;
            if mantissa >> 59 == 0 {
                mantissa = mantissa << 4 | u64::from(d);
                exponent -= if dot { 4 } else { 0 };
            } else {
                sticky |= d != 0;
                exponent = exponent.saturating_add(if dot { 0 } else { 4 });
            }
        } else {
            break;
        }
        i += 1;
    }
    if !any {
        return None;
    }
    if matches!(b.get(i), Some(b'p' | b'P')) {
        let negative = b.get(i + 1) == Some(&b'-');
        let from = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let digits = b[from.min(b.len())..].iter().take_while(|c| c.is_ascii_digit());
        let e = digits.fold(0i32, |e, d| (e * 10 + i32::from(d - b'0')).min(100_000));
        exponent = exponent.saturating_add(if negative { -e } else { e });
    }
    if mantissa == 0 {
        return Some((0.0, true));
    }
    let mut value = (mantissa | u64::from(sticky)) as f64;
    // In steps that are exact, because 2^-1070 is not the inverse of anything finite.
    while value != 0.0 && value.is_finite() && exponent != 0 {
        let step = exponent.clamp(-1000, 1000);
        value *= 2f64.powi(step);
        exponent -= step;
    }
    Some((value, false))
}

/// `std::to_string(double)`, i.e. printf("%f").
pub(crate) fn format_double(d: f64) -> String {
    if d.is_nan() {
        return "nan".to_string();
    }
    format!("{d:.6}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_follow_stoi_and_strtoul() {
        for (text, expected) in [
            ("0x1c", Some(28)),
            ("0xffffffff", Some(-1)),
            ("0x123456789", Some(-1)),
            ("0x1cz", Some(0)),
            ("0x", Some(0)),
            ("0X1C", Some(0)),
            ("1234", Some(1234)),
            ("-7", Some(-7)),
            ("+7", Some(7)),
            (" 42", Some(42)),
            ("30 seconds", Some(30)),
            ("1.9", Some(1)),
            ("2147483647", Some(i32::MAX)),
            ("-2147483648", Some(i32::MIN)),
            ("2147483648", None),
            ("99999999999999999999999999", None),
            ("", None),
            ("-", None),
            ("abc", None),
        ] {
            assert_eq!(parse_int(text), expected, "{text:?}");
        }
    }

    #[test]
    fn doubles_follow_stod() {
        for (text, expected) in [
            ("12.0625", Some(12.0625)),
            ("10.111", Some(10.111)),
            ("1.", Some(1.0)),
            (".5", Some(0.5)),
            ("-1e3", Some(-1000.0)),
            ("1e", Some(1.0)),
            ("2.5em", Some(2.5)),
            ("0x1c", Some(28.0)),
            ("0x1.8p1", Some(3.0)),
            ("0xz", Some(0.0)),
            ("1e999", None),
            ("1e-999", None),
            ("0e-999", Some(0.0)),
            (".", None),
            ("", None),
            ("x", None),
        ] {
            assert_eq!(parse_double(text), expected, "{text:?}");
        }
        assert_eq!(parse_double("infinity"), Some(f64::INFINITY));
        assert!(parse_double("nan").is_some_and(f64::is_nan));
    }

    #[test]
    fn doubles_print_like_percent_f() {
        assert_eq!(format_double(0.1), "0.100000");
        assert_eq!(format_double(-2.0), "-2.000000");
        assert_eq!(format_double(1e20), "100000000000000000000.000000");
    }

    #[test]
    fn list_indices_follow_strtoul() {
        for (text, expected) in
            [("12", 12), ("", 0), ("abc", 0), (" 3", 3), ("-1", u32::MAX), ("99999999999", u32::MAX)]
        {
            assert_eq!(strtoul10(text), expected, "{text:?}");
        }
    }
}
