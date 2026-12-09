//! `FLOAT64` text: BigQuery's printed forms and its parser.

const DOUBLE_PRECISION_CHECK_MAX: f64 = f64::MAX / 1.000000000000001;

/// The shortest of C's `%.15g` and `%.17g` forms of `d` that reads back as
/// `d`; non-finite values print as `inf`, `-inf` and `nan`.
///
/// ```
/// use bigquerysql::encoding::double::render;
///
/// assert_eq!(render(0.1), "0.1");
/// assert_eq!(render(1.0 / 3.0), "0.33333333333333331");
/// assert_eq!(render(1e15), "1e+15");
/// ```
pub fn render(d: f64) -> String {
    let mut out = String::with_capacity(24);
    if d.abs() <= DOUBLE_PRECISION_CHECK_MAX {
        write_g(&mut out, d, 15, false, false);
        if out.parse::<f64>() == Ok(d) {
            return out;
        }
        out.clear();
    }
    write_g(&mut out, d, 17, false, false);
    out
}

/// `NaN`, `Infinity` or `-Infinity` for a non-finite `d`, as BigQuery's JSON
/// output spells them; otherwise what `finite` returns.
pub fn render_non_finite_or(d: f64, finite: impl FnOnce() -> String) -> String {
    if d.is_nan() {
        "NaN".to_owned()
    } else if d == f64::INFINITY {
        "Infinity".to_owned()
    } else if d == f64::NEG_INFINITY {
        "-Infinity".to_owned()
    } else {
        finite()
    }
}

/// C's `%g` form of `x` (six significant digits), as BigQuery's error
/// messages print doubles.
pub fn six_digits(x: f64) -> String {
    format_g(x, 6, false, false)
}

/// C's `%.{precision}g` form of `x`: `keep_trailing_zeros` adds the `#` flag
/// and `upper_case` selects `%G`.
pub fn format_g(x: f64, precision: usize, keep_trailing_zeros: bool, upper_case: bool) -> String {
    let mut out = String::new();
    write_g(&mut out, x, precision, keep_trailing_zeros, upper_case);
    out
}

fn write_g(
    out: &mut String,
    x: f64,
    precision: usize,
    keep_trailing_zeros: bool,
    upper_case: bool,
) {
    use std::fmt::Write;
    const INFALLIBLE: &str = "writing to a String cannot fail";
    if !x.is_finite() {
        out.push_str(match (x.is_nan(), x < 0.0, upper_case) {
            (true, _, false) => "nan",
            (true, _, true) => "NAN",
            (false, true, false) => "-inf",
            (false, true, true) => "-INF",
            (false, false, false) => "inf",
            (false, false, true) => "INF",
        });
        return;
    }
    let p = precision.max(1);
    let start = out.len();
    write!(out, "{:.*e}", p - 1, x).expect(INFALLIBLE);
    let epos = start
        + out[start..]
            .find('e')
            .expect("`{:e}` on a finite f64 always writes an exponent");
    let exp: i32 = out[epos + 1..]
        .parse()
        .expect("`{:e}` on a finite f64 writes a decimal exponent");
    if exp < -4 || exp >= p as i32 {
        out.truncate(epos);
        finish_fraction(out, start, keep_trailing_zeros);
        out.push(if upper_case { 'E' } else { 'e' });
        out.push(if exp < 0 { '-' } else { '+' });
        write!(out, "{:02}", exp.unsigned_abs()).expect(INFALLIBLE);
    } else {
        out.truncate(start);
        write!(out, "{x:.*}", (p as i32 - 1 - exp).max(0) as usize).expect(INFALLIBLE);
        finish_fraction(out, start, keep_trailing_zeros);
    }
}

fn finish_fraction(out: &mut String, start: usize, keep_trailing_zeros: bool) {
    let has_a_point = out[start..].contains('.');
    if keep_trailing_zeros {
        if !has_a_point {
            out.push('.');
        }
    } else if has_a_point {
        out.truncate(out.trim_end_matches('0').len());
        if out.ends_with('.') {
            out.pop();
        }
    }
}

/// Parses `s` as `CAST(s AS FLOAT64)` does.
///
/// Accepts ASCII whitespace around an optional sign and a decimal number with
/// an optional exponent, a `0x` hexadecimal number with an optional fraction
/// and `p` exponent, `inf`, `infinity`, `nan` or `nan(...)` in any case.
/// Magnitudes past the range round to infinity or zero. `None` means `s` is
/// none of these.
pub fn parse(s: &str) -> Option<f64> {
    let text = super::trim_ascii_space(s);
    if text.is_empty() {
        return None;
    }
    let text = match text.strip_prefix('+') {
        Some(rest) if rest.is_empty() || rest.starts_with(['-', '+']) => return None,
        Some(rest) => rest,
        None => text,
    };
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let b = body.as_bytes();
    if b.len() >= 2 && b[0] == b'0' && (b[1] == b'x' || b[1] == b'X') {
        return parse_hexadecimal(&b[2..], negative);
    }
    if b.len() >= 3 && b[..3].eq_ignore_ascii_case(b"nan") {
        let rest = &body[3..];
        if !rest.is_empty() {
            let payload = rest
                .strip_prefix('(')
                .and_then(|inner| inner.strip_suffix(')'));
            return match payload {
                Some(chars) if chars.bytes().all(is_nan_char) => {
                    Some(if negative { -f64::NAN } else { f64::NAN })
                }
                _ => None,
            };
        }
    }
    text.parse::<f64>().ok()
}

const HEX_MANTISSA_DIGITS_MAX: usize = 15;
const HEX_DIGIT_LIMIT: usize = 12_500_000;
const DECIMAL_EXPONENT_DIGITS_MAX: usize = 9;
const TARGET_MANTISSA_BITS: i64 = 53;
const MAX_EXPONENT: i64 = 971;
const MIN_NORMAL_EXPONENT: i64 = -1074;

fn parse_hexadecimal(b: &[u8], negative: bool) -> Option<f64> {
    let mut i = 0;
    while i < b.len() && b[i] == b'0' {
        i += 1;
    }
    let mut mantissa = 0u64;
    let mut inexact = false;
    let pre = consume_digits::<16>(
        b,
        &mut i,
        HEX_MANTISSA_DIGITS_MAX,
        &mut mantissa,
        &mut inexact,
    );
    if pre >= HEX_DIGIT_LIMIT {
        return None;
    }
    let mut exponent_adjustment = 0i64;
    let digits_left = if pre > HEX_MANTISSA_DIGITS_MAX {
        exponent_adjustment = (pre - HEX_MANTISSA_DIGITS_MAX) as i64;
        0
    } else {
        HEX_MANTISSA_DIGITS_MAX - pre
    };
    if i < b.len() && b[i] == b'.' {
        i += 1;
        if mantissa == 0 {
            let zeros_begin = i;
            while i < b.len() && b[i] == b'0' {
                i += 1;
            }
            let zeros = i - zeros_begin;
            if zeros >= HEX_DIGIT_LIMIT {
                return None;
            }
            exponent_adjustment -= zeros as i64;
        }
        let post = consume_digits::<16>(b, &mut i, digits_left, &mut mantissa, &mut inexact);
        if post >= HEX_DIGIT_LIMIT {
            return None;
        }
        exponent_adjustment -= post.min(digits_left) as i64;
    }
    if i == 0 || (i == 1 && b[0] == b'.') {
        return None;
    }
    if inexact {
        mantissa |= 1;
    }

    let exponent_begin = i;
    let mut literal_exponent = 0i64;
    if i < b.len() && (b[i] == b'p' || b[i] == b'P') {
        i += 1;
        let mut negative_exponent = false;
        if i < b.len() && b[i] == b'-' {
            negative_exponent = true;
            i += 1;
        } else if i < b.len() && b[i] == b'+' {
            i += 1;
        }
        let mut written = 0u64;
        let mut dropped = false;
        let digits = consume_digits::<10>(
            b,
            &mut i,
            DECIMAL_EXPONENT_DIGITS_MAX,
            &mut written,
            &mut dropped,
        );
        if digits == 0 {
            i = exponent_begin;
        } else {
            let written = written as i64;
            literal_exponent = if negative_exponent { -written } else { written };
        }
    }
    if i != b.len() {
        return None;
    }

    if mantissa == 0 {
        return Some(if negative { -0.0 } else { 0.0 });
    }
    let exponent = literal_exponent + 4 * exponent_adjustment;
    let mantissa_width = i64::from(u64::BITS - mantissa.leading_zeros());
    let shift = (mantissa_width - TARGET_MANTISSA_BITS).max(MIN_NORMAL_EXPONENT - exponent);
    let mut exponent = exponent + shift;
    let mut mantissa = shift_right_and_round(u128::from(mantissa), shift);
    if mantissa == 1u64 << TARGET_MANTISSA_BITS {
        mantissa >>= 1;
        exponent += 1;
    }
    if exponent > MAX_EXPONENT {
        return Some(if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if mantissa == 0 {
        return Some(if negative { -0.0 } else { 0.0 });
    }
    Some(make_double(mantissa, exponent, negative))
}

fn consume_digits<const BASE: u32>(
    b: &[u8],
    i: &mut usize,
    max_digits: usize,
    out: &mut u64,
    dropped_nonzero_digit: &mut bool,
) -> usize {
    let start = *i;
    while *out == 0 && *i < b.len() && b[*i] == b'0' {
        *i += 1;
    }
    let significant_end = b.len().min(*i + max_digits);
    while *i < significant_end {
        let Some(digit) = char::from(b[*i]).to_digit(BASE) else {
            break;
        };
        *out = *out * u64::from(BASE) + u64::from(digit);
        *i += 1;
    }
    while *i < b.len() && char::from(b[*i]).is_digit(BASE) {
        *dropped_nonzero_digit |= b[*i] != b'0';
        *i += 1;
    }
    *i - start
}

fn shift_right_and_round(value: u128, shift: i64) -> u64 {
    if shift <= 0 {
        return (value << shift.unsigned_abs()) as u64;
    }
    if shift >= 128 {
        return 0;
    }
    let shift = shift as u32;
    let shifted_bits = value & ((1u128 << shift) - 1);
    let halfway_point = 1u128 << (shift - 1);
    let value = value >> shift;
    let round_up =
        shifted_bits > halfway_point || (shifted_bits == halfway_point && value & 1 == 1);
    (value + u128::from(round_up)) as u64
}

fn make_double(mantissa: u64, exponent: i64, negative: bool) -> f64 {
    const MANTISSA_MASK: u64 = (1u64 << (TARGET_MANTISSA_BITS - 1)) - 1;
    let mut bits = u64::from(negative) << 63;
    let mantissa = if mantissa > MANTISSA_MASK {
        bits += ((exponent + 1023 + TARGET_MANTISSA_BITS - 1) as u64) << 52;
        mantissa & MANTISSA_MASK
    } else {
        mantissa
    };
    f64::from_bits(bits + mantissa)
}

fn is_nan_char(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_floats_use_googlesql_spelling() {
        let render = |f: f64| render_non_finite_or(f, || f.to_string());
        assert_eq!(render(f64::NAN), "NaN");
        assert_eq!(render(f64::INFINITY), "Infinity");
        assert_eq!(render(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(render(1.5), "1.5");
    }

    #[test]
    fn rendering_matches_the_reference_encoder() {
        #[rustfmt::skip]
        let cases = [
            (0.0, "0"), (-0.0, "-0"), (1.0, "1"), (-1.0, "-1"), (0.5, "0.5"), (0.1, "0.1"),
            (0.3, "0.3"), (1.5, "1.5"), (2.0, "2"), (1.0 / 3.0, "0.33333333333333331"),
            (1e14, "100000000000000"), (1e15, "1e+15"), (1e16, "1e+16"), (1e20, "1e+20"),
            (1e-4, "0.0001"), (1e-5, "1e-05"), (1e100, "1e+100"), (1e300, "1e+300"),
            (1e-300, "1e-300"), (f64::MAX, "1.7976931348623157e+308"),
            (9_007_199_254_740_993.0, "9007199254740992"), (5e-324, "4.94065645841247e-324"),
            (f64::INFINITY, "inf"), (f64::NEG_INFINITY, "-inf"), (f64::NAN, "nan"),
            (-f64::NAN, "nan"),
        ];
        for (d, want) in cases {
            assert_eq!(render(d), want, "rendering {d:?}");
        }
    }

    #[test]
    fn rendering_round_trips_every_value() {
        let mut state = 0x2026_0720_dead_beefu64;
        let mut seeded = [0.0f64, -0.0].into_iter();
        for _ in 0..200_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let d = seeded.next().unwrap_or_else(|| f64::from_bits(state));
            if !d.is_finite() {
                continue;
            }
            let s = render(d);
            assert_eq!(
                s.parse::<f64>().map(f64::to_bits),
                Ok(d.to_bits()),
                "{s} did not read back as {d:?}"
            );
        }
        assert!(seeded.next().is_none(), "both zeros must have been tested");
    }

    #[test]
    fn the_precision_guard_is_transcribed_but_cannot_change_an_answer() {
        let mut above = 0u32;
        for i in 0..64u64 {
            let d = f64::from_bits(f64::MAX.to_bits() - i);
            if d <= DOUBLE_PRECISION_CHECK_MAX {
                break;
            }
            assert_ne!(
                format_g(d, 15, false, false).parse::<f64>(),
                Ok(d),
                "the 15-digit spelling of {d:e} must not read back as itself"
            );
            assert_eq!(render(d), format_g(d, 17, false, false), "rendering {d:e}");
            above += 1;
        }
        assert_eq!(above, 10, "doubles above the guard");
    }

    #[test]
    fn the_style_boundary_reads_the_exponent_after_rounding() {
        let rule = "C99 7.21.6.1: let P be the precision (0 meaning 1) and X the decimal \
                    exponent the value would get from %e at precision P - 1. If P > X >= -4 \
                    the value renders in %f style with precision P - 1 - X, otherwise in %e \
                    style with precision P - 1; then, absent the # flag, trailing zeros go \
                    from the fraction and a bare trailing `.` goes with them. C's %e exponent \
                    always carries a sign and at least two digits, which is why 1e20 renders \
                    1e+20 and not Rust's 1e20. X is read back out of Rust's own {{:.*e}} \
                    rather than computed, so it is the exponent AFTER rounding -- the \
                    distinction C makes explicitly, and the whole content of this test";
        let flip_down = "9.9999e-5 rounds to 1e-4 at precision 4, so X becomes -4 and the style \
                         flips to %f. Computing X from the unrounded value answers 9.999e-05 \
                         here. ";
        let flip_up = "and the same flip upward: 999.9 rounds to 1000 at precision 3, so X \
                       becomes 3, which is no longer < P. ";
        let half_even = "Rust's float formatting rounds half to even, as C's printf does over \
                         the exact decimal expansion. ";
        #[rustfmt::skip]
        let cases = [
            (9.9999e-5, 15, "9.9999e-05", ""),
            (9.9999e-5, 5, "9.9999e-05", ""),
            (9.9999e-5, 4, "0.0001", flip_down),
            (9.9999e-5, 3, "0.0001", ""),
            (999.9, 3, "1e+03", flip_up),
            (999.4, 3, "999", ""),
            (1.5, 0, "2", "precision 0 means 1. "),
            (1.5, 1, "2", ""),
            (2.5, 1, "2", half_even),
        ];
        for (x, precision, want, note) in cases {
            assert_eq!(format_g(x, precision, false, false), want, "{note}{rule}");
        }
    }

    #[test]
    fn the_alternate_and_upper_case_flags_write_the_spellings_c_would() {
        let flag = "`keep_trailing_zeros` is C's `#` flag, which suppresses the trailing-zero \
                    strip in both styles and keeps a decimal point even where no digit \
                    follows it. Only FORMAT('%#g', ...) reaches it; the round-trip \
                    DOUBLE->STRING encoder is the no-flag path, which is the one \
                    differentially verified against C's snprintf. `upper_case` is C's %G";
        let non_finite = "the non-finite arm makes this total over every f64. Without it a NaN \
                          reaches the mantissa/exponent split, which reads an `e` out of {:e} \
                          output that NaN and inf do not carry, and the `expect` there aborts. \
                          `render` has no non-finite prologue of its own: NaN and both \
                          infinities reach this arm through it. ";
        #[rustfmt::skip]
        let cases = [
            (1.0, 6, false, false, "1", ""),
            (1.0, 6, true, false, "1.00000", ""),
            (1e20, 6, false, false, "1e+20", ""),
            (1e20, 6, true, false, "1.00000e+20", ""),
            (1.0, 1, true, false, "1.", ""),
            (1e20, 1, true, false, "1.e+20", ""),
            (0.5, 6, true, false, "0.500000", ""),
            (1e20, 6, false, true, "1E+20", ""),
            (1e20, 6, true, true, "1.00000E+20", ""),
            (f64::NAN, 6, false, true, "NAN", "C prints nan/inf for %g and NAN/INF for %G. "),
            (f64::NEG_INFINITY, 6, false, true, "-INF", ""),
            (f64::INFINITY, 6, false, false, "inf", non_finite),
            (f64::NAN, 6, false, false, "nan", ""),
            (-f64::NAN, 6, false, false, "nan", "a NaN is never signed; an infinity always is. "),
        ];
        for (d, precision, alternate, upper, want, note) in cases {
            assert_eq!(
                format_g(d, precision, alternate, upper),
                want,
                "{note}{flag}"
            );
        }
    }

    #[test]
    fn parsing_follows_simple_atod() {
        #[rustfmt::skip]
        let cases = [
            ("0.5", Some(0.5)), ("1.", Some(1.0)), (".5", Some(0.5)), ("5.e3", Some(5000.0)),
            ("-2.5e-3", Some(-0.0025)), ("-0", Some(-0.0)), ("0", Some(0.0)), ("0.5e1", Some(5.0)),
            ("+7", Some(7.0)), ("  1.5  ", Some(1.5)), ("\t-2\n", Some(-2.0)),
            ("inf", Some(f64::INFINITY)), ("Infinity", Some(f64::INFINITY)),
            ("-INF", Some(f64::NEG_INFINITY)), ("1e400", Some(f64::INFINITY)),
            ("1e1234567890", Some(f64::INFINITY)), ("1e-400", Some(0.0)), ("-0X1p3", Some(-8.0)),
            ("", None), ("   ", None), ("abc", None), ("1e", None), (".", None), ("1 2", None),
            ("1.5f", None), ("infinit", None), ("infinityx", None), ("nanx", None),
            ("nan(abc", None), ("nan(a)b", None), ("nan(a-b)", None), ("+0x", None),
            ("+-0", None), ("+", None), ("+ 1", None), ("-+1", None), ("+++1", None),
            ("++1", None), ("++1.5", None), ("++.5", None), ("++1e5", None), ("++inf", None),
            ("++infinity", None), ("++nan", None), ("  ++1  ", None),
            ("ab€", None), ("abé", None), ("абв", None), ("日本語", None), ("😀", None),
            ("1.é", None), ("12é", None), ("-éé", None), ("+éé", None), (" éé ", None),
            ("naé", None), ("nan(é)", None), ("iné", None), ("é", None), ("∞", None),
            ("１２３", None), ("nanµ", None),
        ];
        for (image, want) in cases {
            assert_eq!(parse(image), want, "{image:?}");
        }
        for image in ["nan", "NaN", "nan()", "nan(1_a)", "-nan(x)"] {
            assert!(matches!(parse(image), Some(v) if v.is_nan()), "{image:?}");
        }
    }

    #[test]
    fn hexadecimal_spellings_parse_as_the_live_service_converts_them() {
        #[rustfmt::skip]
        let cases = [
            ("0x10", Some(16.0)), ("0X1p3", Some(8.0)), ("0x1P3", Some(8.0)),
            ("+0x1p3", Some(8.0)), ("  0x1p3  ", Some(8.0)), ("-0x1.8p1", Some(-3.0)),
            ("0x.8", Some(0.5)), ("0x0", Some(0.0)), ("0xAp0", Some(10.0)),
            ("0x1 ", Some(1.0)), ("0x1.", Some(1.0)), ("0x1e", Some(30.0)),
            ("0x1.5e3", Some(1.367919921875)), ("0x0p999999999", Some(0.0)),
            ("0x1.fffffffffffffp1023", Some(f64::MAX)), ("0x1p-1074", Some(5e-324)),
            ("0x1p10000", Some(f64::INFINITY)),
            ("0x1.921fb54442d18p+1", Some(std::f64::consts::PI)),
            ("0x123456789abcdef1", Some(1.3117684674637903e18)),
            ("0x1p0000000000000000005", Some(32.0)), ("0x0000000000000000001", Some(1.0)),
            ("0x", None), ("0X", None), ("-0x", None), ("0xzz", None), ("0x1p", None),
            ("0xinf", None), ("0xnan", None), ("0x1p3x", None), ("0x.", None), ("0x.p1", None),
            ("0x_1", None), ("0x1p+", None), (".0x1", None), ("00x1", None),
        ];
        for (image, want) in cases {
            assert_eq!(parse(image), want, "{image:?}");
        }
        assert_eq!(
            parse("0x1.8p-1074"),
            Some(1e-323),
            "one and a half of the smallest subnormal is the tie that rounds up"
        );
        for (image, want) in [("0x1p-1075", 0.0f64), ("-0x1p-1075", -0.0f64)] {
            assert_eq!(
                parse(image).map(f64::to_bits),
                Some(want.to_bits()),
                "half of the smallest subnormal is a tie that rounds to even, sign and all: \
                 {image:?}"
            );
        }
    }

    #[test]
    fn a_run_of_hexadecimal_digits_past_the_reference_limit_is_rejected() {
        let mut image = "0x".to_owned();
        image.push_str(&"1".repeat(HEX_DIGIT_LIMIT - 1));
        assert!(parse(&image).is_some(), "one digit under the limit");
        image.push('1');
        assert_eq!(parse(&image), None, "at the limit");
        let mut fraction = "0x1.".to_owned();
        fraction.push_str(&"1".repeat(HEX_DIGIT_LIMIT));
        assert_eq!(parse(&fraction), None, "the limit applies after the point");
        let mut zeros = "0x.".to_owned();
        zeros.push_str(&"0".repeat(HEX_DIGIT_LIMIT));
        zeros.push('1');
        assert_eq!(
            parse(&zeros),
            None,
            "and to a run of leading fraction zeros"
        );
    }

    fn exact_decimal(mantissa: u128, exponent: i32) -> String {
        let mut limbs = Vec::new();
        let mut rest = mantissa;
        while rest > 0 {
            limbs.push((rest % 1_000_000_000) as u32);
            rest /= 1_000_000_000;
        }
        if limbs.is_empty() {
            limbs.push(0);
        }
        let multiply = |limbs: &mut Vec<u32>, by: u64| {
            let mut carry = 0u64;
            for limb in limbs.iter_mut() {
                let product = u64::from(*limb) * by + carry;
                *limb = (product % 1_000_000_000) as u32;
                carry = product / 1_000_000_000;
            }
            while carry > 0 {
                limbs.push((carry % 1_000_000_000) as u32);
                carry /= 1_000_000_000;
            }
        };
        let (factor, mut count) = if exponent >= 0 {
            (2u64, exponent)
        } else {
            (5u64, -exponent)
        };
        let chunk = factor.pow(9);
        while count >= 9 {
            multiply(&mut limbs, chunk);
            count -= 9;
        }
        if count > 0 {
            multiply(&mut limbs, factor.pow(count as u32));
        }
        let mut digits = limbs.last().expect("a limb").to_string();
        for limb in limbs.iter().rev().skip(1) {
            digits.push_str(&format!("{limb:09}"));
        }
        if exponent >= 0 {
            return digits;
        }
        let fraction = -exponent as usize;
        while digits.len() <= fraction {
            digits.insert(0, '0');
        }
        digits.insert(digits.len() - fraction, '.');
        digits
    }

    #[test]
    fn every_hexadecimal_image_rounds_the_way_an_exact_decimal_of_it_does() {
        let mut state = 0x2026_0819_0f10_a7c5u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..2_000 {
            let count = 1 + (next() % 17) as usize;
            let point = (next() % (count as u64 + 1)) as usize;
            let mut mantissa = 0u128;
            let mut image = String::from("0x");
            for index in 0..count {
                if index == point {
                    image.push('.');
                }
                let digit = (next() % 16) as u32;
                mantissa = mantissa * 16 + u128::from(digit);
                image.push(char::from_digit(digit, 16).expect("a hex digit"));
            }
            if point == count {
                image.push('.');
            }
            let written = (next() % 2201) as i32 - 1100;
            let mut exponent = -4 * (count - point) as i32;
            if next() % 4 > 0 {
                image.push_str(&format!("p{written}"));
                exponent += written;
            }
            let want = exact_decimal(mantissa, exponent)
                .parse::<f64>()
                .expect("an exact decimal expansion parses");
            assert_eq!(
                parse(&image).map(f64::to_bits),
                Some(want.to_bits()),
                "{image} is {want:e}"
            );
        }
    }
}
