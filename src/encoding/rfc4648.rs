//! Base64 and base32 with the standard RFC 4648 alphabets, as `TO_BASE64`,
//! `FROM_BASE64`, `TO_BASE32` and `FROM_BASE32` use them.

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Appends the padded base64 encoding of `input` to `out`, or its base32
/// encoding when `base32`.
pub fn to_rfc4648(out: &mut String, input: &[u8], base32: bool) {
    let (alphabet, bits_per_symbol, group): (&[u8], u32, usize) = if base32 {
        (BASE32, 5, 8)
    } else {
        (BASE64, 6, 4)
    };
    let symbols = (input.len() * 8).div_ceil(bits_per_symbol as usize);
    let padded = symbols.next_multiple_of(group);
    out.reserve(padded);
    let mask = (1 << bits_per_symbol) - 1;
    let mut push_symbol = |value: u32| out.push(char::from(alphabet[(value & mask) as usize]));
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in input {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= bits_per_symbol {
            bits -= bits_per_symbol;
            push_symbol(acc >> bits);
        }
    }
    if bits > 0 {
        push_symbol(acc << (bits_per_symbol - bits));
    }
    out.extend(std::iter::repeat_n('=', padded - symbols));
}

/// Replaces `out` with the bytes that base64 `input`, or base32 when
/// `base32`, encodes.
///
/// Padding may be omitted but must be complete when present. Base64 input may
/// contain ASCII whitespace; base32 input may use lowercase letters.
///
/// # Errors
///
/// BigQuery's message for invalid input; `out` then holds a partial result.
pub fn from_rfc4648(out: &mut Vec<u8>, input: &str, base32: bool) -> Result<(), String> {
    if decode_base(out, input, base32) {
        Ok(())
    } else {
        Err(format!(
            "Failed to decode invalid base{} string",
            if base32 { "32" } else { "64" }
        ))
    }
}

fn decode_base(out: &mut Vec<u8>, s: &str, base32: bool) -> bool {
    out.clear();
    let (bits_per_symbol, group) = if base32 {
        (5u32, 8usize)
    } else {
        (6u32, 4usize)
    };
    let symbol = |b: u8| -> Option<u8> {
        if base32 {
            match b {
                b'A'..=b'Z' => Some(b - b'A'),
                b'a'..=b'z' => Some(b - b'a'),
                b'2'..=b'7' => Some(b - b'2' + 26),
                _ => None,
            }
        } else {
            match b {
                b'A'..=b'Z' => Some(b - b'A'),
                b'a'..=b'z' => Some(b - b'a' + 26),
                b'0'..=b'9' => Some(b - b'0' + 52),
                b'+' => Some(62),
                b'/' => Some(63),
                _ => None,
            }
        }
    };
    let mut symbols = 0usize;
    let mut padding = 0usize;
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in s.as_bytes() {
        if !base32 && crate::ascii::is_space(b) {
            continue;
        }
        if b == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return false;
        }
        let Some(v) = symbol(b) else { return false };
        symbols += 1;
        acc = (acc << bits_per_symbol) | u32::from(v);
        bits += bits_per_symbol;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    let remainder = symbols % group;
    if remainder != 0 && (remainder * bits_per_symbol as usize) % 8 >= bits_per_symbol as usize {
        return false;
    }
    if padding > 0 && (remainder == 0 || padding != group - remainder) {
        return false;
    }
    if base32 && acc & ((1 << bits) - 1) != 0 {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{from_rfc4648, to_rfc4648};

    #[test]
    fn encoding_matches_the_rfc_4648_test_vectors_and_decodes_back() {
        #[rustfmt::skip]
        let vectors = [
            ("", "", ""),
            ("f", "Zg==", "MY======"),
            ("fo", "Zm8=", "MZXQ===="),
            ("foo", "Zm9v", "MZXW6==="),
            ("foob", "Zm9vYg==", "MZXW6YQ="),
            ("fooba", "Zm9vYmE=", "MZXW6YTB"),
            ("foobar", "Zm9vYmFy", "MZXW6YTBOI======"),
        ];
        for (plain, base64, base32) in vectors {
            for (encoded, is_base32) in [(base64, false), (base32, true)] {
                let mut text = String::new();
                to_rfc4648(&mut text, plain.as_bytes(), is_base32);
                assert_eq!(text, encoded, "{plain:?} base32={is_base32}");
                let mut bytes = Vec::new();
                assert_eq!(from_rfc4648(&mut bytes, encoded, is_base32), Ok(()));
                assert_eq!(bytes, plain.as_bytes(), "{encoded:?}");
            }
        }
    }

    #[test]
    fn every_byte_value_round_trips_at_every_length_modulo_the_group() {
        let input: Vec<u8> = (0..=255).chain((0..=255).rev()).collect();
        for length in 0..=input.len() {
            for base32 in [false, true] {
                let mut text = String::new();
                to_rfc4648(&mut text, &input[..length], base32);
                let mut bytes = Vec::new();
                assert_eq!(from_rfc4648(&mut bytes, &text, base32), Ok(()), "{text}");
                assert_eq!(bytes, &input[..length], "length {length} base32={base32}");
            }
        }
    }
}
