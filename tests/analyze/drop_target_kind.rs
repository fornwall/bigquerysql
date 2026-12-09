use super::{ACCEPTED, assert_outcomes};

#[test]
fn a_target_type_bigquery_lacks_is_refused_at_the_statement() {
    assert_outcomes(&[
        (
            "DROP INDEX i",
            "Unsupported target type INDEX in DROP statement at [1:1]",
        ),
        (
            "DROP CONSTANT c",
            "Unsupported target type CONSTANT in DROP statement at [1:1]",
        ),
        (
            "DROP DATABASE d",
            "Unsupported target type DATABASE in DROP statement at [1:1]",
        ),
        (
            "DROP SEQUENCE s",
            "Unsupported target type SEQUENCE in DROP statement at [1:1]",
        ),
        (
            "DROP APPROX VIEW v",
            "Unsupported target type APPROX VIEW in DROP statement at [1:1]",
        ),
        (
            "DROP LIVE TABLE lt",
            "Unsupported target type LIVE TABLE in DROP statement at [1:1]",
        ),
        (
            "DROP INDEX IF EXISTS i",
            "Unsupported target type INDEX in DROP statement at [1:1]",
        ),
        (
            "DROP SEQUENCE IF EXISTS s",
            "Unsupported target type SEQUENCE in DROP statement at [1:1]",
        ),
        // A hint moves only the statement start.
        (
            "@{a=1} DROP INDEX i",
            "Unsupported target type INDEX in DROP statement at [1:8]",
        ),
    ]);
}

#[test]
fn the_target_type_is_refused_before_the_name_is_read() {
    assert_outcomes(&[
        (
            "DROP INDEX a.b.c.d.e",
            "Unsupported target type INDEX in DROP statement at [1:1]",
        ),
        (
            "DROP DATABASE `a.b.c`",
            "Unsupported target type DATABASE in DROP statement at [1:1]",
        ),
        (
            "DROP SEQUENCE zz_no_such_ds.s",
            "Unsupported target type SEQUENCE in DROP statement at [1:1]",
        ),
        (
            "DROP CONSTANT zz_no_such_ds.c",
            "Unsupported target type CONSTANT in DROP statement at [1:1]",
        ),
    ]);
}

#[test]
fn a_clause_the_kind_cannot_carry_is_reported_before_the_target_type() {
    assert_outcomes(&[
        (
            "DROP INDEX i ON t",
            "DROP INDEX does not support the ON clause at [1:14]",
        ),
        (
            "DROP CONSTANT c ON t",
            "DROP CONSTANT does not support the ON clause at [1:17]",
        ),
        (
            "DROP INDEX i CASCADE",
            "Syntax error: 'CASCADE' is not supported for DROP INDEX at [1:14]",
        ),
        (
            "DROP LIVE TABLE lt RESTRICT",
            "Syntax error: 'RESTRICT' is not supported for DROP LIVE TABLE at [1:20]",
        ),
        (
            "DROP INDEX i (x)",
            "Syntax error: Parameters are only supported for DROP FUNCTION at [1:14]",
        ),
        (
            "DROP SEQUENCE s (x)",
            "Syntax error: Parameters are only supported for DROP FUNCTION at [1:17]",
        ),
        // DROP TABLE has a grammar of its own.
        (
            "DROP TABLE t (x)",
            "Syntax error: Unexpected \"(\" at [1:14]",
        ),
    ]);
}

#[test]
fn every_target_type_bigquery_analyzes_resolves() {
    assert_outcomes(&[
        ("DROP TABLE t", ACCEPTED),
        ("DROP TABLE IF EXISTS t", ACCEPTED),
        ("DROP VIEW v", ACCEPTED),
        ("DROP SCHEMA ds", ACCEPTED),
        ("DROP SCHEMA IF EXISTS ds CASCADE", ACCEPTED),
        ("DROP EXTERNAL SCHEMA ds", ACCEPTED),
        ("DROP MODEL m", ACCEPTED),
        ("DROP CONNECTION `p.us.c`", ACCEPTED),
        ("DROP PROCEDURE p", ACCEPTED),
    ]);
}
