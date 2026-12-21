//! The digits of a double in `JSON` text.
//!
//! BigQuery prints them with Grisu2, whose digits always read back as the same
//! double but are not always the fewest or the nearest: 1e23 prints as
//! 9.999999999999999e+22. The standard library therefore cannot stand in.

use super::double::decompose;

/// More than the most digits Grisu2 writes, 17.
pub(super) const DIGIT_CAPACITY: usize = 20;

/// The digits of a positive finite `value` and the position of its decimal point relative to the
/// first of them.
pub(super) fn digits(value: f64, buffer: &mut [u8; DIGIT_CAPACITY]) -> (&str, i32) {
    let (mantissa, exponent) = decompose(value);
    // The value and the ends of the interval that rounds to it, with a common exponent.
    let shift = mantissa.leading_zeros();
    let exponent = exponent - shift as i32;
    let lower = if mantissa == 1 << 52 {
        (4 * mantissa - 1) << (shift - 2)
    } else {
        (2 * mantissa - 1) << (shift - 1)
    };
    let upper = (2 * mantissa + 1) << (shift - 1);

    let (power, power_exponent, decimal_exponent) = scaling_power(exponent);
    let scale = |x: u64| ((u128::from(x) * u128::from(power) + (1 << 63)) >> 64) as u64;
    let interval = Interval {
        lower: scale(lower) + 1,
        value: scale(mantissa << shift),
        upper: scale(upper) - 1,
        fraction_bits: -(exponent + power_exponent + 64) as u32,
    };
    let (length, dropped) = interval.digits(buffer);
    let digits = std::str::from_utf8(&buffer[..length]).expect("digits are ASCII");
    (digits, length as i32 + dropped - decimal_exponent)
}

/// A power of ten that brings a number with the binary `exponent` between 2^3 and 2^32, as its
/// upper 64 bits, their binary exponent, and its decimal exponent.
fn scaling_power(exponent: i32) -> (u64, i32, i32) {
    let least = -61 - exponent;
    let least_decimal = least * 78_913 / (1 << 18) + i32::from(least > 0);
    let index = (least_decimal + 307) / 8 + 6;
    let decimal_exponent = 8 * index - 348;
    let binary_exponent = ((decimal_exponent * 217_706) >> 16) - 63;
    (
        POWERS_OF_TEN[index as usize],
        binary_exponent,
        decimal_exponent,
    )
}

/// Fixed-point numbers with `fraction_bits`.
struct Interval {
    lower: u64,
    value: u64,
    upper: u64,
    fraction_bits: u32,
}

impl Interval {
    /// Writes the fewest digits of `upper` that leave a number in the interval, then moves the
    /// last digit towards `value`. Returns their count and how many integer digits they omit,
    /// or minus how many fraction digits they include.
    fn digits(&self, buffer: &mut [u8; DIGIT_CAPACITY]) -> (usize, i32) {
        let one = 1 << self.fraction_bits;
        let mut width = self.upper - self.lower;
        let mut distance = self.upper - self.value;
        let mut whole = (self.upper >> self.fraction_bits) as u32;
        let mut fraction = self.upper & (one - 1);
        let mut length = 0;
        let highest_power = whole.ilog10();
        let mut unit = 10_u32.pow(highest_power);
        for power in (0..=highest_power).rev() {
            buffer[length] = b'0' + (whole / unit) as u8;
            length += 1;
            whole %= unit;
            let rest = (u64::from(whole) << self.fraction_bits) + fraction;
            if rest <= width {
                let unit = u64::from(unit) << self.fraction_bits;
                approach(&mut buffer[length - 1], distance, width, rest, unit);
                return (length, power as i32);
            }
            unit /= 10;
        }
        for fraction_digits in 1.. {
            fraction *= 10;
            width *= 10;
            distance *= 10;
            buffer[length] = b'0' + (fraction >> self.fraction_bits) as u8;
            length += 1;
            fraction &= one - 1;
            if fraction <= width {
                approach(&mut buffer[length - 1], distance, width, fraction, one);
                return (length, -fraction_digits);
            }
        }
        unreachable!("the interval is wider than some power of ten")
    }
}

/// Lowers the last digit, worth `unit`, while that brings the number, `rest` below the upper end,
/// closer to the value, `distance` below it, and stays within `width`.
fn approach(digit: &mut u8, distance: u64, width: u64, mut rest: u64, unit: u64) {
    while rest < distance
        && width - rest >= unit
        && (rest + unit < distance || distance - rest > rest + unit - distance)
    {
        *digit -= 1;
        rest += unit;
    }
}

/// The upper 64 bits of 10^k for every eighth k from -348 to 340, rounded.
#[rustfmt::skip]
static POWERS_OF_TEN: [u64; 87] = [
    0xfa8fd5a0081c0288, 0xbaaee17fa23ebf76,
    0x8b16fb203055ac76, 0xcf42894a5dce35ea,
    0x9a6bb0aa55653b2d, 0xe61acf033d1a45df,
    0xab70fe17c79ac6ca, 0xff77b1fcbebcdc4f,
    0xbe5691ef416bd60c, 0x8dd01fad907ffc3c,
    0xd3515c2831559a83, 0x9d71ac8fada6c9b5,
    0xea9c227723ee8bcb, 0xaecc49914078536d,
    0x823c12795db6ce57, 0xc21094364dfb5637,
    0x9096ea6f3848984f, 0xd77485cb25823ac7,
    0xa086cfcd97bf97f4, 0xef340a98172aace5,
    0xb23867fb2a35b28e, 0x84c8d4dfd2c63f3b,
    0xc5dd44271ad3cdba, 0x936b9fcebb25c996,
    0xdbac6c247d62a584, 0xa3ab66580d5fdaf6,
    0xf3e2f893dec3f126, 0xb5b5ada8aaff80b8,
    0x87625f056c7c4a8b, 0xc9bcff6034c13053,
    0x964e858c91ba2655, 0xdff9772470297ebd,
    0xa6dfbd9fb8e5b88f, 0xf8a95fcf88747d94,
    0xb94470938fa89bcf, 0x8a08f0f8bf0f156b,
    0xcdb02555653131b6, 0x993fe2c6d07b7fac,
    0xe45c10c42a2b3b06, 0xaa242499697392d3,
    0xfd87b5f28300ca0e, 0xbce5086492111aeb,
    0x8cbccc096f5088cc, 0xd1b71758e219652c,
    0x9c40000000000000, 0xe8d4a51000000000,
    0xad78ebc5ac620000, 0x813f3978f8940984,
    0xc097ce7bc90715b3, 0x8f7e32ce7bea5c70,
    0xd5d238a4abe98068, 0x9f4f2726179a2245,
    0xed63a231d4c4fb27, 0xb0de65388cc8ada8,
    0x83c7088e1aab65db, 0xc45d1df942711d9a,
    0x924d692ca61be758, 0xda01ee641a708dea,
    0xa26da3999aef774a, 0xf209787bb47d6b85,
    0xb454e4a179dd1877, 0x865b86925b9bc5c2,
    0xc83553c5c8965d3d, 0x952ab45cfa97a0b3,
    0xde469fbd99a05fe3, 0xa59bc234db398c25,
    0xf6c69a72a3989f5c, 0xb7dcbf5354e9bece,
    0x88fcf317f22241e2, 0xcc20ce9bd35c78a5,
    0x98165af37b2153df, 0xe2a0b5dc971f303a,
    0xa8d9d1535ce3b396, 0xfb9b7cd9a4a7443c,
    0xbb764c4ca7a44410, 0x8bab8eefb6409c1a,
    0xd01fef10a657842c, 0x9b10a4e5e9913129,
    0xe7109bfba19c0c9d, 0xac2820d9623bf429,
    0x80444b5e7aa7cf85, 0xbf21e44003acdd2d,
    0x8e679c2f5e44ff8f, 0xd433179d9c8cb841,
    0x9e19db92b4e31ba9, 0xeb96bf6ebadf77d9,
    0xaf87023b9bf0ee6b,
];
