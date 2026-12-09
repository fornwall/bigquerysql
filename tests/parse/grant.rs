use crate::nestings::ParseRoot;
use crate::support::{assert_accepts, assert_parses};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::parse_statements;

#[test]
fn every_grant_statement_the_parser_accepts() {
    assert_parses(&[
        "grant execute on script datascape.script_foo to 'group@google.com'",
        "grant select on materialized view foo to 'user@google.com'",
        "grant all on table a.b.c to 'x'",
        "grant all on options to 'x'",
        "grant options on t to 'x'",
        "grant `select` on `table` foo to 'x'",
        "grant select on t to ?",
        "grant all on t to 'a' 'b'",
        "GRANT ALL PRIVILEGES ON t TO 'x';",
        "drop privilege restriction if exists on select, update(a) on table foo.bar",
        "drop privilege restriction on select on view v",
        "ALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE x RESTRICT TO ('a')",
        "ALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE x ADD ('a')",
        "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE x",
        "CREATE OR REPLACE PRIVILEGE RESTRICTION ON SELECT ON TABLE x",
        "CREATE PRIVILEGE RESTRICTION IF NOT EXISTS ON SELECT ON TABLE x RESTRICT TO ('a')",
        "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t;",
        "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t RESTRICT TO ()",
        "CREATE PRIVILEGE RESTRICTION ON SELECT, INSERT ON TABLE t RESTRICT TO ('a', 'b')",
        "CREATE PRIVILEGE RESTRICTION ON SELECT(a) ON TABLE t",
        "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t RESTRICT TO (@p, @@v, ?)",
        "ALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE t ADD IF NOT EXISTS ('a')",
        "ALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE t REMOVE IF EXISTS ('a')",
        "ALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE t ADD ('a'), REMOVE ('b')",
        "ALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE t.u.v RESTRICT TO ()",
        "ALTER PRIVILEGE RESTRICTION IF EXISTS ON SELECT ON TABLE t RESTRICT TO ('a')",
    ]);
}

#[test]
fn a_privilege_restrictions_tail_is_judged_by_its_enclosing_statement_rule() {
    assert_accepts(
        ParseRoot::Script,
        &["BEGIN CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t; END"],
    );

    let sql = "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t FOO";
    let err = parse_statements(sql)
        .next()
        .expect("one statement")
        .expect_err("a leftover token");
    assert_eq!(
        err.upstream_string(),
        r#"ERROR: Syntax error: Expected ";" or end of input but got identifier "FOO" [at 1:51]"#
    );
}
