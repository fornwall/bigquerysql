use super::{ACCEPTED_OUTRIGHT, assert_service_replies, assert_upstream_replies, resolved};

// BigQuery refuses the hints its query plan keeps unpositioned, naming exactly one: the shorthand
// `@5` by its long form, a qualified name without its qualifier, a quoted one without backquotes.
#[test]
fn a_hint_the_query_plan_keeps_is_refused_by_name() {
    assert_service_replies(&[
        (
            "SELECT @{made_up_hint=5} 1",
            "Unexpected identifier \"made_up_hint\"",
        ),
        (
            "@{made_up_hint=5} SELECT 1",
            "Unexpected identifier \"made_up_hint\"",
        ),
        ("@5 SELECT 1", "Unexpected identifier \"num_shards\""),
        (
            "SELECT @{a=1} x FROM t @{b=2}",
            "Unexpected identifier \"b\"",
        ),
        ("@{a=1} SELECT @{b=2} 1", "Unexpected identifier \"b\""),
        (
            "SELECT @{a=1} (SELECT @{b=2} 1)",
            "Unexpected identifier \"b\"",
        ),
        (
            "SELECT SUM(x) OVER (PARTITION @{a=1} BY label) FROM t @{b=2}",
            "Unexpected identifier \"b\"",
        ),
        (
            "SELECT SUM(x) OVER (PARTITION @{a=1} BY label) FROM t",
            "Unexpected identifier \"a\"",
        ),
        (
            "SELECT x FROM t @{b=2} UNION @{a=1} ALL SELECT x FROM t",
            "Unexpected identifier \"b\"",
        ),
        (
            "SELECT @{sys.made_up_hint=5} 1",
            "Unexpected identifier \"made_up_hint\"",
        ),
        (
            "SELECT @{`made up hint`=5} 1",
            "Unexpected identifier \"made up hint\"",
        ),
        (
            "SELECT x FROM t GROUP @{a=1} BY x",
            "Unexpected identifier \"a\"",
        ),
        (
            "SELECT 1 AS z FROM t a JOIN @{a=1} t b ON a.x = b.x",
            "Unexpected identifier \"a\"",
        ),
        (
            "SELECT y FROM UNNEST([1,2]) @{a=1} AS y",
            "Unexpected identifier \"a\"",
        ),
        (
            "CREATE TABLE tt AS SELECT @{a=1} 1 AS x",
            "Unexpected identifier \"a\"",
        ),
        ("@{a=1} ASSERT TRUE", "Unexpected identifier \"a\""),
    ]);
}

// The named hint is the deepest one in the first branch that carries one: a scan's input
// outranks its expressions, and a join's left outranks its right whatever their depths.
#[test]
fn the_named_hint_is_the_first_branchs_deepest() {
    assert_service_replies(&[
        (
            "SELECT 1 AS z FROM t @{shallow=1} a JOIN (SELECT @{deep=2} * FROM t) b ON a.x = b.x",
            "Unexpected identifier \"shallow\"",
        ),
        (
            "SELECT 1 AS z FROM (SELECT @{deep=2} * FROM t) a JOIN t @{shallow=1} b ON a.x = b.x",
            "Unexpected identifier \"deep\"",
        ),
        (
            "SELECT 1 AS z FROM t @{h1=1} a JOIN t @{h2=2} b ON a.x = b.x",
            "Unexpected identifier \"h1\"",
        ),
        (
            "SELECT 1 AS z FROM t @{h1=1} a JOIN t b ON a.x = b.x JOIN t @{h3=3} c ON a.x = c.x",
            "Unexpected identifier \"h1\"",
        ),
        (
            "SELECT 1 AS z FROM t a JOIN @{j=9} t @{h2=2} b ON a.x = b.x",
            "Unexpected identifier \"h2\"",
        ),
        (
            "SELECT 1 AS z FROM t @{h1=1} a JOIN @{j=9} t b ON a.x = b.x",
            "Unexpected identifier \"h1\"",
        ),
        (
            "SELECT @{p=1} (SELECT @{q=2} 1) AS y FROM t",
            "Unexpected identifier \"q\"",
        ),
        (
            "SELECT @{p=1} (SELECT @{q=2} 1) AS y FROM t @{t3=3}",
            "Unexpected identifier \"t3\"",
        ),
        (
            "SELECT @{a=1} x FROM t @{t3=3} WHERE x IN (SELECT @{b=2} x FROM t)",
            "Unexpected identifier \"t3\"",
        ),
        (
            "SELECT @{a=1} COUNT(*) AS n FROM t @{t3=3} GROUP @{g=2} BY label",
            "Unexpected identifier \"t3\"",
        ),
        (
            "SELECT 1 AS z FROM (SELECT @{d1=1} * FROM (SELECT @{d2=2} * FROM t)) a \
             JOIN t @{s=3} b ON a.x = b.x",
            "Unexpected identifier \"d2\"",
        ),
        (
            "SELECT 1 AS z FROM t @{s=3} a \
             JOIN (SELECT @{d1=1} * FROM (SELECT @{d2=2} * FROM t)) b ON a.x = b.x",
            "Unexpected identifier \"s\"",
        ),
    ]);
}

// BigQuery never looks inside a hint's value for another hint.
#[test]
fn a_hint_nested_in_a_hint_value_is_invisible() {
    assert_service_replies(&[
        (
            "SELECT LENGTH(label) @{h=(SELECT @{g=1} 1)} FROM t",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT COUNT(*) @{h=(SELECT @{g=1} 1)} FROM t",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT EXISTS @{h=(SELECT @{g=1} 1)} (SELECT 1)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT 1 IN @{h=(SELECT @{g=1} 1)} (SELECT 1)",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT SUM(x) OVER (ORDER @{h=(SELECT @{g=1} 1)} BY label) FROM t",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "WITH w AS (SELECT 1 AS x) SELECT * FROM w @{h=(SELECT @{g=1} 1)}",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "SELECT @{h=(SELECT @{g=1} 1)} 1",
            "Unexpected identifier \"h\"",
        ),
        (
            "SELECT 1 AS y FROM t @{h=(SELECT @{g=1} 1)}",
            "Unexpected identifier \"h\"",
        ),
        (
            "SELECT @{h1=(SELECT @{g=1} 1), h2=2} 1",
            "Unexpected identifier \"h1\"",
        ),
        (
            "SELECT @{h=(SELECT @{g=1} 1)} x FROM t @{t2=2}",
            "Unexpected identifier \"t2\"",
        ),
    ]);
}

// A statement hint on a statement BigQuery runs as a DDL job draws its own sentence; on CREATE
// TABLE AS SELECT, CREATE MODEL, ASSERT and EXPORT DATA it draws `Unexpected identifier`.
#[test]
fn a_statement_hint_on_a_ddl_job_is_unsupported() {
    assert_service_replies(&[
        (
            "@{a=1} CREATE TABLE tt (x INT64)",
            "Hints (@{...}) are unsupported.",
        ),
        ("@{a=1} CREATE SCHEMA s", "Hints (@{...}) are unsupported."),
        (
            "@{a=1} DROP TABLE IF EXISTS tt",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} ALTER TABLE t SET OPTIONS(description='x')",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} CREATE VIEW v AS SELECT 1 AS x",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} CREATE FUNCTION f(x INT64) AS (x+1)",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} CREATE TABLE FUNCTION tf() AS (SELECT 1 AS x)",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} DROP ROW ACCESS POLICY IF EXISTS p ON t",
            "Hints (@{...}) are unsupported.",
        ),
    ]);
}

// The query-plan hint refusal is the last rule BigQuery reaches; the DDL-job one is the first.
#[test]
fn the_query_plan_hint_refusal_answers_last_and_the_ddl_one_first() {
    assert_service_replies(&[
        (
            "SELECT @{a=1} 1 AS x FROM (SELECT 1 AS y) TABLESAMPLE BERNOULLI (10 PERCENT)",
            "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
        ),
        (
            "SELECT @{a=1} 1 AS x FROM (SELECT 1 AS y) TABLESAMPLE SYSTEM (10 ROWS)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        (
            "SELECT @{a=1} COLLATE(label, 'binary') FROM t",
            "Collation 'binary' in collate function is not supported.",
        ),
        (
            "SELECT @{a=1} 1 AS x EXCEPT ALL SELECT 1",
            "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
        ),
        (
            "@{a=1} CREATE TABLE tt (x INT64) CLUSTER BY x, x",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} CREATE VIEW v OPTIONS(use_longest_match=true) AS SELECT 1 AS x",
            "Hints (@{...}) are unsupported.",
        ),
    ]);
}

// DML is accepted without measurement: BigQuery's free tier cannot dry-run it.
#[test]
fn a_hint_where_the_plan_keeps_none_is_accepted() {
    assert_service_replies(&[
        ("SELECT LENGTH(label) @{a=1} FROM t", ACCEPTED_OUTRIGHT),
        ("SELECT COUNT(*) @{a=1} FROM t", ACCEPTED_OUTRIGHT),
        ("SELECT SUM(x) @{a=1} OVER () FROM t", ACCEPTED_OUTRIGHT),
        (
            "SELECT SUM(x) OVER (ORDER @{a=1} BY label) FROM t",
            ACCEPTED_OUTRIGHT,
        ),
        ("SELECT EXISTS @{a=1} (SELECT 1)", ACCEPTED_OUTRIGHT),
        ("SELECT 1 IN @{a=1} (SELECT 1)", ACCEPTED_OUTRIGHT),
        (
            "WITH w AS (SELECT 1 AS x) SELECT * FROM w @{a=1}",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "WITH RECURSIVE w AS (SELECT 1 AS x UNION @{a=1} ALL SELECT x+1 FROM w WHERE x<3) \
             SELECT * FROM w",
            ACCEPTED_OUTRIGHT,
        ),
        ("CREATE VIEW v AS SELECT @{a=1} 1 AS x", ACCEPTED_OUTRIGHT),
        (
            "CREATE FUNCTION f() AS ((SELECT @{a=1} 1))",
            ACCEPTED_OUTRIGHT,
        ),
        ("@{a=1} DELETE FROM KeyValue WHERE true", ACCEPTED_OUTRIGHT),
    ]);
}

#[test]
fn a_hint_value_resolves_with_nothing_in_scope() {
    assert_upstream_replies(&[
        (
            "SELECT LENGTH(label) @{h=(nosuchname)} FROM t",
            "ERROR: Unrecognized name: nosuchname [at 1:27]",
        ),
        (
            "SELECT LENGTH(label) @{h=a.b} FROM t",
            "ERROR: Unrecognized name: a [at 1:26]",
        ),
        (
            "SELECT LENGTH(label) @{h=@bad_param} FROM t",
            "ERROR: Query parameter 'bad_param' not found [at 1:26]",
        ),
    ]);
}

#[test]
fn a_bare_name_as_a_hint_value_is_a_string() {
    let dump = resolved("SELECT LENGTH(label) @{h=someword} FROM t");
    assert!(dump.contains("h := Literal(String"), "{dump}");
}

#[test]
fn an_analytic_calls_hint_is_dropped() {
    let dump = resolved("SELECT SUM(x) @{a=1} OVER () FROM t");
    assert!(!dump.contains("hints"), "{dump}");
}
