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
fn uses_word_matches_whole_words_only() {
    assert!(uses_word(
        "SELECT * FROM t ALIGN (PERIOD INTERVAL 1 MINUTE)",
        "align"
    ));
    assert!(!uses_word("select realigned from t", "align"));
    assert!(!uses_word("select align_me from t", "align"));
}

#[test]
fn table_references_match_whole_identifiers() {
    assert!(uses_word("SELECT * FROM TestTable", "testtable"));
    assert!(uses_word(
        "select a from tableenumstructproto t",
        "TableEnumStructProto"
    ));
    assert!(uses_word("xt.t.t", "t.t"));
    assert!(!uses_word("SELECT * FROM Table10", "Table1"));
    assert!(!uses_word("SELECT * FROM MyTable1", "Table1"));
    assert!(!uses_word("SELECT * FROM TestTable", "OtherTable"));
}

#[test]
fn a_multibyte_needle_advances_by_a_whole_character() {
    assert!(!uses_word("xéy", "é"));
    assert!(uses_word("x.é.y", "é"));
}
