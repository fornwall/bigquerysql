//! BigQuery's text and binary encodings of SQL values.
//!
//! Analysis uses these to parse and print literals and to fold constant casts;
//! an execution engine can reuse them so the values it parses and prints match
//! BigQuery byte for byte. Each submodule covers one family of values. Every
//! function is pure: none reads a clock, a time zone database or the
//! environment.

pub mod civil;
pub mod decimal;
pub mod double;
pub mod geography;
pub mod hex;
pub mod int64;
pub mod interval;
pub mod json;
mod json_dtoa;
pub mod literal;
pub mod parse_decimal;
pub mod project;
pub mod range;
pub mod rfc4648;
pub mod temporal;
pub mod text;
pub(crate) mod unicode_version;

use crate::ascii::is_space_char;

fn trim_ascii_space(text: &str) -> &str {
    text.trim_matches(is_space_char)
}

/// Whether `text` starts with `-`, and `text` without its sign, if any.
fn split_sign(text: &str) -> (bool, &str) {
    match text.strip_prefix('-') {
        Some(unsigned) => (true, unsigned),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    }
}

/// Takes one of `chars` off the front of `text`.
fn take_char<const N: usize>(text: &mut &str, chars: [char; N]) -> Option<()> {
    *text = text.strip_prefix(chars)?;
    Some(())
}

/// Takes up to `max` digits off the front of `text`.
fn take_digits<'a>(text: &mut &'a str, max: usize) -> &'a str {
    let digits = text.bytes().take(max).take_while(u8::is_ascii_digit);
    let (digits, rest) = text.split_at(digits.count());
    *text = rest;
    digits
}

fn strip_hex_prefix(unsigned: &str) -> Option<&str> {
    unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
}

/// An endless reproducible sequence of random numbers.
#[cfg(test)]
fn random_numbers(seed: u64) -> impl Iterator<Item = u64> {
    std::iter::successors(Some(seed), |&state| {
        let state = state ^ (state << 13);
        let state = state ^ (state >> 7);
        Some(state ^ (state << 17))
    })
    .skip(1)
}
