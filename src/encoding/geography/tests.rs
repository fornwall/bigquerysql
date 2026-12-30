use super::{Options, from_text};

#[test]
fn wkt_whitespace_is_absl_ascii_isspace_including_the_vertical_tab() {
    for text in [
        "POINT(1\u{b}2)",
        "\u{b}POINT(1 2)",
        "POINT(1 2)\u{b}",
        "POINT\u{b}(1 2)",
        "POINT(\u{b}1 2\u{b})",
        "POINT(1\u{c}2)",
    ] {
        assert_eq!(
            from_text(text, Options::default()).map(|geography| geography.to_text()),
            Ok("POINT(1 2)".to_owned()),
            "real_bigquery executions 2026-10-14 of `SELECT ST_ASTEXT(ST_GEOGFROMTEXT(...))` \
             against bigquerytest-503519 read {text:?} as POINT(1 2)",
        );
    }
    assert_eq!(
        from_text("POINT\u{b}EMPTY", Options::default()).map(|geography| geography.to_text()),
        Ok("GEOMETRYCOLLECTION EMPTY".to_owned()),
    );
}
