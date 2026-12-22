pub fn uses_word(sql: &str, word: &str) -> bool {
    let is_word_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let (sql, word) = (sql.to_ascii_lowercase(), word.to_ascii_lowercase());
    let bytes = sql.as_bytes();
    let mut from = 0;
    while let Some(at) = sql[from..].find(&word) {
        let start = from + at;
        let end = start + word.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        from = start + word.chars().next().map_or(1, char::len_utf8);
    }
    false
}

#[test]
fn a_word_is_found_where_no_letter_digit_or_underscore_touches_it() {
    for (sql, word) in [("SELECT * FROM TestTable", "testtable"), ("x.é.y", "é")] {
        assert!(uses_word(sql, word), "{sql}");
    }
    for (sql, word) in [("select realigned, align_me", "align"), ("xéy", "é")] {
        assert!(!uses_word(sql, word), "{sql}");
    }
}
