//! `NUMERIC` and `BIGNUMERIC` values.
//!
//! A value's canonical text is an optional `-`, the integer
//! digits without leading zeros, then `.` and the fractional digits only if
//! any is nonzero, without trailing zeros (`0`, `-1.5`, `0.001`). A
//! *coefficient* is the value times 10 to the power of its type's scale: an
//! `i128` for `NUMERIC` (scale 9) and [`BIGNUMERIC_COEFFICIENT_BYTES`]
//! big-endian two's complement bytes for `BIGNUMERIC` (scale 38). Conversions
//! that drop digits round half away from zero, as BigQuery does.

use super::double::decompose;
use super::{split_sign, trim_ascii_space};
use std::cmp::Ordering;

/// One of BigQuery's two decimal types.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecimalKind {
    /// `NUMERIC`: 38 digits, 9 of them after the point.
    Numeric,
    /// `BIGNUMERIC`: a 256-bit coefficient with 38 digits after the point.
    BigNumeric,
}

/// Why a `FLOAT64` has no `NUMERIC` counterpart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NumericFromDoubleError {
    /// The double is NaN or infinite.
    NonFinite,
    /// The double's magnitude exceeds `NUMERIC`'s range.
    OutOfRange,
}

/// The width of a packed `BIGNUMERIC` coefficient: the value times 10^38 as a
/// big-endian two's complement 256-bit integer.
pub const BIGNUMERIC_COEFFICIENT_BYTES: usize = 32;

/// The most decimal digits that always fit a `u64`.
const CHUNK_DIGITS: usize = 19;
const POWERS_OF_TEN: [u64; CHUNK_DIGITS + 1] = {
    let mut powers = [1; CHUNK_DIGITS + 1];
    let mut exponent = 1;
    while exponent <= CHUNK_DIGITS {
        powers[exponent] = powers[exponent - 1] * 10;
        exponent += 1;
    }
    powers
};
const TEN_POW_19: u64 = POWERS_OF_TEN[CHUNK_DIGITS];
const NUMERIC_MAX_COEFFICIENT: i128 = 10_i128.pow(38) - 1;
const NUMERIC_SCALING_FACTOR: u128 = 10_u128.pow(9);

/// An unsigned 256-bit integer, its least significant limb first.
#[derive(Clone, Copy, PartialEq, Eq)]
struct U256([u64; BIGNUMERIC_COEFFICIENT_BYTES / 8]);

impl U256 {
    const ZERO: U256 = U256([0; 4]);

    /// Appends ASCII decimal digits; `None` for any other byte or when the result overflows.
    fn push_digits(&mut self, digits: &[u8]) -> Option<()> {
        for chunk in digits.chunks(CHUNK_DIGITS) {
            let mut value = 0;
            for byte in chunk {
                let digit = byte.wrapping_sub(b'0');
                if digit > 9 {
                    return None;
                }
                value = value * 10 + u64::from(digit);
            }
            if *self == U256::ZERO {
                self.0[0] = value;
            } else {
                self.multiply_add(POWERS_OF_TEN[chunk.len()], value)?;
            }
        }
        Some(())
    }

    fn to_i128(self, negative: bool) -> Option<i128> {
        let [low, high, 0, 0] = self.0 else {
            return None;
        };
        let magnitude = i128::try_from((u128::from(high) << 64) | u128::from(low)).ok()?;
        Some(if negative { -magnitude } else { magnitude })
    }

    /// `None` when the result overflows.
    fn multiply_add(&mut self, factor: u64, mut addend: u64) -> Option<()> {
        for limb in &mut self.0 {
            (*limb, addend) = limb.carrying_mul(factor, addend);
        }
        (addend == 0).then_some(())
    }

    /// `None` when the result overflows.
    fn multiply_by_power_of_ten(&mut self, mut exponent: usize) -> Option<()> {
        while exponent > 0 && *self != U256::ZERO {
            let step = exponent.min(CHUNK_DIGITS);
            self.multiply_add(POWERS_OF_TEN[step], 0)?;
            exponent -= step;
        }
        Some(())
    }

    /// Returns the remainder.
    fn divide(&mut self, divisor: u64) -> u64 {
        let mut remainder = 0;
        for limb in self.0.iter_mut().rev() {
            // Most values leave the upper limbs empty, and a 64-bit division is much cheaper.
            if remainder == 0 {
                (*limb, remainder) = (*limb / divisor, *limb % divisor);
            } else {
                let dividend = (u128::from(remainder) << 64) | u128::from(*limb);
                let quotient = (dividend / u128::from(divisor)) as u64;
                remainder = limb.wrapping_sub(quotient.wrapping_mul(divisor));
                *limb = quotient;
            }
        }
        remainder
    }

    /// Rounds half up; `divisor` is even.
    fn divide_rounding(&mut self, divisor: u64) {
        let round_up = self.divide(divisor) >= divisor / 2;
        self.multiply_add(1, round_up.into())
            .expect("a quotient has room for one more");
    }

    fn negated(self) -> U256 {
        let mut negated = U256(self.0.map(|limb| !limb));
        // Overflows for zero, wrapping to the zero it should be.
        let _ = negated.multiply_add(1, 1);
        negated
    }

    fn from_coefficient(coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES]) -> (bool, U256) {
        let mut value = U256::ZERO;
        for (limb, bytes) in value.0.iter_mut().rev().zip(coefficient.as_chunks().0) {
            *limb = u64::from_be_bytes(*bytes);
        }
        let negative = coefficient[0] >= 0x80;
        (negative, if negative { value.negated() } else { value })
    }

    fn to_coefficient(self, negative: bool) -> [u8; BIGNUMERIC_COEFFICIENT_BYTES] {
        let value = if negative { self.negated() } else { self };
        let mut bytes = [0; BIGNUMERIC_COEFFICIENT_BYTES];
        for (bytes, limb) in bytes.as_chunks_mut().0.iter_mut().rev().zip(value.0) {
            *bytes = limb.to_be_bytes();
        }
        bytes
    }
}

impl DecimalKind {
    const fn scale(self) -> usize {
        match self {
            DecimalKind::Numeric => 9,
            DecimalKind::BigNumeric => 38,
        }
    }

    /// `magnitude` with its sign, if the type has such a coefficient.
    fn in_range(self, negative: bool, magnitude: U256) -> Option<(bool, U256)> {
        let in_range = match self {
            DecimalKind::Numeric => numeric_coefficient(negative, magnitude).is_some(),
            DecimalKind::BigNumeric => {
                magnitude.0[3] < 1 << 63 || (negative && magnitude.0 == [0, 0, 0, 1 << 63])
            }
        };
        in_range.then_some((negative, magnitude))
    }
}

fn numeric_coefficient(negative: bool, magnitude: U256) -> Option<i128> {
    let coefficient = magnitude.to_i128(negative)?;
    (coefficient.abs() <= NUMERIC_MAX_COEFFICIENT).then_some(coefficient)
}

/// Compares a canonical `NUMERIC` or `BIGNUMERIC` text with an integer.
pub(crate) fn compare_to_integer(text: &str, integer: i64) -> Ordering {
    let away_from_zero = if text.starts_with('-') {
        Ordering::Less
    } else {
        Ordering::Greater
    };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    match whole.parse::<i128>() {
        Ok(whole) if whole == i128::from(integer) && fraction.is_empty() => Ordering::Equal,
        Ok(whole) if whole != i128::from(integer) => whole.cmp(&integer.into()),
        _ => away_from_zero,
    }
}

/// The text of a `NUMERIC` or `BIGNUMERIC` literal's value, rejecting digits
/// past the type's scale unless they are zeros.
///
/// Accepts what [`from_string`] accepts. `None` means the text is not a
/// number, is out of range, or has nonzero digits past the scale.
pub fn from_string_strict(text: &str, kind: DecimalKind) -> Option<String> {
    let (negative, magnitude) = parse(text, kind, ExcessDigits::MustBeZero)?;
    Some(render(negative, magnitude, kind))
}

/// The text of `CAST(text AS NUMERIC)` or `CAST(text AS BIGNUMERIC)`,
/// rounding digits past the scale half away from zero.
///
/// Accepts ASCII whitespace around an optional sign, digits with an optional
/// `.`, and an optional `e` or `E` exponent (`" -1.5e3 "`). `None` means the
/// text is not such a number or its rounded value is out of range.
pub fn from_string(text: &str, kind: DecimalKind) -> Option<String> {
    let (negative, magnitude) = parse(text, kind, ExcessDigits::Round)?;
    Some(render(negative, magnitude, kind))
}

/// What to do with the digits past a type's scale.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExcessDigits {
    MustBeZero,
    Round,
}

fn parse(text: &str, kind: DecimalKind, excess: ExcessDigits) -> Option<(bool, U256)> {
    let (negative, unsigned) = split_sign(trim_ascii_space(text));
    let scale = kind.scale() as i64;
    let bytes = unsigned.as_bytes();
    let (digits, exponent) = match bytes.iter().position(|c| matches!(c, b'e' | b'E')) {
        Some(at) => (&bytes[..at], parse_exponent(&unsigned[at + 1..], scale)?),
        None => (bytes, scale),
    };
    let (int, fract) = match digits.iter().position(|&c| c == b'.') {
        Some(at) => (&digits[..at], &digits[at + 1..]),
        None => (digits, &[][..]),
    };
    if int.is_empty() && (fract.is_empty() || exponent == 0) {
        return None;
    }
    let kept = exponent.saturating_add(int.len() as i64);
    let kept_digits = kept.max(0) as usize;
    let (int_kept, int_excess) = int.split_at(kept_digits.min(int.len()));
    let (fract_kept, fract_excess) =
        fract.split_at((kept_digits - int_kept.len()).min(fract.len()));
    let mut magnitude = U256::ZERO;
    magnitude.push_digits(int_kept)?;
    magnitude.push_digits(fract_kept)?;

    let mut excess_digits = int_excess.iter().chain(fract_excess);
    let round_up = kept >= 0 && excess_digits.clone().next().is_some_and(|c| *c >= b'5');
    let is_allowed = |digit: &u8| match excess {
        ExcessDigits::MustBeZero => *digit == b'0',
        ExcessDigits::Round => digit.is_ascii_digit(),
    };
    if !excess_digits.all(is_allowed) {
        return None;
    }
    if round_up {
        magnitude.multiply_add(1, 1)?;
    }
    magnitude.multiply_by_power_of_ten(kept_digits.saturating_sub(int.len() + fract.len()))?;
    kind.in_range(negative, magnitude)
}

/// The exponent `text` plus `scale`. An exponent too large for an `i64` still multiplies a zero,
/// except after a `+`.
fn parse_exponent(text: &str, scale: i64) -> Option<i64> {
    let (_, digits) = split_sign(text);
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    match text.parse::<i64>() {
        Ok(exponent) => exponent.checked_add(scale),
        Err(_) if text.starts_with('-') => Some(i64::MIN),
        Err(_) if text.starts_with('+') => None,
        Err(_) => Some(i64::MAX),
    }
}

/// Reads an optional `-`, digits, and up to the type's scale of digits after an optional `.`.
fn parse_plain(text: &str, kind: DecimalKind) -> Option<(bool, U256)> {
    let bytes = text.as_bytes();
    let point = bytes.iter().position(|&c| c == b'.');
    let fraction_digits = point.map_or(0, |at| bytes.len() - at - 1);
    let is_plain = |c: &u8| matches!(c, b'0'..=b'9' | b'-' | b'.');
    if fraction_digits > kind.scale() || !bytes.iter().all(is_plain) {
        return None;
    }
    parse(text, kind, ExcessDigits::MustBeZero)
}

/// The magnitude of the finite `value`'s `BIGNUMERIC` coefficient.
fn bignumeric_magnitude(value: f64) -> Option<U256> {
    let (mantissa, exponent) = decompose(value);
    let mut magnitude = U256([mantissa, 0, 0, 0]);
    magnitude.multiply_by_power_of_ten(DecimalKind::BigNumeric.scale())?;
    let mut shift = exponent.unsigned_abs();
    if exponent >= 0 {
        while shift > 0 && magnitude != U256::ZERO {
            let step = shift.min(63);
            magnitude.multiply_add(1 << step, 0)?;
            shift -= step;
        }
    } else {
        while shift > 1 && magnitude != U256::ZERO {
            let step = (shift - 1).min(63);
            magnitude.divide(1 << step);
            shift -= step;
        }
        magnitude.divide_rounding(2);
    }
    Some(magnitude)
}

/// The text of `CAST(value AS NUMERIC)` or `CAST(value AS BIGNUMERIC)`:
/// the double's exact binary value rounded half away from zero to the scale.
///
/// `None` means `value` is NaN, infinite or out of range.
pub fn from_double(value: f64, kind: DecimalKind) -> Option<String> {
    match kind {
        DecimalKind::Numeric => numeric_coefficient_from_double(value)
            .ok()
            .map(numeric_coefficient_to_string),
        DecimalKind::BigNumeric if value.is_finite() => {
            let magnitude = bignumeric_magnitude(value)?;
            let (negative, magnitude) = kind.in_range(value.is_sign_negative(), magnitude)?;
            Some(render(negative, magnitude, kind))
        }
        DecimalKind::BigNumeric => None,
    }
}

/// The packed coefficient of a `BIGNUMERIC` decimal string: an optional `-`,
/// digits, and at most 38 digits after an optional `.`.
///
/// Leading and trailing zeros are allowed. `None` means the text is malformed
/// or out of range.
pub fn parse_bignumeric_coefficient(text: &str) -> Option<[u8; BIGNUMERIC_COEFFICIENT_BYTES]> {
    let (negative, magnitude) = parse_plain(text, DecimalKind::BigNumeric)?;
    Some(magnitude.to_coefficient(negative))
}

/// The text of a packed `BIGNUMERIC` coefficient.
pub fn bignumeric_coefficient_to_string(
    coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES],
) -> String {
    let (negative, magnitude) = U256::from_coefficient(coefficient);
    render(negative, magnitude, DecimalKind::BigNumeric)
}

/// A packed `BIGNUMERIC` coefficient rounded half away from zero to an
/// integer; `None` when that is outside `INT64`.
pub fn bignumeric_coefficient_to_int64(
    coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES],
) -> Option<i64> {
    let (negative, mut magnitude) = U256::from_coefficient(coefficient);
    magnitude.divide(TEN_POW_19);
    magnitude.divide_rounding(TEN_POW_19);
    magnitude.to_i128(negative)?.try_into().ok()
}

/// A packed `BIGNUMERIC` coefficient rescaled to a `NUMERIC` coefficient,
/// rounding half away from zero; `None` when that is outside `NUMERIC`.
pub fn bignumeric_coefficient_to_numeric_coefficient(
    coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES],
) -> Option<i128> {
    let (negative, mut magnitude) = U256::from_coefficient(coefficient);
    magnitude.divide(TEN_POW_19);
    magnitude.divide_rounding(10_u64.pow(10));
    numeric_coefficient(negative, magnitude)
}

/// `CAST(text AS NUMERIC)` for the `BIGNUMERIC` decimal string `text`; `None`
/// when `text` is malformed or the result is out of range.
pub fn bignumeric_to_numeric(text: &str) -> Option<String> {
    let coefficient = parse_bignumeric_coefficient(text)?;
    bignumeric_coefficient_to_numeric_coefficient(&coefficient).map(numeric_coefficient_to_string)
}

/// The `NUMERIC` coefficient of a decimal string: an optional `-`, digits,
/// and at most 9 digits after an optional `.`.
///
/// `None` means the text is malformed or out of range.
pub fn parse_numeric_coefficient(text: &str) -> Option<i128> {
    let (negative, magnitude) = parse_plain(text, DecimalKind::Numeric)?;
    numeric_coefficient(negative, magnitude)
}

/// The text of a `NUMERIC` coefficient, for any `i128` including those past
/// `NUMERIC`'s range.
///
/// ```
/// use bigquerysql::encoding::decimal::numeric_coefficient_to_string;
///
/// assert_eq!(numeric_coefficient_to_string(-1_500_000_000), "-1.5");
/// ```
pub fn numeric_coefficient_to_string(coefficient: i128) -> String {
    let magnitude = coefficient.unsigned_abs();
    let magnitude = U256([magnitude as u64, (magnitude >> 64) as u64, 0, 0]);
    render(coefficient < 0, magnitude, DecimalKind::Numeric)
}

/// The coefficient of `CAST(text AS NUMERIC)`, accepting and rounding as
/// [`from_string`] does.
pub fn numeric_coefficient_from_string(text: &str) -> Option<i128> {
    let (negative, magnitude) = parse(text, DecimalKind::Numeric, ExcessDigits::Round)?;
    numeric_coefficient(negative, magnitude)
}

/// The coefficient of `CAST(value AS NUMERIC)`: the double's exact binary
/// value rounded half away from zero to 9 decimal places.
///
/// # Errors
///
/// When `value` is NaN, infinite, or out of `NUMERIC`'s range.
pub fn numeric_coefficient_from_double(value: f64) -> Result<i128, NumericFromDoubleError> {
    if !value.is_finite() {
        return Err(NumericFromDoubleError::NonFinite);
    }
    let (mantissa, exponent) = decompose(value);
    let scaled = u128::from(mantissa) * NUMERIC_SCALING_FACTOR;
    // `scaled` is below 2^83, so neither the shift nor the rounding overflows.
    let magnitude = match exponent {
        0..=44 => scaled << exponent,
        45.. => u128::MAX,
        -127..0 => (scaled + (1 << (-exponent - 1))) >> -exponent,
        _ => 0,
    };
    if magnitude > NUMERIC_MAX_COEFFICIENT as u128 {
        return Err(NumericFromDoubleError::OutOfRange);
    }
    let coefficient = magnitude as i128;
    Ok(if value < 0.0 {
        -coefficient
    } else {
        coefficient
    })
}

/// The `FLOAT64` nearest to a `NUMERIC` coefficient's value.
pub fn numeric_coefficient_to_double(coefficient: i128) -> f64 {
    let magnitude = coefficient.unsigned_abs();
    if magnitude <= 1 << f64::MANTISSA_DIGITS {
        // Both operands are exact, so the division rounds once.
        return coefficient as i64 as f64 / NUMERIC_SCALING_FACTOR as f64;
    }
    let shift = magnitude.leading_zeros();
    let shifted = magnitude << shift;
    // The quotient has more bits than a double, so its lowest bit only decides ties.
    let quotient = shifted / NUMERIC_SCALING_FACTOR;
    let quotient = quotient | u128::from(quotient * NUMERIC_SCALING_FACTOR != shifted);
    let result = quotient as f64 / (1_u128 << shift) as f64;
    if coefficient < 0 { -result } else { result }
}

/// A `NUMERIC` coefficient rounded half away from zero to an integer; `None`
/// when that is outside `INT64`.
pub fn numeric_coefficient_to_int64(coefficient: i128) -> Option<i64> {
    let half = NUMERIC_SCALING_FACTOR / 2;
    let rounded = ((coefficient.unsigned_abs() + half) / NUMERIC_SCALING_FACTOR) as i128;
    i64::try_from(if coefficient < 0 { -rounded } else { rounded }).ok()
}

/// `text`, a decimal string of `kind`, rounded half away from zero to an
/// integer; `None` when it cannot be read or the result is outside `INT64`.
pub fn to_int64(text: &str, kind: DecimalKind) -> Option<i64> {
    match kind {
        DecimalKind::Numeric => numeric_coefficient_to_int64(parse_numeric_coefficient(text)?),
        DecimalKind::BigNumeric => {
            bignumeric_coefficient_to_int64(&parse_bignumeric_coefficient(text)?)
        }
    }
}

/// Adds one to a big-endian string of ASCII decimal digits, prepending `1`
/// when every digit carries (`999` becomes `1000`).
pub fn increment_digits(digits: &mut Vec<u8>) {
    for digit in digits.iter_mut().rev() {
        if *digit == b'9' {
            *digit = b'0';
        } else {
            *digit += 1;
            return;
        }
    }
    digits.insert(0, b'1');
}

fn render(negative: bool, mut magnitude: U256, kind: DecimalKind) -> String {
    let mut buffer = [b'0'; 5 * CHUNK_DIGITS];
    let mut start = buffer.len();
    let mut chunk_end = buffer.len();
    while magnitude != U256::ZERO {
        let mut chunk = magnitude.divide(TEN_POW_19);
        start = chunk_end;
        while chunk > 0 {
            start -= 1;
            buffer[start] = b'0' + (chunk % 10) as u8;
            chunk /= 10;
        }
        chunk_end -= CHUNK_DIGITS;
    }
    let point = buffer.len() - kind.scale();
    let int_start = start.min(point - 1);
    let last = buffer[point..].iter().rposition(|&digit| digit != b'0');
    let end = last.map_or(point, |last| point + last + 1);
    let digits = std::str::from_utf8(&buffer[int_start..end]).expect("digits are ASCII");
    let (int, fract) = digits.split_at(point - int_start);
    let mut out = String::with_capacity(digits.len() + 2);
    if negative && start < buffer.len() {
        out.push('-');
    }
    out.push_str(int);
    if !fract.is_empty() {
        out.push('.');
        out.push_str(fract);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::random_numbers;
    use super::*;

    #[test]
    fn decimal_integer_comparison_preserves_fractional_and_large_integer_digits() {
        use std::cmp::Ordering::{Equal, Greater, Less};

        for (text, integer, expected) in [
            ("0", 0, Equal),
            ("1", 1, Equal),
            ("-1", -1, Equal),
            ("1.00000000000000000000000000000000000001", 1, Greater),
            ("0.99999999999999999999999999999999999999", 1, Less),
            ("-1.00000000000000000000000000000000000001", -1, Less),
            ("-0.99999999999999999999999999999999999999", -1, Greater),
            ("0.00000000000000000000000000000000000001", 0, Greater),
            ("-0.00000000000000000000000000000000000001", 0, Less),
            ("0", -1, Greater),
            ("-1", 0, Less),
            ("9007199254740993", 9007199254740992, Greater),
            ("-9007199254740993", -9007199254740992, Less),
            ("9223372036854775807", i64::MAX, Equal),
            ("9223372036854775807.000000001", i64::MAX, Greater),
            ("9223372036854775808", i64::MAX, Greater),
            ("-9223372036854775808", i64::MIN, Equal),
            ("-9223372036854775808.000000001", i64::MIN, Less),
            ("-9223372036854775809", i64::MIN, Less),
            ("578960446186580977117854925043439539266", i64::MAX, Greater),
            ("-578960446186580977117854925043439539266", i64::MIN, Less),
        ] {
            assert_eq!(
                compare_to_integer(text, integer),
                expected,
                "{text} compared with {integer}"
            );
        }
    }

    #[test]
    fn every_i128_coefficient_renders_including_past_the_numeric_range() {
        let scaled = |coefficient: i128| {
            let digits = format!("{:010}", coefficient.unsigned_abs());
            let (whole, fraction) = digits.split_at(digits.len() - 9);
            let fraction = fraction.trim_end_matches('0');
            let sign = if coefficient < 0 { "-" } else { "" };
            match fraction {
                "" => format!("{sign}{whole}"),
                fraction => format!("{sign}{whole}.{fraction}"),
            }
        };
        for coefficient in [
            i128::MIN,
            i128::MIN + 1,
            i128::MAX,
            10_i128.pow(38),
            -(10_i128.pow(38)),
            10_i128.pow(38) - 1,
            10_i128.pow(19),
            10_i128.pow(19) - 1,
            1,
            -1,
        ] {
            assert_eq!(
                numeric_coefficient_to_string(coefficient),
                scaled(coefficient),
                "{coefficient}"
            );
        }
    }

    #[test]
    fn strict_numeric_parsing_pins_the_accepted_spellings() {
        #[rustfmt::skip]
        let cases = [
            (".1", Some("0.1")), ("1.", Some("1")), ("1e12", Some("1000000000000")),
            ("1.1e12", Some("1100000000000")), (" -100", Some("-100")), (" +101", Some("101")),
            ("-102 ", Some("-102")), ("+103 ", Some("103")), ("  123  ", Some("123")),
            ("0000124", Some("124")), ("+000125", Some("125")), ("-000126", Some("-126")),
            ("127.0000", Some("127")), ("0.00", Some("0")), ("1.0", Some("1")),
            ("0.5", Some("0.5")), ("0.25", Some("0.25")), ("4.60", Some("4.6")),
            ("0.05", Some("0.05")), ("0", Some("0")), ("-0", Some("0")), ("+0.000", Some("0")),
            ("0e100", Some("0")), ("-0.0e-5", Some("0")), (".0", Some("0")),
            ("1e+2", Some("100")), ("1e-2", Some("0.01")), ("0e+100", Some("0")),
            ("0e99999999999999999999", Some("0")), ("0e-99999999999999999999", Some("0")),
            ("0.1234567890", Some("0.123456789")), ("0e-10", Some("0")),
            ("1e-9", Some("0.000000001")), ("10e-10", Some("0.000000001")),
            ("99999999999999999999999999999999999999e-9",
                Some("99999999999999999999999999999.999999999")),
            ("-99999999999999999999999999999999999999e-9",
                Some("-99999999999999999999999999999.999999999")),
            ("abc", None), ("1.5555555555", None), ("100000000000000000000000000000", None),
            ("- 100", None), ("", None), ("123abc", None), ("0x123abc", None), (".", None),
            ("\x07", None), ("1e", None), ("e1", None), ("1e99999999999999999999", None),
            ("1e-99999999999999999999", None), ("0e+99999999999999999999", None),
            ("0e+9223372036854775807", None), ("0.1234567891", None), ("1e-10", None),
            ("0.1234567895", None), ("5e-10", None),
            ("100000000000000000000000000000000000000e-9", None),
            ("-100000000000000000000000000000000000000e-9", None),
        ];
        for (input, want) in cases {
            assert_eq!(
                from_string_strict(input, DecimalKind::Numeric).as_deref(),
                want,
                "NUMERIC '{input}'"
            );
        }
    }

    #[test]
    fn strict_bignumeric_parsing_pins_the_asymmetric_bounds_and_scale() {
        let max = "578960446186580977117854925043439539266.34992332820282019728792003956564819967";
        let min = "-578960446186580977117854925043439539266.34992332820282019728792003956564819968";
        for (input, want) in [
            (max, Some(max)),
            (min, Some(min)),
            (
                "578960446186580977117854925043439539266.34992332820282019728792003956564819968",
                None,
            ),
            (
                "-578960446186580977117854925043439539266.34992332820282019728792003956564819969",
                None,
            ),
            ("1.012345678901234567890123456789012345678", None),
            ("1e-38", Some("0.00000000000000000000000000000000000001")),
            ("1e-39", None),
            ("5e-39", None),
        ] {
            assert_eq!(
                from_string_strict(input, DecimalKind::BigNumeric).as_deref(),
                want,
                "BIGNUMERIC '{input}'"
            );
        }
    }

    #[test]
    fn cast_mode_rounds_half_away_from_zero_then_range_checks() {
        #[rustfmt::skip]
        let cases = [
            ("0.1234567894", Some("0.123456789")), ("0.1234567895", Some("0.12345679")),
            ("-0.0000000005", Some("-0.000000001")), ("1e-10", Some("0")),
            ("5e-10", Some("0.000000001")), ("-5e-10", Some("-0.000000001")),
            ("9.9999999995", Some("10")), ("-9.9999999995", Some("-10")),
            ("99999999999999999999999999999.9999999994",
                Some("99999999999999999999999999999.999999999")),
            ("99999999999999999999999999999.9999999995", None),
            ("-99999999999999999999999999999.9999999995", None),
            ("1.2345678905", Some("1.234567891")), ("-1.2345678905", Some("-1.234567891")),
            ("  +1.5  ", Some("1.5")), ("\t-2\n", Some("-2")), ("\x0b\x0c 3 \x0c\x0b", Some("3")),
            ("5.", Some("5")), (".5", Some("0.5")), ("1.5e-1", Some("0.15")), ("9e-100", Some("0")),
            ("1e-99999999999999999999", Some("0")), ("1e1000", None),
            ("1e+99999999999999999999", None), ("  ", None), ("+", None), ("-", None),
            ("1.2.3", None), ("1_000", None), ("e5", None), ("1 2", None), ("1. 5", None),
            ("0x1F", None), ("0xE5", None), ("NaN", None), ("inf", None), ("-Infinity", None),
            ("--1", None), ("+-1", None), ("1-", None), ("", None), (".", None), ("1e", None),
            ("1\0", None), ("１", None),
            ("0", Some("0")), ("-0", Some("0")), ("+1", Some("1")), ("1e2", Some("100")),
            ("1E+2", Some("100")), ("1e-2", Some("0.01")),
            ("1.000000004", Some("1.000000004")), ("1.0000000004", Some("1")),
            ("1.0000000005", Some("1.000000001")), ("1.0000000006", Some("1.000000001")),
            ("9.9999999994", Some("9.999999999")), ("9.9999999996", Some("10")),
            ("99999999999999999999999999999.999999999",
                Some("99999999999999999999999999999.999999999")),
            ("-99999999999999999999999999999.999999999",
                Some("-99999999999999999999999999999.999999999")),
            ("100000000000000000000000000000", None),
            ("1e999999999999999999999999999999999999999", None),
            ("1e-999999999999999999999999999999999999999", Some("0")),
            (" -12.5000000005 ", Some("-12.500000001")), ("\t-12.5000000005\t", Some("-12.500000001")),
            ("\n-12.5000000005\n", Some("-12.500000001")), ("\r-12.5000000005\r", Some("-12.500000001")),
            ("\x0b-12.5000000005\x0b", Some("-12.500000001")),
            ("\x0c-12.5000000005\x0c", Some("-12.500000001")),
        ];
        for (input, want) in cases {
            assert_eq!(
                from_string(input, DecimalKind::Numeric).as_deref(),
                want,
                "NUMERIC '{input}'"
            );
            assert_eq!(
                numeric_coefficient_from_string(input),
                want.and_then(parse_numeric_coefficient),
                "NUMERIC '{input}'"
            );
        }
        for (input, want) in [
            ("5e-39", Some("0.00000000000000000000000000000000000001")),
            ("4e-39", Some("0")),
        ] {
            assert_eq!(
                from_string(input, DecimalKind::BigNumeric).as_deref(),
                want,
                "BIGNUMERIC '{input}'"
            );
        }
    }

    #[test]
    fn a_numeric_text_rounds_as_its_coefficient_does() {
        let mut random = random_numbers(0x8ebc_6af0_9c88_c6e3);
        let mut next = || random.next().unwrap();
        for _ in 0..1_024 {
            let integer = i128::from(next()) * i128::from(next() >> 1) % 10_i128.pow(29);
            let fraction = i128::from(next() % 10_000_000_000);
            let coefficient = integer * 1_000_000_000 + (fraction + 5) / 10;
            let exponent = if next() & 1 == 0 { "e0" } else { "E+0" };
            for (sign, coefficient) in [("", coefficient), ("-", -coefficient)] {
                let text = format!("{sign}{integer}.{fraction:010}{exponent}");
                assert_eq!(
                    numeric_coefficient_from_string(&text),
                    (coefficient.abs() <= NUMERIC_MAX_COEFFICIENT).then_some(coefficient),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn rescaling_a_bignumeric_rounds_half_away_from_zero() {
        #[rustfmt::skip]
        let cases = [
            ("1.23456789012345", Some("1.23456789")), ("1.0000000005", Some("1.000000001")),
            ("-1.0000000005", Some("-1.000000001")), ("1.0000000004", Some("1")),
            ("2.0000000005", Some("2.000000001")), ("-0.0000000005", Some("-0.000000001")),
            ("0.0000000004", Some("0")), ("-0.0000000004", Some("0")),
            ("0", Some("0")), ("1", Some("1")), ("0.9999999995", Some("1")),
            ("9.9999999995", Some("10")), ("-9.9999999995", Some("-10")),
            ("1.00000000049999999999999999999999999999", Some("1")),
            ("1.00000000050000000000000000000000000001", Some("1.000000001")),
            ("99999999999999999999999999999.9999999994",
                Some("99999999999999999999999999999.999999999")),
            ("1000000000000000000000000000000", None),
            ("100000000000000000000000000000", None),
            ("-100000000000000000000000000000", None),
            ("99999999999999999999999999999.9999999995", None),
            ("-99999999999999999999999999999.9999999995", None),
        ];
        for (input, want) in cases {
            assert_eq!(bignumeric_to_numeric(input).as_deref(), want, "{input}");
        }
    }

    #[test]
    fn converting_to_int64_rounds_half_away_from_zero() {
        #[rustfmt::skip]
        let cases = [
            ("0", Some(0)), ("1", Some(1)), ("-1", Some(-1)), ("1.5", Some(2)),
            ("-1.5", Some(-2)), ("2.5", Some(3)), ("-2.5", Some(-3)), ("0.5", Some(1)),
            ("-0.5", Some(-1)), ("0.4", Some(0)), ("-0.4", Some(0)),
            ("0.999999999", Some(1)), ("9.999999999", Some(10)),
            ("9223372036854775807", Some(i64::MAX)), ("-9223372036854775808", Some(i64::MIN)),
            ("9223372036854775807.4", Some(i64::MAX)),
            ("-9223372036854775808.4", Some(i64::MIN)),
            ("0.49999999999999999999999999999999999999", Some(0)),
            ("0.50000000000000000000000000000000000001", Some(1)),
            ("99999999999999999999999999999.999999999", None),
            ("-99999999999999999999999999999.999999999", None),
            ("578960446186580977117854925043439539266.34992332820282019728792003956564819967",
                None),
            ("9223372036854775807.5", None), ("-9223372036854775808.5", None),
        ];
        for (input, want) in cases {
            assert_eq!(to_int64(input, DecimalKind::BigNumeric), want, "{input}");
        }
    }

    #[test]
    fn converting_a_coefficient_rounds_as_reading_its_text_does() {
        let zeros = |digits: &str, count| format!("{digits}{}", "0".repeat(count));
        let nines = "9".repeat(38);
        let mut coefficients = vec![
            "0".to_string(),
            "1".to_string(),
            format!("4{}", "9".repeat(37)),
            zeros("5", 37),
            format!("{}1", zeros("5", 36)),
            nines.clone(),
            zeros("1", 38),
            format!("4{}", "9".repeat(28)),
            zeros("5", 28),
            format!("{}1", zeros("5", 27)),
            zeros("9223372036854775807", 38),
            zeros("92233720368547758074", 37),
            zeros("92233720368547758075", 37),
            zeros("9223372036854775808", 38),
            zeros(&nines, 29),
            format!("{}{}", zeros(&nines, 29), zeros("5", 28)),
            "57896044618658097711785492504343953926634992332820282019728792003956564819967"
                .to_string(),
            "57896044618658097711785492504343953926634992332820282019728792003956564819968"
                .to_string(),
            "57896044618658097711785492504343953926634992332820282019728792003956564819969"
                .to_string(),
            "9".repeat(77),
        ];
        let mut random = random_numbers(0x51ed_2701_c0de_f00d);
        coefficients.extend((0..1_024).map(|_| {
            let digits: String = random.by_ref().take(4).map(|n| n.to_string()).collect();
            let length = random.next().unwrap() as usize % 76 + 1;
            digits[..length.min(digits.len())].to_string()
        }));
        for coefficient in coefficients {
            for sign in ["", "-"] {
                let text =
                    from_string(&format!("{sign}{coefficient}e-38"), DecimalKind::BigNumeric);
                let Some(text) = text else { continue };
                assert_eq!(
                    bignumeric_to_numeric(&text),
                    from_string(&text, DecimalKind::Numeric),
                    "{text}"
                );
                let integer = numeric_coefficient_from_string(&format!("{text}e-9"))
                    .and_then(|integer| i64::try_from(integer).ok());
                assert_eq!(to_int64(&text, DecimalKind::BigNumeric), integer, "{text}");
                if parse_numeric_coefficient(&text).is_some() {
                    assert_eq!(to_int64(&text, DecimalKind::Numeric), integer, "{text}");
                }
            }
        }
    }

    #[test]
    fn an_image_outside_the_numeric_domain_has_no_coefficient() {
        assert_eq!(
            parse_numeric_coefficient("99999999999999999999999999999.999999999"),
            Some(NUMERIC_MAX_COEFFICIENT),
            "NUMERIC's range is symmetric, so its two extrema are the packed +-(10^38 - 1)"
        );
        assert_eq!(
            parse_numeric_coefficient("-99999999999999999999999999999.999999999"),
            Some(-(NUMERIC_MAX_COEFFICIENT))
        );
        #[rustfmt::skip]
        let texts = [
            "", "-", ".", "-.",
            "100000000000000000000000000000", "-100000000000000000000000000000",
            "1.0000000005", "1e9", "+1", " 1",
        ];
        for text in texts {
            assert_eq!(
                parse_numeric_coefficient(text),
                None,
                "`render` never produces `{text}` for a NUMERIC, so it is unreachable rather \
                 than accepted"
            );
        }
    }

    #[test]
    fn an_image_outside_the_bignumeric_domain_has_no_coefficient() {
        #[rustfmt::skip]
        let texts = [
            "", "-", ".", "-.",
            "578960446186580977117854925043439539266.34992332820282019728792003956564819968",
            "-578960446186580977117854925043439539266.34992332820282019728792003956564819969",
            "1e38", "1.000000000000000000000000000000000000005", "+1", " 1",
        ];
        for text in texts {
            assert_eq!(
                parse_bignumeric_coefficient(text),
                None,
                "`render` never produces `{text}`, so it is unreachable rather than accepted"
            );
        }
        assert_eq!(
            parse_bignumeric_coefficient(
                "-578960446186580977117854925043439539266.34992332820282019728792003956564819968"
            ),
            Some({
                let mut bytes = [0_u8; BIGNUMERIC_COEFFICIENT_BYTES];
                bytes[0] = 0x80;
                bytes
            }),
            "the negative bound is one past the positive one and is the single magnitude whose \
             two's complement form has its sign bit set with nothing under it"
        );
    }

    #[test]
    fn a_bignumeric_image_round_trips_through_its_packed_coefficient() {
        #[rustfmt::skip]
        let texts = [
            "0", "1", "-1", "1.5", "-1.5",
            "0.0000000000000000001",
            "10000000000000000000",
            "0.00000000000000000000000000000000000001",
            "-0.00000000000000000000000000000000000001",
            "578960446186580977117854925043439539266.34992332820282019728792003956564819967",
            "-578960446186580977117854925043439539266.34992332820282019728792003956564819968",
        ];
        for text in texts {
            let coefficient = parse_bignumeric_coefficient(text).unwrap();
            assert_eq!(
                bignumeric_coefficient_to_string(&coefficient),
                text,
                "the packed coefficient is what the engine stores, so reading it back must \
                 reproduce the text it was built from"
            );
        }
    }

    #[test]
    fn a_double_scales_by_its_exact_binary_value_and_rounds_half_away_from_zero() {
        #[rustfmt::skip]
        let cases = [
            (12345678901234567890.123456789, "12345678901234567168"),
            (2.0, "2"), (-2.0, "-2"), (1.5, "1.5"), (0.5, "0.5"), (0.0, "0"), (-0.0, "0"),
            (0.1, "0.1"), (0.3, "0.3"), (5e-10, "0.000000001"), (4.9e-10, "0"),
            (-1e-40, "0"), (1e-300, "0"), (1e29, "99999999999999991433150857216"),
            (0.0009765625, "0.000976563"), (-0.0009765625, "-0.000976563"),
            (0.0048828125, "0.004882813"), (-0.0048828125, "-0.004882813"),
            (1.0000000005, "1.000000001"), (1.0000000015, "1.000000001"),
            (1e15, "1000000000000000"), (1e16, "10000000000000000"), (1e-10, "0"),
            (5e-324, "0"), (-5e-10, "-0.000000001"), (0.3333333333333333, "0.333333333"),
            (1e28, "9999999999999999583119736832"), (-1e28, "-9999999999999999583119736832"),
            (-1e29, "-99999999999999991433150857216"),
            (1.2345678901234568e26, "123456789012345678152597504"),
        ];
        for (input, want) in cases {
            assert_eq!(
                from_double(input, DecimalKind::Numeric).as_deref(),
                Some(want),
                "NUMERIC from {input:e}"
            );
        }
        #[rustfmt::skip]
        let cases = [
            (12345678901234567890.123456789, "12345678901234567168"), (-2.0, "-2"),
            (0.1, "0.10000000000000000555111512312578270212"),
            (0.3, "0.29999999999999998889776975374843459576"),
            (5e-10, "0.00000000050000000000000003114079572889"),
            (5e-39, "0"), (1e-38, "0.00000000000000000000000000000000000001"), (1e-40, "0"),
            (5.7896044618658096e38, "578960446186580955070694765308237840384"),
            (-5.7896044618658096e38, "-578960446186580955070694765308237840384"),
        ];
        for (input, want) in cases {
            assert_eq!(
                from_double(input, DecimalKind::BigNumeric).as_deref(),
                Some(want),
                "BIGNUMERIC from {input:e}"
            );
        }
    }

    #[test]
    fn a_double_rounds_as_its_exact_decimal_expansion_does() {
        let tie = 0.0009765625_f64;
        let ceiling = 1e29_f64;
        #[rustfmt::skip]
        let mut inputs = vec![
            0.0, -0.0, f64::from_bits(1), -f64::from_bits(1),
            f64::MIN_POSITIVE, -f64::MIN_POSITIVE,
            tie, f64::from_bits(tie.to_bits() - 1), f64::from_bits(tie.to_bits() + 1), -tie,
            5e-10, -5e-10,
            f64::from_bits(ceiling.to_bits() - 1), ceiling, f64::from_bits(ceiling.to_bits() + 1),
            -ceiling,
            1.2e29, -1.2e29, 1e30, -1e30, f64::MAX, f64::MIN,
            f64::INFINITY, f64::NEG_INFINITY, f64::NAN,
            f64::from_bits(0x3e11_2e0b_e826_d695),
            f64::from_bits(0x45d3_2cc5_5fc8_a42c),
            f64::from_bits(0xc5d3_2cc5_5fc8_a42c),
        ];
        let random = random_numbers(0xe703_7ed1_a0b4_28db).take(4_096);
        inputs.extend(random.map(f64::from_bits));
        for input in inputs {
            let exact = format!("{input:.1074}");
            for kind in [DecimalKind::Numeric, DecimalKind::BigNumeric] {
                assert_eq!(
                    from_double(input, kind),
                    from_string(&exact, kind),
                    "{input:e}"
                );
            }
            let coefficient = numeric_coefficient_from_string(&exact);
            let error = if input.is_finite() {
                NumericFromDoubleError::OutOfRange
            } else {
                NumericFromDoubleError::NonFinite
            };
            assert_eq!(
                numeric_coefficient_from_double(input),
                coefficient.ok_or(error),
                "{input:e}"
            );
        }
    }

    #[test]
    fn a_numeric_coefficient_converts_to_the_nearest_double() {
        let scale = NUMERIC_SCALING_FACTOR as i128;
        let max = NUMERIC_MAX_COEFFICIENT;
        let half = scale / 2;
        let mut coefficients = vec![0, 1, -1, max, -max, half - 1, half, half + 1, scale - 1];
        for bound in [i128::from(i64::MAX) * scale, i128::from(i64::MIN) * scale] {
            coefficients.extend([bound, bound + half - 1, bound + half, bound - half]);
        }
        let tens = (0..38).map(|power| 10_i128.pow(power));
        for power in tens.chain([32, 64, 96].map(|shift| 1 << shift)) {
            coefficients.extend([power - 1, power, power + 1, -power + 1, -power, -power - 1]);
        }
        let mut random = random_numbers(0x1cea_5e11_ab1e_0f5e);
        for _ in 0..20_000 {
            let [high, low, shift] = [(); 3].map(|()| random.next().unwrap());
            let wide = (i128::from(high as i64) << 64) | i128::from(low);
            coefficients.push((wide >> (shift % 128)) % (max + 1));
        }
        for coefficient in coefficients {
            let text = numeric_coefficient_to_string(coefficient);
            assert_eq!(
                numeric_coefficient_to_double(coefficient).to_bits(),
                text.parse::<f64>().unwrap().to_bits(),
                "{text}"
            );
        }
    }

    #[test]
    fn the_largest_convertible_doubles() {
        for (kind, ok, bad) in [
            (DecimalKind::Numeric, 1e29, 1.0000000000000001e29),
            (
                DecimalKind::BigNumeric,
                5.7896044618658096e38,
                5.78960446186581e38,
            ),
        ] {
            assert!(from_double(ok, kind).is_some(), "{ok:e} converts");
            assert!(from_double(-ok, kind).is_some(), "{ok:e} converts negated");
            assert!(from_double(bad, kind).is_none(), "{bad:e} is out of range");
            assert!(
                from_double(-bad, kind).is_none(),
                "{bad:e} is out of range negated"
            );
        }
        for kind in [DecimalKind::Numeric, DecimalKind::BigNumeric] {
            for input in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
                assert_eq!(from_double(input, kind), None, "{input} in {kind:?}");
            }
        }
    }

    #[test]
    fn a_written_image_and_the_double_it_denotes_reach_different_decimals() {
        assert_eq!(
            from_string("1.1", DecimalKind::BigNumeric).as_deref(),
            Some("1.1")
        );
        assert_eq!(
            from_double(1.1, DecimalKind::BigNumeric).as_deref(),
            Some("1.10000000000000008881784197001252323389"),
            "BIGNUMERIC keeps 38 fractional digits, so the nearest double to 1.1 renders its own \
             digits rather than the ones 1.1 was written with -- which is why upstream re-parses \
             the text and why analyze/main.rs pins the written answer"
        );

        let at_the_numeric_ceiling = "99999999999999999999999999999.999999999";
        assert_eq!(
            from_string(at_the_numeric_ceiling, DecimalKind::Numeric).as_deref(),
            Some(at_the_numeric_ceiling),
            "BigQuery answers `SELECT x FROM UNNEST([CAST(1 AS NUMERIC), \
             99999999999999999999999999999.999999999]) x ORDER BY x` with 1 and \
             99999999999999999999999999999.999999999 (real query, 2026-08-04)"
        );
        assert_eq!(
            from_double(
                at_the_numeric_ceiling.parse().expect("a finite double"),
                DecimalKind::Numeric
            )
            .as_deref(),
            Some("99999999999999991433150857216"),
            "the nearest double is eight and a half thousand million short of the written value, \
             which is not what BigQuery returns"
        );
    }
}
