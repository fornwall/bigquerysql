use crate::support::assert_parses;

#[test]
fn every_word_here_is_a_keyword_that_is_not_one() {
    assert_parses(&[
        "describe describe",
        "describe show",
        "show describe",
        "show show",
        "describe describe describe",
        "show materialized",
        "show materialized from x",
        "describe materialized views",
        "desc `desc`",
        "describe t FROM a-b.c",
        "show t FROM a-b.c",
    ]);
}
