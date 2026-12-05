//! Lowercase hexadecimal encoding of bytes, as `TO_HEX` and `FROM_HEX` use.

/// The two lowercase hexadecimal ASCII digits of `byte`, high nibble first.
pub fn byte_digits(byte: u8) -> [u8; 2] {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    [
        DIGITS[usize::from(byte >> 4)],
        DIGITS[usize::from(byte & 15)],
    ]
}

/// Appends two lowercase hexadecimal digits per byte to `out`.
pub fn to_hex(out: &mut String, bytes: &[u8]) {
    out.reserve(bytes.len() * 2);
    for &byte in bytes {
        out.extend(byte_digits(byte).map(char::from));
    }
}

/// Replaces `out` with the bytes that `text`'s hexadecimal digits spell, in
/// either case; an odd number of digits reads as if it had a leading `0`.
///
/// # Errors
///
/// BigQuery's message naming the offset of the first non-hexadecimal
/// character; `out` is then left unchanged.
pub fn from_hex(out: &mut Vec<u8>, text: &str) -> Result<(), String> {
    let digits = text.as_bytes();
    if let Some(offset) = digits.iter().position(|c| !c.is_ascii_hexdigit()) {
        return Err(format!(
            "Failed to decode invalid hexadecimal string due to character at offset {offset}: {text}"
        ));
    }
    out.clear();
    let mut nibble: Option<u8> = (digits.len() % 2 == 1).then_some(0);
    for &c in digits {
        let value = char::from(c)
            .to_digit(16)
            .expect("checked to be a hex digit") as u8;
        match nibble.take() {
            None => nibble = Some(value),
            Some(high) => out.push((high << 4) | value),
        }
    }
    Ok(())
}
