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

use crate::ascii::is_space;

fn trim_ascii_space(text: &str) -> &str {
    let bytes = text.as_bytes();
    let start = bytes
        .iter()
        .position(|&c| !is_space(c))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&c| !is_space(c))
        .map_or(start, |last| last + 1);
    &text[start..end]
}

fn split_sign(bytes: &[u8]) -> (bool, &[u8]) {
    match bytes {
        [b'-', unsigned @ ..] => (true, unsigned),
        [b'+', unsigned @ ..] => (false, unsigned),
        _ => (false, bytes),
    }
}
