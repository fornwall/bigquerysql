//! Base64 and base32 with the standard RFC 4648 alphabets, as `TO_BASE64`,
//! `FROM_BASE64`, `TO_BASE32` and `FROM_BASE32` use them.

/// One of the two encodings.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Base {
    /// Five bits a symbol, in groups of eight symbols.
    Base32,
    /// Six bits a symbol, in groups of four symbols.
    Base64,
}

impl Base {
    /// The symbols, the bits each stands for, and how many symbols stand for whole bytes.
    const fn parts(self) -> (&'static [u8], u32, usize) {
        match self {
            Base::Base32 => (b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", 5, 8),
            Base::Base64 => (
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/",
                6,
                4,
            ),
        }
    }

    /// The value of each byte that is a symbol, and `u8::MAX` for the others.
    const fn values(self) -> [u8; 256] {
        let (alphabet, ..) = self.parts();
        let mut values = [u8::MAX; 256];
        let mut value = 0;
        while value < alphabet.len() {
            let symbol = alphabet[value];
            if matches!(self, Base::Base32) {
                values[symbol.to_ascii_lowercase() as usize] = value as u8;
            }
            values[symbol as usize] = value as u8;
            value += 1;
        }
        values
    }

    /// Appends the padded encoding of `input` to `out`.
    pub fn encode(self, out: &mut String, input: &[u8]) {
        let (alphabet, bits_per_symbol, group) = self.parts();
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

    /// Replaces `out` with the bytes that `input` encodes.
    ///
    /// Padding may be omitted but must be complete when present. Base64 input may
    /// contain ASCII whitespace; base32 input may use lowercase letters.
    ///
    /// # Errors
    ///
    /// BigQuery's message for invalid input; `out` then holds a partial result.
    pub fn decode(self, out: &mut Vec<u8>, input: &str) -> Result<(), String> {
        static VALUES: [[u8; 256]; 2] = [Base::Base32.values(), Base::Base64.values()];
        let values = &VALUES[self as usize];
        let (_, bits_per_symbol, group) = self.parts();
        out.clear();
        let mut symbols = 0_usize;
        let mut padding = 0;
        let mut acc: u32 = 0;
        let mut bits: u32 = 0;
        let mut is_valid = true;
        for &byte in input.as_bytes() {
            if self == Base::Base64 && crate::ascii::is_space(byte) {
                continue;
            }
            if byte == b'=' {
                padding += 1;
                continue;
            }
            let value = values[usize::from(byte)];
            if padding > 0 || value == u8::MAX {
                is_valid = false;
                break;
            }
            symbols += 1;
            acc = (acc << bits_per_symbol) | u32::from(value);
            bits += bits_per_symbol;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        // Only base32 decoding refuses set bits past the last byte.
        let has_spare_bits = self == Base::Base32 && acc & ((1 << bits) - 1) != 0;
        let is_padded = padding == 0 || padding == symbols.next_multiple_of(group) - symbols;
        if is_valid && bits < bits_per_symbol && is_padded && !has_spare_bits {
            return Ok(());
        }
        let base = if self == Base::Base32 { 32 } else { 64 };
        Err(format!("Failed to decode invalid base{base} string"))
    }
}

#[cfg(test)]
mod tests {
    use super::Base::{self, Base32, Base64};

    fn round_trip(base: Base, plain: &[u8]) -> String {
        let mut text = String::new();
        base.encode(&mut text, plain);
        let mut bytes = Vec::new();
        assert_eq!(base.decode(&mut bytes, &text), Ok(()), "{text:?}");
        assert_eq!(bytes, plain, "{text:?}");
        text
    }

    #[test]
    fn encoding_matches_the_rfc_4648_test_vectors_and_decodes_back() {
        for (plain, base64, base32) in [
            ("", "", ""),
            ("f", "Zg==", "MY======"),
            ("fo", "Zm8=", "MZXQ===="),
            ("foo", "Zm9v", "MZXW6==="),
            ("foob", "Zm9vYg==", "MZXW6YQ="),
            ("fooba", "Zm9vYmE=", "MZXW6YTB"),
            ("foobar", "Zm9vYmFy", "MZXW6YTBOI======"),
        ] {
            assert_eq!(round_trip(Base64, plain.as_bytes()), base64);
            assert_eq!(round_trip(Base32, plain.as_bytes()), base32);
        }
    }

    #[test]
    fn every_byte_value_round_trips_at_every_length_modulo_the_group() {
        let input: Vec<u8> = (0..=255).chain((0..=255).rev()).collect();
        for length in 0..=input.len() {
            round_trip(Base32, &input[..length]);
            round_trip(Base64, &input[..length]);
        }
    }
}
