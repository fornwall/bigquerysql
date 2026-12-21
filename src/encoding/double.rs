//! `FLOAT64` text: BigQuery's printed forms and its parser.

use super::{split_sign, strip_hex_prefix, trim_ascii_space};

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
    write_g(&mut out, d, 15, false, false);
    if out.parse() != Ok(d) {
        out.clear();
        write_g(&mut out, d, 17, false, false);
    }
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

/// The integers whose product `mantissa * 2^exponent` is the finite `value.abs()`.
pub(super) fn decompose(value: f64) -> (u64, i32) {
    let bits = value.abs().to_bits();
    let fraction = bits & ((1 << 52) - 1);
    match (bits >> 52) as i32 {
        0 => (fraction, MIN_EXPONENT as i32),
        biased => (fraction | (1 << 52), biased - 1075),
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
    let (negative, unsigned) = split_sign(trim_ascii_space(s));
    if unsigned.starts_with(['+', '-']) {
        return None;
    }
    let is_nan_payload = |text: &str| {
        text.strip_suffix(')')
            .is_some_and(|text| text.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()))
    };
    let magnitude = if let Ok(decimal) = unsigned.parse() {
        decimal
    } else if let Some(digits) = strip_hex_prefix(unsigned) {
        parse_hexadecimal(digits)?
    } else {
        let (nan, payload) = unsigned.split_once('(')?;
        if !nan.eq_ignore_ascii_case("nan") || !is_nan_payload(payload) {
            return None;
        }
        f64::NAN
    };
    Some(if negative { -magnitude } else { magnitude })
}

/// BigQuery rejects numbers with this many hexadecimal digits before or after the point.
const HEX_DIGIT_LIMIT: usize = 12_500_000;
const MIN_EXPONENT: i64 = -1074;
const MAX_EXPONENT: i64 = 971;

fn parse_hexadecimal(text: &str) -> Option<f64> {
    let (digits, mut exponent) = match text.split_once(['p', 'P']) {
        Some((digits, exponent)) => (digits, parse_binary_exponent(exponent)?),
        None => (text, 0),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let whole = whole.trim_start_matches('0');
    let significant_fraction = match whole {
        "" => fraction.trim_start_matches('0'),
        _ => fraction,
    };
    let leading_zeros = fraction.len() - significant_fraction.len();
    if whole
        .len()
        .max(leading_zeros)
        .max(significant_fraction.len())
        >= HEX_DIGIT_LIMIT
    {
        return None;
    }

    let mut mantissa = 0_u64;
    let mut inexact = false;
    for (index, digit) in whole.chars().chain(fraction.chars()).enumerate() {
        let digit = u64::from(digit.to_digit(16)?);
        let has_room = mantissa < 1 << 56;
        if has_room {
            mantissa = mantissa * 16 + digit;
        } else {
            inexact |= digit != 0;
        }
        match index < whole.len() {
            true if !has_room => exponent += 4,
            false if has_room => exponent -= 4,
            _ => {}
        }
    }
    if mantissa == 0 {
        return Some(0.0);
    }
    mantissa |= u64::from(inexact);

    let width = i64::from(u64::BITS - mantissa.leading_zeros());
    let shift = (width - 53).max(MIN_EXPONENT - exponent);
    exponent += shift;
    if exponent > MAX_EXPONENT {
        return Some(f64::INFINITY);
    }
    let mantissa = match shift {
        ..=0 => mantissa << -shift,
        1..64 => {
            let half = 1 << (shift - 1);
            let dropped = mantissa & (2 * half - 1);
            let kept = mantissa >> shift;
            kept + u64::from(dropped > half || (dropped == half && kept & 1 == 1))
        }
        _ => 0,
    };
    // The leading bit of a normal mantissa carries into the biased exponent.
    let exponent_bits = ((exponent - MIN_EXPONENT) as u64) << 52;
    Some(f64::from_bits(exponent_bits + mantissa))
}

fn parse_binary_exponent(text: &str) -> Option<i64> {
    let (negative, digits) = split_sign(text);
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    // More than enough to round any mantissa to zero or infinity.
    let exponent = digits.parse().unwrap_or(i64::MAX).min(999_999_999);
    Some(if negative { -exponent } else { exponent })
}

#[cfg(test)]
mod tests {
    use super::super::random_numbers;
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
        let random = random_numbers(0x2026_0720_dead_beef).take(200_000);
        for d in [0.0, -0.0].into_iter().chain(random.map(f64::from_bits)) {
            if d.is_finite() {
                let text = render(d);
                assert_eq!(text.parse().map(f64::to_bits), Ok(d.to_bits()), "{text}");
            }
        }
    }

    #[test]
    fn the_exponent_after_rounding_selects_the_notation() {
        #[rustfmt::skip]
        let cases = [
            (9.9999e-5, 15, "9.9999e-05"), (9.9999e-5, 5, "9.9999e-05"), (9.9999e-5, 4, "0.0001"),
            (9.9999e-5, 3, "0.0001"), (999.9, 3, "1e+03"), (999.4, 3, "999"),
            (1.5, 0, "2"), (1.5, 1, "2"), (2.5, 1, "2"),
        ];
        for (d, precision, want) in cases {
            assert_eq!(
                format_g(d, precision, false, false),
                want,
                "%.{precision}g of {d:e}"
            );
        }
    }

    #[test]
    fn trailing_zeros_and_upper_case_follow_the_flags() {
        #[rustfmt::skip]
        let cases = [
            (1.0, 6, false, false, "1"), (1.0, 6, true, false, "1.00000"),
            (1e20, 6, false, false, "1e+20"), (1e20, 6, true, false, "1.00000e+20"),
            (1.0, 1, true, false, "1."), (1e20, 1, true, false, "1.e+20"),
            (0.5, 6, true, false, "0.500000"),
            (1e20, 6, false, true, "1E+20"), (1e20, 6, true, true, "1.00000E+20"),
            (f64::NAN, 6, false, true, "NAN"), (f64::NEG_INFINITY, 6, false, true, "-INF"),
            (f64::INFINITY, 6, false, false, "inf"), (f64::NAN, 6, false, false, "nan"),
            (-f64::NAN, 6, false, false, "nan"),
        ];
        for (d, precision, keep_zeros, upper, want) in cases {
            assert_eq!(format_g(d, precision, keep_zeros, upper), want, "{d:e}");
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
        for (text, want) in cases {
            assert_eq!(parse(text), want, "{text:?}");
        }
        for text in ["nan", "NaN", "nan()", "nan(1_a)", "-nan(x)"] {
            assert!(matches!(parse(text), Some(v) if v.is_nan()), "{text:?}");
        }
    }

    #[test]
    fn hexadecimal_spellings_parse_as_bigquery_converts_them() {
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
        for (text, want) in cases {
            assert_eq!(parse(text), want, "{text:?}");
        }
        assert_eq!(
            parse("0x1.8p-1074"),
            Some(1e-323),
            "one and a half of the smallest subnormal is the tie that rounds up"
        );
        for (text, want) in [("0x1p-1075", 0.0f64), ("-0x1p-1075", -0.0f64)] {
            assert_eq!(
                parse(text).map(f64::to_bits),
                Some(want.to_bits()),
                "half of the smallest subnormal is a tie that rounds to even, sign and all: \
                 {text:?}"
            );
        }
    }

    #[test]
    fn a_run_of_hexadecimal_digits_past_the_reference_limit_is_rejected() {
        let mut text = "0x".to_owned();
        text.push_str(&"1".repeat(HEX_DIGIT_LIMIT - 1));
        assert!(parse(&text).is_some(), "one digit under the limit");
        text.push('1');
        assert_eq!(parse(&text), None, "at the limit");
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

    /// The decimal text of `mantissa * 2^exponent`.
    fn exact_decimal(mantissa: u128, exponent: i32) -> String {
        const LIMB: u128 = 10_u128.pow(18);
        // 2^-n is 5^n * 10^-n.
        let (factor, decimal_exponent) = if exponent < 0 { (5, exponent) } else { (2, 0) };
        let mut limbs = vec![mantissa % LIMB, mantissa / LIMB];
        for _ in 0..exponent.unsigned_abs() {
            let mut carry = 0;
            for limb in &mut limbs {
                let product = *limb * factor + carry;
                (*limb, carry) = (product % LIMB, product / LIMB);
            }
            if carry > 0 {
                limbs.push(carry);
            }
        }
        let digits: String = limbs
            .iter()
            .rev()
            .map(|limb| format!("{limb:018}"))
            .collect();
        format!("{digits}e{decimal_exponent}")
    }

    #[test]
    fn a_hexadecimal_number_rounds_as_its_decimal_text_does() {
        let mut random = random_numbers(0x2026_0819_0f10_a7c5);
        let mut below = |bound| (random.next().unwrap() % bound) as usize;
        for _ in 0..2_000 {
            let count = 1 + below(17);
            let point = below(count as u64 + 1);
            let digits: String = (0..count)
                .map(|_| char::from(b"0123456789abcdef"[below(16)]))
                .collect();
            let mantissa = u128::from_str_radix(&digits, 16).unwrap();
            let mut text = format!("0x{}.{}", &digits[..point], &digits[point..]);
            let mut exponent = -4 * (count - point) as i32;
            if below(4) > 0 {
                let binary_exponent = below(2201) as i32 - 1100;
                text.push_str(&format!("p{binary_exponent}"));
                exponent += binary_exponent;
            }
            let want: f64 = exact_decimal(mantissa, exponent).parse().unwrap();
            assert_eq!(
                parse(&text).map(f64::to_bits),
                Some(want.to_bits()),
                "{text}"
            );
        }
    }
}
