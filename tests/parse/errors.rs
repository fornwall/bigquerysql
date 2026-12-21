use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{ErrorKind, parse, parse_statements};

#[test]
fn a_statement_equals_its_clone_and_no_other() {
    let inputs = [
        "select 1+2+3",
        "select 1<<2<<3",
        "select (x)[0].f[1]",
        "select (1+2)+3",
        "select (x).f(1).g()",
        "select a{b:1}{c:2}",
        "update t set a.(b.c)[0].d = 1 where true",
        "select a and b and c, d or e, f || g || h",
        "select case x when 1 then 2 else 3 end, case when a then b end",
        "select x between 1 and 2, y not in (1, 2), z is not null",
        "select cast(a as int64), safe_cast(b as string), extract(day from d)",
        "select [1, 2], (1, 2), struct(1 as a), interval 3 day",
        "select count(distinct x), sum(y) over (partition by z order by w)",
        "select @p, ?, @@sysvar, b'ab', 'x' 'y', date '2020-01-01'",
        "select exists(select 1), (select 1)",
        "select 1 from a, b join c on true, d",
        "select 1 from a join (b join c using (x)) on true",
        "select 1 from (select 1) s, unnest_placeholder t",
    ];
    for (i, a) in inputs.iter().enumerate() {
        let statement = parse(a).unwrap();
        let clone = statement.clone();
        assert_eq!(format!("{clone:?}"), format!("{statement:?}"));
        for (j, b) in inputs.iter().enumerate() {
            assert_eq!(statement == parse(b).unwrap(), i == j, "{a}\n{b}");
        }
    }
}

#[test]
fn a_bytes_literal_shortened_inside_a_character_shows_a_replacement_character() {
    let sql = format!("SELECT 1 b'{}'", "é".repeat(26));
    let error = parse(&sql).unwrap_err();
    let message = format!(
        "Syntax error: Expected end of input but got bytes literal b'{}\u{fffd}...'",
        "é".repeat(23)
    );
    assert_eq!(error.kind(), ErrorKind::Parse);
    assert_eq!(error.to_string(), format!("{message} at [1:10]"));
    assert_eq!(
        error.upstream_string(),
        format!("ERROR: {message} [at 1:10]")
    );
    assert_eq!(
        error.caret_string(&sql),
        format!("{message} at [1:10]\n{sql}\n         ^")
    );
}

#[test]
fn a_statement_of_a_list_may_also_end_in_a_semicolon() {
    let sql = "CREATE PRIVILEGE RESTRICTION ON SELECT ON TABLE t FOO";
    let error = parse_statements(sql).next().unwrap().unwrap_err();
    assert_eq!(
        error.upstream_string(),
        r#"ERROR: Syntax error: Expected ";" or end of input but got identifier "FOO" [at 1:51]"#
    );
}

/// Neither pair is told apart by upstream's tree or by BigQuery's answers, so the tree has no
/// field for it.
#[test]
fn a_word_without_effect_leaves_no_trace_in_the_tree() {
    for (without, with) in [
        (
            "ALTER TABLE t ALTER CONSTRAINT c     ENFORCED",
            "ALTER TABLE t ALTER CONSTRAINT c NOT ENFORCED",
        ),
        (
            "CREATE TABLE t (a INT64 GENERATED ALWAYS AS IDENTITY(   CYCLE))",
            "CREATE TABLE t (a INT64 GENERATED ALWAYS AS IDENTITY(NO CYCLE))",
        ),
    ] {
        assert_eq!(parse(without), parse(with));
        assert!(parse(with).is_ok());
    }
}
