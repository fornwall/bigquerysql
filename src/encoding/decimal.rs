//! `NUMERIC` and `BIGNUMERIC` values.
//!
//! An *image* is a value's canonical text: an optional `-`, the integer
//! digits without leading zeros, then `.` and the fractional digits only if
//! any is nonzero, without trailing zeros (`0`, `-1.5`, `0.001`). A
//! *coefficient* is the value times 10 to the power of its type's scale: an
//! `i128` for `NUMERIC` (scale 9) and [`BIGNUMERIC_COEFFICIENT_BYTES`]
//! big-endian two's complement bytes for `BIGNUMERIC` (scale 38). Conversions
//! that drop digits round half away from zero, as BigQuery does.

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DigitTrimMode {
    Error,
    RoundHalfAwayFromZero,
}

impl DecimalKind {
    const fn scale(self) -> usize {
        match self {
            DecimalKind::Numeric => 9,
            DecimalKind::BigNumeric => 38,
        }
    }

    const fn max_magnitude(self, negative: bool) -> &'static str {
        match (self, negative) {
            (DecimalKind::Numeric, _) => "99999999999999999999999999999999999999",
            (DecimalKind::BigNumeric, false) => {
                "57896044618658097711785492504343953926634992332820282019728792003956564819967"
            }
            (DecimalKind::BigNumeric, true) => {
                "57896044618658097711785492504343953926634992332820282019728792003956564819968"
            }
        }
    }

    const fn packed_bits(self) -> i32 {
        match self {
            DecimalKind::Numeric => 128,
            DecimalKind::BigNumeric => 256,
        }
    }
}

fn exceeds(magnitude: &[u8], max: &str) -> bool {
    magnitude.len() > max.len() || (magnitude.len() == max.len() && magnitude > max.as_bytes())
}

/// Compares a canonical NUMERIC or BIGNUMERIC image with an integer.
pub(crate) fn compare_image_to_integer(image: &str, bound: i64) -> std::cmp::Ordering {
    let negative = image.starts_with('-');
    if negative != (bound < 0) {
        return if negative {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        };
    }
    let magnitude = image.strip_prefix('-').unwrap_or(image);
    let (whole, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    let bound = bound.unsigned_abs().to_string();
    let order = whole
        .len()
        .cmp(&bound.len())
        .then_with(|| whole.cmp(&bound))
        .then_with(|| fraction.bytes().any(|digit| digit != b'0').cmp(&false));
    if negative { order.reverse() } else { order }
}

/// The image of a `NUMERIC` or `BIGNUMERIC` literal's text, rejecting digits
/// past the type's scale unless they are zeros.
///
/// Accepts what [`from_string`] accepts. `None` means the text is not a
/// number, is out of range, or has nonzero digits past the scale.
pub fn from_string_strict(text: &str, kind: DecimalKind) -> Option<String> {
    from_string_with_mode(text, kind, DigitTrimMode::Error)
}

/// The image of `CAST(text AS NUMERIC)` or `CAST(text AS BIGNUMERIC)`,
/// rounding digits past the scale half away from zero.
///
/// Accepts ASCII whitespace around an optional sign, digits with an optional
/// `.`, and an optional `e` or `E` exponent (`" -1.5e3 "`). `None` means the
/// text is not such a number or its rounded value is out of range.
pub fn from_string(text: &str, kind: DecimalKind) -> Option<String> {
    match kind {
        DecimalKind::Numeric => Some(numeric_coefficient_image(numeric_coefficient_from_string(
            text,
        )?)),
        DecimalKind::BigNumeric => {
            from_string_with_mode(text, kind, DigitTrimMode::RoundHalfAwayFromZero)
        }
    }
}

fn from_string_with_mode(
    text: &str,
    kind: DecimalKind,
    trim_mode: DigitTrimMode,
) -> Option<String> {
    let scale = kind.scale();
    let parts = split_e_notation_parts(text)?;
    let exp = parse_exponent(parts.exp_part, scale as i64)?;
    let magnitude = parse_number_internal(
        parts.int_part,
        parts.fract_part,
        exp,
        parts.negative,
        kind,
        trim_mode,
    )?;
    Some(render(parts.negative, &magnitude, scale))
}

fn decompose(value: f64) -> (bool, u64, i32) {
    const MANTISSA_BITS: u32 = 52;
    const SIGN_MASK: u64 = 1 << 63;
    const MANTISSA_MASK: u64 = (1 << MANTISSA_BITS) - 1;
    const EXPONENT_BIAS: i32 = 53 - (-1021);

    let bits = value.to_bits();
    let mut mantissa = bits & MANTISSA_MASK;
    let mut exponent =
        i32::try_from((bits & !SIGN_MASK) >> MANTISSA_BITS).expect("eleven bits fit in an `i32`");
    if exponent > 0 {
        exponent -= 1;
        mantissa |= MANTISSA_MASK + 1;
    }
    (bits & SIGN_MASK != 0, mantissa, exponent - EXPONENT_BIAS)
}

fn halve(digits: &mut Vec<u8>) {
    let mut remainder = 0;
    for digit in digits.iter_mut() {
        let value = remainder * 10 + (*digit - b'0');
        *digit = b'0' + value / 2;
        remainder = value % 2;
    }
    strip_leading_zeros(digits);
}

fn double(digits: &mut Vec<u8>) {
    let mut carry = 0;
    for digit in digits.iter_mut().rev() {
        let value = (*digit - b'0') * 2 + carry;
        *digit = b'0' + value % 10;
        carry = value / 10;
    }
    if carry != 0 {
        digits.insert(0, b'0' + carry);
    }
}

fn decimal_image_from_double(value: f64, kind: DecimalKind) -> Option<String> {
    let scale = kind.scale();
    if !value.is_finite() {
        return None;
    }
    if value == 0.0 {
        return Some(render(false, &[], scale));
    }
    let (negative, mantissa, exponent) = decompose(value);
    let output_bits = kind.packed_bits();
    if exponent <= -output_bits {
        return Some(render(false, &[], scale));
    }
    if exponent >= output_bits - 1 {
        return None;
    }
    let mut digits: Vec<u8> = mantissa.to_string().into_bytes();
    digits.resize(digits.len() + scale, b'0');
    if exponent < 0 {
        for _ in 0..(-1 - exponent) {
            halve(&mut digits);
        }
        increment_digits(&mut digits);
        halve(&mut digits);
    } else {
        for _ in 0..exponent {
            double(&mut digits);
        }
    }
    if exceeds(&digits, kind.max_magnitude(false)) {
        return None;
    }
    Some(render(negative, &digits, scale))
}

/// The image of `CAST(value AS NUMERIC)` or `CAST(value AS BIGNUMERIC)`:
/// the double's exact binary value rounded half away from zero to the scale.
///
/// `None` means `value` is NaN, infinite or out of range.
pub fn from_double(value: f64, kind: DecimalKind) -> Option<String> {
    match kind {
        DecimalKind::Numeric => Some(numeric_coefficient_image(
            numeric_coefficient_from_double(value).ok()?,
        )),
        DecimalKind::BigNumeric => decimal_image_from_double(value, kind),
    }
}

/// The width of a packed `BIGNUMERIC` coefficient: the value times 10^38 as a
/// big-endian two's complement 256-bit integer.
pub const BIGNUMERIC_COEFFICIENT_BYTES: usize = 32;

const COEFFICIENT_LIMBS: usize = BIGNUMERIC_COEFFICIENT_BYTES / 8;
const TEN_POW_19: u64 = 10_000_000_000_000_000_000;
const TEN_POW_10: u64 = 10_000_000_000;
const NUMERIC_MAX_COEFFICIENT: u128 = 10_u128.pow(38) - 1;
const NUMERIC_SCALING_FACTOR: u128 = 10_u128.pow(DecimalKind::Numeric.scale() as u32);

type Magnitude = [u64; COEFFICIENT_LIMBS];

fn multiply_by_ten_and_add(magnitude: &mut Magnitude, digit: u8) -> Option<()> {
    let mut carry = u128::from(digit);
    for limb in &mut *magnitude {
        let value = u128::from(*limb) * 10 + carry;
        *limb = value as u64;
        carry = value >> 64;
    }
    (carry == 0).then_some(())
}

fn divide_by(magnitude: &mut Magnitude, divisor: u64) -> u64 {
    let mut remainder = 0_u64;
    for limb in magnitude.iter_mut().rev() {
        let value = (u128::from(remainder) << 64) | u128::from(*limb);
        *limb = (value / u128::from(divisor)) as u64;
        remainder = (value % u128::from(divisor)) as u64;
    }
    remainder
}

fn add_one(magnitude: &mut Magnitude) {
    for limb in &mut *magnitude {
        let (value, carried) = limb.overflowing_add(1);
        *limb = value;
        if !carried {
            return;
        }
    }
}

fn negate(magnitude: &mut Magnitude) {
    let mut carry = true;
    for limb in &mut *magnitude {
        let (value, carried) = (!*limb).overflowing_add(u64::from(carry));
        *limb = value;
        carry = carried;
    }
}

fn magnitude_of(coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES]) -> (bool, Magnitude) {
    let mut magnitude = [0_u64; COEFFICIENT_LIMBS];
    for (index, limb) in magnitude.iter_mut().enumerate() {
        let start = BIGNUMERIC_COEFFICIENT_BYTES - 8 * (index + 1);
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&coefficient[start..start + 8]);
        *limb = u64::from_be_bytes(bytes);
    }
    let negative = coefficient[0] & 0x80 != 0;
    if negative {
        negate(&mut magnitude);
    }
    (negative, magnitude)
}

fn coefficient_of(
    negative: bool,
    mut magnitude: Magnitude,
) -> Option<[u8; BIGNUMERIC_COEFFICIENT_BYTES]> {
    let top = magnitude[COEFFICIENT_LIMBS - 1];
    let at_the_negative_bound =
        negative && top == 1 << 63 && magnitude[..COEFFICIENT_LIMBS - 1].iter().all(|&l| l == 0);
    if top >= 1 << 63 && !at_the_negative_bound {
        return None;
    }
    if negative {
        negate(&mut magnitude);
    }
    let mut bytes = [0_u8; BIGNUMERIC_COEFFICIENT_BYTES];
    for (index, limb) in magnitude.iter().enumerate() {
        let start = BIGNUMERIC_COEFFICIENT_BYTES - 8 * (index + 1);
        bytes[start..start + 8].copy_from_slice(&limb.to_be_bytes());
    }
    Some(bytes)
}

/// The packed coefficient of a `BIGNUMERIC` decimal string: an optional `-`,
/// digits, and at most 38 digits after an optional `.`.
///
/// Leading and trailing zeros are allowed. `None` means the text is malformed
/// or out of range.
pub fn image_to_bignumeric_coefficient(image: &str) -> Option<[u8; BIGNUMERIC_COEFFICIENT_BYTES]> {
    let (negative, digits) = image_digits(image, DecimalKind::BigNumeric.scale())?;
    let mut magnitude = [0_u64; COEFFICIENT_LIMBS];
    for digit in digits {
        multiply_by_ten_and_add(&mut magnitude, decimal_digit(digit)?)?;
    }
    coefficient_of(negative, magnitude)
}

fn image_digits(image: &str, scale: usize) -> Option<(bool, impl Iterator<Item = u8> + '_)> {
    let (negative, rest) = match image.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, image),
    };
    let (int_part, fract_part) = rest.split_once('.').unwrap_or((rest, ""));
    let fract = fract_part.as_bytes();
    if (int_part.is_empty() && fract.is_empty()) || fract.len() > scale {
        return None;
    }
    let digits = int_part
        .as_bytes()
        .iter()
        .copied()
        .chain((0..scale).map(move |index| *fract.get(index).unwrap_or(&b'0')));
    Some((negative, digits))
}

fn decimal_digit(byte: u8) -> Option<u8> {
    byte.is_ascii_digit().then(|| byte - b'0')
}

fn descaled_magnitude(
    coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES],
    last_divisor: u64,
) -> (bool, Magnitude) {
    let (negative, mut magnitude) = magnitude_of(coefficient);
    divide_by(&mut magnitude, TEN_POW_19);
    let remainder = divide_by(&mut magnitude, last_divisor);
    if remainder >= last_divisor / 2 {
        add_one(&mut magnitude);
    }
    (negative, magnitude)
}

/// The image of a packed `BIGNUMERIC` coefficient.
pub fn bignumeric_coefficient_image(coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES]) -> String {
    let (negative, mut magnitude) = magnitude_of(coefficient);
    let mut buffer = [0; BIGNUMERIC_DIGIT_CAPACITY];
    let mut at = buffer.len();
    loop {
        let chunk = divide_by(&mut magnitude, TEN_POW_19);
        let most_significant = magnitude.iter().all(|&limb| limb == 0);
        prepend_chunk(&mut buffer, &mut at, chunk, !most_significant);
        if most_significant {
            break;
        }
    }
    render(negative, &buffer[at..], DecimalKind::BigNumeric.scale())
}

const TEN_POW_19_DIGITS: usize = 19;
const NUMERIC_DIGIT_CAPACITY: usize = u128::MAX.ilog10() as usize + 1;
const BIGNUMERIC_DIGIT_CAPACITY: usize = 5 * TEN_POW_19_DIGITS;

fn prepend_chunk(buffer: &mut [u8], at: &mut usize, mut chunk: u64, zero_padded: bool) {
    let floor = if zero_padded {
        *at - TEN_POW_19_DIGITS
    } else {
        0
    };
    while chunk != 0 || (zero_padded && *at > floor) {
        *at -= 1;
        buffer[*at] = b'0' + (chunk % 10) as u8;
        chunk /= 10;
    }
}

/// A packed `BIGNUMERIC` coefficient rounded half away from zero to an
/// integer; `None` when that is outside `INT64`.
pub fn bignumeric_coefficient_to_int64(
    coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES],
) -> Option<i64> {
    let (negative, magnitude) = descaled_magnitude(coefficient, TEN_POW_19);
    if magnitude[1..].iter().any(|&limb| limb != 0) {
        return None;
    }
    let absolute = i128::from(magnitude[0]);
    i64::try_from(if negative { -absolute } else { absolute }).ok()
}

/// A packed `BIGNUMERIC` coefficient rescaled to a `NUMERIC` coefficient,
/// rounding half away from zero; `None` when that is outside `NUMERIC`.
pub fn bignumeric_coefficient_to_numeric_coefficient(
    coefficient: &[u8; BIGNUMERIC_COEFFICIENT_BYTES],
) -> Option<i128> {
    let (negative, magnitude) = descaled_magnitude(coefficient, TEN_POW_10);
    if magnitude[2..].iter().any(|&limb| limb != 0) {
        return None;
    }
    let absolute = (u128::from(magnitude[1]) << 64) | u128::from(magnitude[0]);
    signed_numeric_coefficient(negative, absolute)
}

fn signed_numeric_coefficient(negative: bool, magnitude: u128) -> Option<i128> {
    if magnitude > NUMERIC_MAX_COEFFICIENT {
        return None;
    }
    let magnitude = magnitude as i128;
    Some(if negative { -magnitude } else { magnitude })
}

/// The image of `CAST(x AS NUMERIC)` for the `BIGNUMERIC` decimal string
/// `image`; `None` when `image` is malformed or the result is out of range.
pub fn bignumeric_image_to_numeric(image: &str) -> Option<String> {
    let coefficient =
        bignumeric_coefficient_to_numeric_coefficient(&image_to_bignumeric_coefficient(image)?)?;
    Some(numeric_coefficient_image(coefficient))
}

/// The `NUMERIC` coefficient of a decimal string: an optional `-`, digits,
/// and at most 9 digits after an optional `.`.
///
/// `None` means the text is malformed or out of range.
pub fn image_to_numeric_coefficient(image: &str) -> Option<i128> {
    let (negative, digits) = image_digits(image, DecimalKind::Numeric.scale())?;
    signed_numeric_coefficient(negative, u128_from_digits(digits)?)
}

/// The image of a `NUMERIC` coefficient, for any `i128` including those past
/// `NUMERIC`'s range.
///
/// ```
/// use bigquerysql::encoding::decimal::numeric_coefficient_image;
///
/// assert_eq!(numeric_coefficient_image(-1_500_000_000), "-1.5");
/// ```
pub fn numeric_coefficient_image(coefficient: i128) -> String {
    let magnitude = coefficient.unsigned_abs();
    let high = (magnitude / u128::from(TEN_POW_19)) as u64;
    let low = (magnitude % u128::from(TEN_POW_19)) as u64;
    let mut buffer = [0; NUMERIC_DIGIT_CAPACITY];
    let mut at = buffer.len();
    prepend_chunk(&mut buffer, &mut at, low, high != 0);
    prepend_chunk(&mut buffer, &mut at, high, false);
    render(coefficient < 0, &buffer[at..], DecimalKind::Numeric.scale())
}

/// The coefficient of `CAST(text AS NUMERIC)`, accepting and rounding as
/// [`from_string`] does.
pub fn numeric_coefficient_from_string(text: &str) -> Option<i128> {
    let parts = split_e_notation_parts(text)?;
    let exp = parse_exponent(parts.exp_part, DecimalKind::Numeric.scale() as i64)?;
    let magnitude = parse_numeric_coefficient(parts.int_part, parts.fract_part, exp)?;
    signed_numeric_coefficient(parts.negative, magnitude)
}

fn parse_numeric_coefficient(int_part: &[u8], fract_part: &[u8], exp: i64) -> Option<u128> {
    let mut output = 0_u128;
    let mut round_up = false;
    let int_rest: &[u8];
    let fract_rest: &[u8];
    if exp >= 0 {
        let promoted_count = if exp < fract_part.len() as i64 {
            round_up = fract_part[exp as usize] >= b'5';
            exp as usize
        } else {
            fract_part.len()
        };
        let promoted_fract = &fract_part[..promoted_count];
        fract_rest = &fract_part[promoted_count..];
        if int_part.is_empty() && promoted_fract.is_empty() {
            return None;
        }
        output = u128_from_digits(int_part.iter().chain(promoted_fract).copied())?;
        int_rest = &[];
        if round_up {
            output = output.checked_add(1)?;
        }
        if output != 0 {
            output = scale_numeric_coefficient(exp - promoted_count as i64, output)?;
        }
    } else {
        if int_part.is_empty() && fract_part.is_empty() {
            return None;
        }
        if exp >= -(int_part.len() as i64) {
            let int_digits = (int_part.len() as i64 + exp) as usize;
            round_up = int_part[int_digits] >= b'5';
            output = u128_from_digits(int_part[..int_digits].iter().copied())?;
            if round_up {
                output = output.checked_add(1)?;
            }
            int_rest = &int_part[int_digits..];
        } else {
            int_rest = int_part;
        }
        fract_rest = fract_part;
    }
    if int_rest
        .iter()
        .chain(fract_rest)
        .any(|digit| !digit.is_ascii_digit())
    {
        return None;
    }
    Some(output)
}

fn scale_numeric_coefficient(extra_exp: i64, mut output: u128) -> Option<u128> {
    let mut scale = u64::try_from(extra_exp).ok()?;
    while scale >= 19 {
        output = output.checked_mul(10_u128.pow(19))?;
        scale -= 19;
    }
    if scale != 0 {
        output = output.checked_mul(10_u128.pow(scale as u32))?;
    }
    Some(output)
}

fn u128_from_digits(digits: impl IntoIterator<Item = u8>) -> Option<u128> {
    digits.into_iter().try_fold(0_u128, |value, digit| {
        value
            .checked_mul(10)?
            .checked_add(u128::from(decimal_digit(digit)?))
    })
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
    if value == 0.0 {
        return Ok(0);
    }
    let (negative, mantissa, exponent) = decompose(value);
    let output_bits = DecimalKind::Numeric.packed_bits();
    if exponent <= -output_bits {
        return Ok(0);
    }
    if exponent >= output_bits - 1 {
        return Err(NumericFromDoubleError::OutOfRange);
    }
    let mut magnitude = u128::from(mantissa) * NUMERIC_SCALING_FACTOR;
    if exponent < 0 {
        magnitude >>= -1 - exponent;
        magnitude += 1;
        magnitude >>= 1;
    } else if exponent > 0 {
        let most_significant_bit = magnitude.ilog2() as i32;
        if most_significant_bit >= output_bits - 1 - exponent {
            return Err(NumericFromDoubleError::OutOfRange);
        }
        magnitude <<= exponent;
    }
    signed_numeric_coefficient(negative, magnitude).ok_or(NumericFromDoubleError::OutOfRange)
}

/// The `FLOAT64` nearest to a `NUMERIC` coefficient's value.
pub fn numeric_coefficient_to_double(coefficient: i128) -> f64 {
    if coefficient == 0 {
        return 0.0;
    }
    let mut magnitude = coefficient.unsigned_abs();
    let mut binary_scaling_factor = 1.0_f64;
    if magnitude < (1_u128 << 96) {
        if magnitude >= (1_u128 << 64) {
            magnitude <<= 32;
            binary_scaling_factor = (1_u128 << 32) as f64;
        } else if magnitude >= (1_u128 << 32) {
            magnitude <<= 64;
            binary_scaling_factor = (1_u128 << 64) as f64;
        } else {
            magnitude <<= 96;
            binary_scaling_factor = (1_u128 << 96) as f64;
        }
    }
    let quotient = magnitude / NUMERIC_SCALING_FACTOR;
    let remainder = magnitude % NUMERIC_SCALING_FACTOR;
    let quotient = quotient | u128::from(remainder != 0);
    let result = quotient as f64 / binary_scaling_factor;
    if coefficient >= 0 { result } else { -result }
}

/// The `FLOAT64` nearest to the value of `image`, a decimal string of `kind`;
/// `None` when it cannot be read.
pub(crate) fn image_to_double(image: &str, kind: DecimalKind) -> Option<f64> {
    match kind {
        DecimalKind::Numeric => Some(numeric_coefficient_to_double(image_to_numeric_coefficient(
            image,
        )?)),
        DecimalKind::BigNumeric => image.parse().ok(),
    }
}

/// A `NUMERIC` coefficient rounded half away from zero to an integer; `None`
/// when that is outside `INT64`.
pub fn numeric_coefficient_to_int64(coefficient: i128) -> Option<i64> {
    let magnitude = coefficient.unsigned_abs();
    let rounded = magnitude.checked_add(NUMERIC_SCALING_FACTOR / 2)? / NUMERIC_SCALING_FACTOR;
    let rounded = i128::try_from(rounded).ok()?;
    i64::try_from(if coefficient < 0 { -rounded } else { rounded }).ok()
}

/// `image`, a decimal string of `kind`, rounded half away from zero to an
/// integer; `None` when it cannot be read or the result is outside `INT64`.
pub fn image_to_int64(image: &str, kind: DecimalKind) -> Option<i64> {
    match kind {
        DecimalKind::Numeric => numeric_coefficient_to_int64(image_to_numeric_coefficient(image)?),
        DecimalKind::BigNumeric => {
            bignumeric_coefficient_to_int64(&image_to_bignumeric_coefficient(image)?)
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

struct ENotationParts<'a> {
    negative: bool,
    int_part: &'a [u8],
    fract_part: &'a [u8],
    exp_part: Option<&'a [u8]>,
}

fn split_e_notation_parts(text: &str) -> Option<ENotationParts<'_>> {
    let trimmed = super::trim_ascii_space(text).as_bytes();
    if trimmed.is_empty() {
        return None;
    }
    let (negative, unsigned) = super::split_sign(trimmed);
    let (mantissa, exp_part) = match unsigned.iter().rposition(|&c| c == b'e' || c == b'E') {
        Some(e) => (&unsigned[..e], Some(&unsigned[e + 1..])),
        None => (unsigned, None),
    };
    let (int_part, fract_part) = match mantissa.iter().position(|&c| c == b'.') {
        Some(point) => (&mantissa[..point], &mantissa[point + 1..]),
        None => (mantissa, &[][..]),
    };
    Some(ENotationParts {
        negative,
        int_part,
        fract_part,
        exp_part,
    })
}

fn parse_exponent(exp_part: Option<&[u8]>, extra_scale: i64) -> Option<i64> {
    let Some(exp_part) = exp_part else {
        return Some(extra_scale);
    };
    let (_, digits) = super::split_sign(exp_part);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let text = std::str::from_utf8(exp_part).ok()?;
    match text.parse::<i64>() {
        Ok(written) => written.checked_add(extra_scale),
        Err(_) => match exp_part[0] {
            b'-' => Some(i64::MIN),
            b'+' => None,
            _ => Some(i64::MAX),
        },
    }
}

fn parse_number_internal(
    int_part: &[u8],
    fract_part: &[u8],
    exp: i64,
    negative: bool,
    kind: DecimalKind,
    trim_mode: DigitTrimMode,
) -> Option<Vec<u8>> {
    let max = kind.max_magnitude(negative);
    let limit = max.len();
    let mut int_rest = int_part;
    let mut fract_rest = fract_part;
    let mut magnitude: Vec<u8> = Vec::new();
    let mut round_up = false;
    if exp >= 0 {
        let promoted_len = match usize::try_from(exp) {
            Ok(e) => e.min(fract_part.len()),
            Err(_) => fract_part.len(),
        };
        if trim_mode == DigitTrimMode::RoundHalfAwayFromZero && promoted_len < fract_part.len() {
            round_up = fract_part[promoted_len] >= b'5';
        }
        let promoted = &fract_part[..promoted_len];
        fract_rest = &fract_part[promoted_len..];
        if int_part.is_empty() && promoted.is_empty() {
            return None;
        }
        if !int_part.iter().all(u8::is_ascii_digit) || !promoted.iter().all(u8::is_ascii_digit) {
            return None;
        }
        magnitude.extend_from_slice(int_part);
        magnitude.extend_from_slice(promoted);
        int_rest = &[];
        strip_leading_zeros(&mut magnitude);
        if round_up {
            increment_digits(&mut magnitude);
        }
        if !magnitude.is_empty() {
            let promoted_len = i64::try_from(promoted_len).ok()?;
            let extra = usize::try_from(exp.checked_sub(promoted_len)?).ok()?;
            if extra > limit {
                return None;
            }
            if magnitude.len() + extra > limit {
                return None;
            }
            magnitude.resize(magnitude.len() + extra, b'0');
        }
    } else {
        if int_part.is_empty() && fract_part.is_empty() {
            return None;
        }
        if exp >= -(int_part.len() as i64) {
            let int_digits = (int_part.len() as i64 + exp) as usize;
            if trim_mode == DigitTrimMode::RoundHalfAwayFromZero {
                round_up = int_part[int_digits] >= b'5';
            }
            if int_digits != 0 {
                let kept = &int_part[..int_digits];
                if !kept.iter().all(u8::is_ascii_digit) {
                    return None;
                }
                magnitude.extend_from_slice(kept);
                strip_leading_zeros(&mut magnitude);
            }
            if round_up {
                increment_digits(&mut magnitude);
            }
            int_rest = &int_part[int_digits..];
        }
    }
    let discarded_are_valid = match trim_mode {
        DigitTrimMode::Error => {
            int_rest.iter().all(|&c| c == b'0') && fract_rest.iter().all(|&c| c == b'0')
        }
        DigitTrimMode::RoundHalfAwayFromZero => {
            int_rest.iter().all(u8::is_ascii_digit) && fract_rest.iter().all(u8::is_ascii_digit)
        }
    };
    if !discarded_are_valid {
        return None;
    }
    if exceeds(&magnitude, max) {
        return None;
    }
    Some(magnitude)
}

fn strip_leading_zeros(digits: &mut Vec<u8>) {
    let first = digits
        .iter()
        .position(|&c| c != b'0')
        .unwrap_or(digits.len());
    digits.drain(..first);
}

fn render(negative: bool, digits: &[u8], scale: usize) -> String {
    if digits.is_empty() {
        return "0".to_string();
    }
    let length = digits.len();
    let trailing_zeros = length - 1 - digits.iter().rposition(|&c| c != b'0').unwrap_or(0);
    let truncate = trailing_zeros.min(scale);
    let kept = &digits[..length - truncate];
    let fractional = scale - truncate;
    let mut out = String::with_capacity(length + 3);
    if negative {
        out.push('-');
    }
    if length < scale + 1 {
        out.push_str("0.");
        for _ in 0..scale - length {
            out.push('0');
        }
        out.push_str(std::str::from_utf8(kept).expect("digits are ASCII"));
    } else {
        let split = kept.len() - fractional;
        out.push_str(std::str::from_utf8(&kept[..split]).expect("digits are ASCII"));
        if fractional != 0 {
            out.push('.');
            out.push_str(std::str::from_utf8(&kept[split..]).expect("digits are ASCII"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn decimal_integer_comparison_preserves_fractional_and_large_integer_digits() {
        use std::cmp::Ordering::{Equal, Greater, Less};

        for (image, bound, expected) in [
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
                super::compare_image_to_integer(image, bound),
                expected,
                "{image} compared with {bound}"
            );
        }
    }

    use super::{
        DecimalKind, DigitTrimMode, NumericFromDoubleError, decimal_image_from_double, decompose,
        double, exceeds, from_double, from_string, from_string_strict, from_string_with_mode,
        image_to_numeric_coefficient, increment_digits, numeric_coefficient_from_double,
        numeric_coefficient_from_string, numeric_coefficient_image, numeric_coefficient_to_double,
        render, strip_leading_zeros,
    };

    fn numeric(s: &str) -> Option<String> {
        from_string_strict(s, DecimalKind::Numeric)
    }

    fn bignumeric(s: &str) -> Option<String> {
        from_string_strict(s, DecimalKind::BigNumeric)
    }

    fn repeat(digit: char, count: usize) -> String {
        std::iter::repeat_n(digit, count).collect()
    }

    fn random_magnitudes(seed: u64, modulus: u64, count: usize) -> Vec<String> {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        let mut magnitudes = Vec::with_capacity(count);
        for _ in 0..count {
            let length = (next() % modulus) as usize + 1;
            let mut digits = String::with_capacity(length);
            for _ in 0..length {
                digits.push(char::from(b'0' + (next() % 10) as u8));
            }
            magnitudes.push(digits);
        }
        magnitudes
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
                numeric_coefficient_image(coefficient),
                scaled(coefficient),
                "{coefficient}"
            );
        }
    }

    #[test]
    fn numeric_coefficient_string_route_matches_the_image_route() {
        #[rustfmt::skip]
        let seeds = [
            "0", "-0", "+1", ".5", "5.", "1e2", "1E+2", "1e-2",
            "1.000000004", "1.0000000004", "1.0000000005", "1.0000000006",
            "9.9999999994", "9.9999999995", "9.9999999996",
            "99999999999999999999999999999.999999999",
            "-99999999999999999999999999999.999999999",
            "99999999999999999999999999999.9999999994",
            "99999999999999999999999999999.9999999995",
            "100000000000000000000000000000",
            "1e999999999999999999999999999999999999999",
            "1e-999999999999999999999999999999999999999",
            "", ".", "e5", "1e", "1.2.3", "1\0", "１",
        ];
        let mut inputs: Vec<String> = seeds.into_iter().map(str::to_owned).collect();
        for space in [" ", "\t", "\n", "\u{b}", "\u{c}", "\r"] {
            inputs.push(format!("{space}-12.5000000005{space}"));
        }
        let mut state = 0x8ebc_6af0_9c88_c6e3_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..1_024 {
            let integer = ((u128::from(next()) << 64) | u128::from(next())) % 10_u128.pow(29);
            let fraction = next() % 10_000_000_000;
            let sign = if next() & 1 == 0 { "" } else { "-" };
            let exponent = if next() & 1 == 0 { "e0" } else { "E+0" };
            inputs.push(format!("{sign}{integer}.{fraction:010}{exponent}"));
        }

        for input in inputs {
            let coefficient = numeric_coefficient_from_string(&input);
            let image_oracle = from_string_with_mode(
                &input,
                DecimalKind::Numeric,
                DigitTrimMode::RoundHalfAwayFromZero,
            );
            assert_eq!(
                coefficient,
                image_oracle
                    .as_deref()
                    .and_then(image_to_numeric_coefficient),
                "the fixed-u128 and decimal-image parsers disagree for {input:?}"
            );
            assert_eq!(
                from_string(&input, DecimalKind::Numeric)
                    .as_deref()
                    .and_then(image_to_numeric_coefficient),
                coefficient,
                "the NUMERIC image wrapper changed the coefficient for {input:?}"
            );
        }
    }

    #[test]
    fn numeric_coefficient_double_route_matches_the_image_route() {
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
        let mut state = 0xe703_7ed1_a0b4_28db_u64;
        for _ in 0..4_096 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            inputs.push(f64::from_bits(state));
        }

        for input in inputs {
            let coefficient = numeric_coefficient_from_double(input);
            let image_oracle = decimal_image_from_double(input, DecimalKind::Numeric);
            assert_eq!(
                coefficient.ok(),
                image_oracle
                    .as_deref()
                    .and_then(image_to_numeric_coefficient),
                "the fixed-width and decimal-image routes disagree for bits {:016x}",
                input.to_bits()
            );
            assert_eq!(
                from_double(input, DecimalKind::Numeric)
                    .as_deref()
                    .and_then(image_to_numeric_coefficient),
                coefficient.ok(),
                "the NUMERIC image wrapper changed the coefficient for bits {:016x}",
                input.to_bits()
            );
            if !input.is_finite() {
                assert_eq!(coefficient, Err(NumericFromDoubleError::NonFinite));
            } else if image_oracle.is_none() {
                assert_eq!(coefficient, Err(NumericFromDoubleError::OutOfRange));
            }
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
            assert_eq!(numeric(input).as_deref(), want, "NUMERIC '{input}'");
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
            assert_eq!(bignumeric(input).as_deref(), want, "BIGNUMERIC '{input}'");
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
            ("--1", None), ("+-1", None), ("1-", None),
        ];
        for (input, want) in cases {
            assert_eq!(
                from_string(input, DecimalKind::Numeric).as_deref(),
                want,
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
            assert_eq!(
                super::bignumeric_image_to_numeric(input).as_deref(),
                want,
                "{input}"
            );
        }
    }

    #[test]
    fn converting_an_image_to_int64_rounds_half_away_from_zero() {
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
            assert_eq!(
                super::image_to_int64(input, DecimalKind::BigNumeric),
                want,
                "{input}"
            );
        }
    }

    fn textual_bignumeric_image_to_numeric(image: &str) -> Option<String> {
        let (negative, rest) = match image.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, image),
        };
        let (int_part, fract_part) = rest.split_once('.').unwrap_or((rest, ""));
        let fract = fract_part.as_bytes();
        let scale = DecimalKind::Numeric.scale();
        let mut digits: Vec<u8> = Vec::with_capacity(int_part.len() + scale);
        digits.extend_from_slice(int_part.as_bytes());
        for i in 0..scale {
            digits.push(*fract.get(i).unwrap_or(&b'0'));
        }
        if fract.get(scale).is_some_and(|&d| d >= b'5') {
            increment_digits(&mut digits);
        }
        strip_leading_zeros(&mut digits);
        if exceeds(&digits, DecimalKind::Numeric.max_magnitude(negative)) {
            return None;
        }
        Some(render(negative, &digits, scale))
    }

    fn textual_image_to_int64(image: &str) -> Option<i64> {
        let (negative, rest) = match image.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, image),
        };
        let (int_part, fract_part) = rest.split_once('.').unwrap_or((rest, ""));
        let mut digits: Vec<u8> = int_part.as_bytes().to_vec();
        strip_leading_zeros(&mut digits);
        if fract_part.as_bytes().first().is_some_and(|&d| d >= b'5') {
            increment_digits(&mut digits);
        }
        let mut result: i64 = 0;
        for &digit in &digits {
            result = result.checked_mul(10)?;
            let digit = i64::from(digit - b'0');
            result = if negative {
                result.checked_sub(digit)?
            } else {
                result.checked_add(digit)?
            };
        }
        Some(result)
    }

    fn image_of(kind: DecimalKind, negative: bool, magnitude: &str) -> String {
        let mut digits: Vec<u8> = magnitude.as_bytes().to_vec();
        strip_leading_zeros(&mut digits);
        render(negative, &digits, kind.scale())
    }

    #[test]
    fn the_coefficient_route_answers_what_the_textual_route_answered() {
        let mut magnitudes = vec![
            "0".to_string(),
            "1".to_string(),
            format!("4{}", repeat('9', 37)),
            format!("5{}", repeat('0', 37)),
            format!("5{}1", repeat('0', 36)),
            repeat('9', 38),
            format!("1{}", repeat('0', 38)),
            format!("4{}", repeat('9', 28)),
            format!("5{}", repeat('0', 28)),
            format!("5{}1", repeat('0', 27)),
            format!("9223372036854775807{}", repeat('0', 38)),
            format!("92233720368547758075{}", repeat('0', 37)),
            format!("9223372036854775808{}", repeat('0', 38)),
            format!("{}{}", repeat('9', 38), repeat('0', 29)),
            format!("{}{}5{}", repeat('9', 38), repeat('0', 29), repeat('0', 28)),
            "57896044618658097711785492504343953926634992332820282019728792003956564819967"
                .to_string(),
            "57896044618658097711785492504343953926634992332820282019728792003956564819968"
                .to_string(),
            "57896044618658097711785492504343953926634992332820282019728792003956564819969"
                .to_string(),
            repeat('9', 77),
        ];
        magnitudes.extend(random_magnitudes(0x51ed_2701_c0de_f00d, 76, 512));

        for magnitude in &magnitudes {
            for negative in [false, true] {
                let image = image_of(DecimalKind::BigNumeric, negative, magnitude);
                assert_eq!(
                    super::image_to_int64(&image, DecimalKind::BigNumeric),
                    textual_image_to_int64(&image),
                    "dividing the scale-38 coefficient by 10^38 must round `{image}` the way \
                     cutting the image at the point and reading the first discarded digit does"
                );
                assert_eq!(
                    super::bignumeric_image_to_numeric(&image),
                    textual_bignumeric_image_to_numeric(&image),
                    "dividing the scale-38 coefficient by 10^29 must round `{image}` the way \
                     keeping nine fractional digits and reading the tenth does"
                );
            }
        }
    }

    #[test]
    fn the_numeric_route_answers_what_the_bignumeric_route_answered() {
        let mut magnitudes = vec![
            "0".to_string(),
            "1".to_string(),
            format!("4{}", repeat('9', 8)),
            format!("5{}", repeat('0', 8)),
            format!("5{}1", repeat('0', 7)),
            repeat('9', 9),
            format!("1{}", repeat('0', 9)),
            format!("9223372036854775807{}", repeat('0', 9)),
            format!("92233720368547758074{}", repeat('0', 8)),
            format!("92233720368547758075{}", repeat('0', 8)),
            format!("9223372036854775808{}", repeat('0', 9)),
            repeat('9', 38),
            format!("1{}", repeat('0', 38)),
            format!("{}9", repeat('9', 38)),
        ];
        magnitudes.extend(random_magnitudes(0x9e_1d_c0_ff_ee_ba_5e_11, 39, 512));

        for magnitude in &magnitudes {
            for negative in [false, true] {
                let image = image_of(DecimalKind::Numeric, negative, magnitude);
                let numeric_route = super::image_to_int64(&image, DecimalKind::Numeric);
                assert_eq!(
                    numeric_route,
                    super::image_to_int64(&image, DecimalKind::BigNumeric),
                    "`CAST(NUMERIC '{image}' AS INT64)` is the constant fold and the executor's \
                     `numeric::to_int64` column read agreeing; a coefficient past 10^38 - 1 is out \
                     of `i64` range either way, so both reject"
                );
                assert_eq!(
                    numeric_route,
                    textual_image_to_int64(&image),
                    "dividing the scale-9 coefficient by 10^9 half away from zero must round \
                     `{image}` the way cutting at the point and reading the first discarded digit \
                     does"
                );
            }
        }
    }

    #[test]
    fn an_image_outside_the_numeric_domain_has_no_coefficient() {
        assert_eq!(
            super::image_to_numeric_coefficient("99999999999999999999999999999.999999999"),
            Some(super::NUMERIC_MAX_COEFFICIENT as i128),
            "NUMERIC's range is symmetric, so its two extrema are the packed +-(10^38 - 1)"
        );
        assert_eq!(
            super::image_to_numeric_coefficient("-99999999999999999999999999999.999999999"),
            Some(-(super::NUMERIC_MAX_COEFFICIENT as i128))
        );
        #[rustfmt::skip]
        let images = [
            "", "-", ".", "-.",
            "100000000000000000000000000000", "-100000000000000000000000000000",
            "1.0000000005", "1e9", "+1", " 1",
        ];
        for image in images {
            assert_eq!(
                super::image_to_numeric_coefficient(image),
                None,
                "`render` never produces `{image}` for a NUMERIC, so it is unreachable rather \
                 than accepted"
            );
        }
    }

    #[test]
    fn an_image_outside_the_bignumeric_domain_has_no_coefficient() {
        #[rustfmt::skip]
        let images = [
            "", "-", ".", "-.",
            "578960446186580977117854925043439539266.34992332820282019728792003956564819968",
            "-578960446186580977117854925043439539266.34992332820282019728792003956564819969",
            "1e38", "1.000000000000000000000000000000000000005", "+1", " 1",
        ];
        for image in images {
            assert_eq!(
                super::image_to_bignumeric_coefficient(image),
                None,
                "`render` never produces `{image}`, so it is unreachable rather than accepted"
            );
        }
        assert_eq!(
            super::image_to_bignumeric_coefficient(
                "-578960446186580977117854925043439539266.34992332820282019728792003956564819968"
            ),
            Some({
                let mut bytes = [0_u8; super::BIGNUMERIC_COEFFICIENT_BYTES];
                bytes[0] = 0x80;
                bytes
            }),
            "the negative bound is one past the positive one and is the single magnitude whose \
             two's-complement image has its sign bit set with nothing under it"
        );
    }

    #[test]
    fn a_bignumeric_image_round_trips_through_its_packed_coefficient() {
        #[rustfmt::skip]
        let images = [
            "0", "1", "-1", "1.5", "-1.5",
            "0.0000000000000000001",
            "10000000000000000000",
            "0.00000000000000000000000000000000000001",
            "-0.00000000000000000000000000000000000001",
            "578960446186580977117854925043439539266.34992332820282019728792003956564819967",
            "-578960446186580977117854925043439539266.34992332820282019728792003956564819968",
        ];
        for image in images {
            let coefficient =
                super::image_to_bignumeric_coefficient(image).expect("a renderable image");
            assert_eq!(
                super::bignumeric_coefficient_image(&coefficient),
                image,
                "the packed coefficient is what the engine stores, so reading it back must \
                 reproduce the image it was built from"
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
    fn a_numeric_coefficient_converts_to_the_nearest_double() {
        let scale = super::NUMERIC_SCALING_FACTOR as i128;
        let max = super::NUMERIC_MAX_COEFFICIENT as i128;
        let half = scale / 2;
        let mut coefficients = vec![0, 1, -1, max, -max, half - 1, half, half + 1, scale - 1];
        for bound in [i128::from(i64::MAX) * scale, i128::from(i64::MIN) * scale] {
            coefficients.extend([bound, bound + half - 1, bound + half, bound - half]);
        }
        for p in 0..38 {
            let t = 10_i128.pow(p);
            coefficients.extend([t, t - 1, t + 1, -t, -t + 1, -t - 1]);
        }
        for shift in [32, 64, 96] {
            let power = 1_i128 << shift;
            coefficients.extend([power - 1, power, power + 1, -power + 1, -power, -power - 1]);
        }
        coefficients.extend([10_i128.pow(32) + 1, -(10_i128.pow(32) + 1)]);
        let mut state = 0x1cea_5e11_ab1e_0f5e_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let raw = (((u128::from(next()) << 64) | u128::from(next())) as i128) >> (next() % 128);
            coefficients.push(raw % (max + 1));
        }

        let mut naive_disagreements = 0;
        for coefficient in coefficients {
            let image = numeric_coefficient_image(coefficient);
            let nearest: f64 = image.parse().expect("a rendered NUMERIC parses as f64");
            assert_eq!(
                numeric_coefficient_to_double(coefficient).to_bits(),
                nearest.to_bits(),
                "NUMERIC {image}"
            );
            if ((coefficient as f64) / 1e9).to_bits() != nearest.to_bits() {
                naive_disagreements += 1;
            }
        }
        assert!(
            naive_disagreements > 0,
            "`v as f64 / 1e9` agreed everywhere"
        );
    }

    #[test]
    fn the_range_bound_is_the_last_double_the_shift_test_admits() {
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
    fn the_early_returns_of_from_double_cannot_change_an_answer() {
        fn pow2(n: u32) -> Vec<u8> {
            let mut digits = vec![b'1'];
            for _ in 0..n {
                double(&mut digits);
            }
            digits
        }
        let scaled = |mantissa: u64, kind: DecimalKind| {
            let mut digits = mantissa.to_string().into_bytes();
            digits.resize(digits.len() + kind.scale(), b'0');
            digits
        };
        for kind in [DecimalKind::Numeric, DecimalKind::BigNumeric] {
            let bits = u32::try_from(kind.packed_bits()).expect("a positive width");
            let widest = scaled((1 << 53) - 1, kind);
            let half = pow2(bits - 1);
            assert!(
                exceeds(&half, &String::from_utf8(widest).expect("digits are ASCII")),
                "{kind:?}: 2^{} must exceed the widest scaled mantissa",
                bits - 1
            );
            let mut narrowest = scaled(1 << 52, kind);
            for _ in 0..bits - 1 {
                double(&mut narrowest);
            }
            assert!(
                exceeds(&narrowest, kind.max_magnitude(false)),
                "{kind:?}: the smallest value the guard rejects is out of range anyway"
            );
            for zero in [0.0_f64, -0.0_f64] {
                assert!(
                    decompose(zero).2 <= -kind.packed_bits(),
                    "{kind:?}: {zero} would take the first shift guard anyway"
                );
            }
            for input in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
                assert_eq!(decompose(input).2, 972);
                assert!(
                    decompose(input).2 >= kind.packed_bits() - 1,
                    "{kind:?}: {input} would take the second shift guard anyway"
                );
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
             the image and why analyze/main.rs pins the written answer"
        );

        let at_the_numeric_ceiling = "99999999999999999999999999999.999999999";
        assert_eq!(
            from_string(at_the_numeric_ceiling, DecimalKind::Numeric).as_deref(),
            Some(at_the_numeric_ceiling),
            "the service answers `SELECT x FROM UNNEST([CAST(1 AS NUMERIC), \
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
             which is what the service does not answer"
        );
    }
}
