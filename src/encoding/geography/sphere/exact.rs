//! Exact arithmetic on what doubles add up and multiply to, for the signs that doubles cannot
//! decide.

use std::cmp::Ordering;
use std::ops::{Add, Mul, Neg, Sub};

use super::Point;

/// An exact number: `digits`, in base 2⁶⁴ and the lowest first, times 2⁶⁴ to the power of
/// `exponent`. There are no zero digits at either end, and none in zero.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Exact {
    negative: bool,
    digits: Vec<u64>,
    exponent: i32,
}

impl From<f64> for Exact {
    fn from(value: f64) -> Exact {
        debug_assert!(value.is_finite());
        let bits = value.to_bits();
        let biased = ((bits >> 52) & 0x7ff) as i32;
        let fraction = bits & ((1 << 52) - 1);
        let (mantissa, exponent) = match biased {
            0 => (fraction, -1074),
            _ => (fraction | (1 << 52), biased - 1075),
        };
        let shifted = u128::from(mantissa) << exponent.rem_euclid(64);
        Exact::new(
            value.is_sign_negative(),
            vec![shifted as u64, (shifted >> 64) as u64],
            exponent.div_euclid(64),
        )
    }
}

impl Exact {
    fn new(negative: bool, mut digits: Vec<u64>, mut exponent: i32) -> Exact {
        while digits.last() == Some(&0) {
            digits.pop();
        }
        let zeros = digits.iter().take_while(|&&digit| digit == 0).count();
        digits.drain(..zeros);
        exponent += zeros as i32;
        if digits.is_empty() {
            exponent = 0;
        }
        Exact {
            negative: negative && !digits.is_empty(),
            digits,
            exponent,
        }
    }

    /// -1, 0 or 1.
    pub(super) fn sign(&self) -> i32 {
        match (self.digits.is_empty(), self.negative) {
            (true, _) => 0,
            (false, true) => -1,
            (false, false) => 1,
        }
    }

    pub(super) fn square(&self) -> Exact {
        self * self
    }

    fn digit(&self, position: i32) -> u64 {
        usize::try_from(position - self.exponent)
            .ok()
            .and_then(|at| self.digits.get(at).copied())
            .unwrap_or(0)
    }

    fn end(&self) -> i32 {
        self.exponent + self.digits.len() as i32
    }

    fn compare_magnitude(&self, other: &Exact) -> Ordering {
        let low = self.exponent.min(other.exponent);
        let high = self.end().max(other.end());
        (low..high)
            .rev()
            .map(|at| self.digit(at).cmp(&other.digit(at)))
            .find(|ordering| ordering.is_ne())
            .unwrap_or(Ordering::Equal)
    }

    fn add_signed(&self, other: &Exact, negate_other: bool) -> Exact {
        if other.digits.is_empty() {
            return self.clone();
        }
        let other_negative = other.negative != negate_other;
        if self.digits.is_empty() {
            return Exact {
                negative: other_negative,
                ..other.clone()
            };
        }
        let low = self.exponent.min(other.exponent);
        let high = self.end().max(other.end());
        let mut digits = Vec::with_capacity((high - low + 1) as usize);
        if self.negative == other_negative {
            let mut carry = 0;
            for at in low..=high {
                let sum = u128::from(self.digit(at)) + u128::from(other.digit(at)) + carry;
                digits.push(sum as u64);
                carry = sum >> 64;
            }
            return Exact::new(self.negative, digits, low);
        }
        let (larger, smaller, negative) = match self.compare_magnitude(other) {
            Ordering::Less => (other, self, other_negative),
            Ordering::Equal | Ordering::Greater => (self, other, self.negative),
        };
        let mut borrow = false;
        for at in low..high {
            let (digit, first) = larger.digit(at).overflowing_sub(smaller.digit(at));
            let (digit, second) = digit.overflowing_sub(u64::from(borrow));
            digits.push(digit);
            borrow = first || second;
        }
        Exact::new(negative, digits, low)
    }

    /// One more than the binary exponent of the leading bit; `None` for zero.
    pub(super) fn binary_exponent(&self) -> Option<i32> {
        let top = self.digits.last()?;
        Some(self.end() * 64 - top.leading_zeros() as i32)
    }

    /// The double nearest to this number times two to the power of `scale`.
    pub(super) fn to_f64(&self, scale: i32) -> f64 {
        let Some(exponent) = self.binary_exponent() else {
            return 0.0;
        };
        let top = self.digits.len() - 1;
        let next = top.checked_sub(1).map_or(0, |at| self.digits[at]);
        let both = (u128::from(self.digits[top]) << 64) | u128::from(next);
        let shifted = both << self.digits[top].leading_zeros();
        let (mut leading, rest) = ((shifted >> 64) as u64, shifted as u64);
        if rest != 0 || self.digits[..top.saturating_sub(1)].iter().any(|&d| d != 0) {
            // The conversion of an integer rounds to the nearest double, for which it needs to
            // see that something follows.
            leading |= 1;
        }
        let magnitude = multiply_by_power_of_two(leading as f64, exponent - 64 + scale);
        if self.negative { -magnitude } else { magnitude }
    }
}

/// `value` times two to the power of `exponent`.
pub(super) fn multiply_by_power_of_two(mut value: f64, mut exponent: i32) -> f64 {
    while exponent != 0 {
        let step = exponent.clamp(-1022, 1023);
        value *= f64::from_bits(((step + 1023) as u64) << 52);
        exponent -= step;
        if value == 0.0 || value.is_infinite() {
            break;
        }
    }
    value
}

impl Add for &Exact {
    type Output = Exact;
    fn add(self, other: &Exact) -> Exact {
        self.add_signed(other, false)
    }
}

impl Sub for &Exact {
    type Output = Exact;
    fn sub(self, other: &Exact) -> Exact {
        self.add_signed(other, true)
    }
}

impl Mul for &Exact {
    type Output = Exact;
    fn mul(self, other: &Exact) -> Exact {
        let mut digits = vec![0u64; self.digits.len() + other.digits.len()];
        for (at, &a) in self.digits.iter().enumerate() {
            let mut carry = 0;
            for (offset, &b) in other.digits.iter().enumerate() {
                let product = u128::from(a) * u128::from(b)
                    + u128::from(digits[at + offset])
                    + u128::from(carry);
                digits[at + offset] = product as u64;
                carry = (product >> 64) as u64;
            }
            digits[at + other.digits.len()] = carry;
        }
        Exact::new(
            self.negative != other.negative,
            digits,
            self.exponent + other.exponent,
        )
    }
}

impl Neg for Exact {
    type Output = Exact;
    fn neg(self) -> Exact {
        Exact {
            negative: !self.negative && !self.digits.is_empty(),
            ..self
        }
    }
}

/// A vector of exact coordinates.
#[derive(Debug, Clone)]
pub(super) struct ExactPoint(pub(super) [Exact; 3]);

impl From<Point> for ExactPoint {
    fn from(point: Point) -> ExactPoint {
        ExactPoint(point.0.map(Exact::from))
    }
}

impl ExactPoint {
    pub(super) fn dot(&self, other: &ExactPoint) -> Exact {
        let ([a, b, c], [x, y, z]) = (&self.0, &other.0);
        &(&(a * x) + &(b * y)) + &(c * z)
    }

    pub(super) fn cross(&self, other: &ExactPoint) -> ExactPoint {
        let ([a, b, c], [x, y, z]) = (&self.0, &other.0);
        ExactPoint([
            &(b * z) - &(c * y),
            &(c * x) - &(a * z),
            &(a * y) - &(b * x),
        ])
    }

    pub(super) fn norm2(&self) -> Exact {
        self.dot(self)
    }

    pub(super) fn is_zero(&self) -> bool {
        self.0.iter().all(|coordinate| coordinate.sign() == 0)
    }

    /// The nearest vector of doubles, scaled up where it would be too short to normalize.
    pub(super) fn to_normalizable(&self) -> Point {
        let largest = self.0.iter().filter_map(Exact::binary_exponent).max();
        let scale = match largest {
            Some(exponent) if exponent <= -242 => -exponent,
            _ => 0,
        };
        Point(self.0.each_ref().map(|coordinate| coordinate.to_f64(scale)))
    }
}
