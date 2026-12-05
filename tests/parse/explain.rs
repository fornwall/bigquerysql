use crate::support::assert_parses;

#[test]
fn explains_own_lookback_decides_whether_it_gives_one() {
    assert_parses(&[
        "EXPLAIN TABLE t",
        "EXPLAIN INSERT UPDATE t VALUES(1)",
        "CREATE PROCEDURE p() BEGIN SELECT 1; EXPLAIN TABLE t; END",
        "CREATE PROCEDURE p() BEGIN EXPLAIN ((TABLE t)); END",
        "CREATE PROCEDURE p() BEGIN EXPLAIN (((TABLE t))); END",
        "CREATE PROCEDURE p() BEGIN EXPLAIN @{a=1} TABLE t; END",
    ]);
}
