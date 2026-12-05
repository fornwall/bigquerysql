use super::{assert_upstream_replies, catalog, err, resolved};
use bigquerysql::analyze;

#[test]
fn a_hint_the_query_plan_keeps_is_refused_by_name() {
    for (sql, refusal) in [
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
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            refusal,
            "`{sql}` answered {error:?}. BigQuery keeps the hints its query plan carries and \
             refuses them unpositioned, naming exactly one. Dry runs 2026-08-02 on \
             sq_scratch.sweep: `@5 SELECT 1` → `Unexpected identifier \"num_shards\"` (the \
             shorthand rewritten to its long form), `SELECT @{{bigquery.made_up_hint=5}} 1` → \
             `\"made_up_hint\"` (the qualifier is not in the sentence), and `SELECT @{{`made up \
             hint`=5}} 1` → `\"made up hint\"` (no backquotes)",
        );
    }
}

#[test]
fn the_hint_the_plan_answers_with_is_the_first_branchs_deepest_and_not_the_innermost() {
    for (sql, refusal) in [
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
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            refusal,
            "`{sql}` answered {error:?}. \"Innermost\" is refuted here in both directions (dry \
             runs 2026-08-02 on sq_scratch.sweep). What the service names is the deepest hint in \
             the first branch that carries one: a scan's input outranks its expressions, and a \
             join's left outranks its right whatever their depths",
        );
    }
}

#[test]
fn a_hint_nested_in_another_hints_value_is_not_a_hint_the_plan_keeps() {
    for sql in [
        "SELECT LENGTH(label) @{h=(SELECT @{g=1} 1)} FROM t",
        "SELECT COUNT(*) @{h=(SELECT @{g=1} 1)} FROM t",
        "SELECT EXISTS @{h=(SELECT @{g=1} 1)} (SELECT 1)",
        "SELECT 1 IN @{h=(SELECT @{g=1} 1)} (SELECT 1)",
        "SELECT SUM(x) OVER (ORDER @{h=(SELECT @{g=1} 1)} BY label) FROM t",
        "WITH w AS (SELECT 1 AS x) SELECT * FROM w @{h=(SELECT @{g=1} 1)}",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "`{sql}` should stand: the service never looks inside a hint's own value for \
             another hint, so a nested one cannot revive a position the plan keeps nothing of. \
             Dry runs 2026-08-02 accept every one of these outright",
        );
    }
    for (sql, refusal) in [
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
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            refusal,
            "`{sql}` answered {error:?}. Where the position *is* one the plan keeps, the hint \
             that owns the value is named and the nested one is still invisible (dry runs \
             2026-08-02)",
        );
    }
}

#[test]
fn a_statement_hint_on_a_ddl_job_is_refused_by_the_other_sentence() {
    for sql in [
        "@{a=1} CREATE TABLE tt (x INT64)",
        "@{a=1} CREATE SCHEMA s",
        "@{a=1} DROP TABLE IF EXISTS tt",
        "@{a=1} ALTER TABLE t SET OPTIONS(description='x')",
        "@{a=1} CREATE VIEW v AS SELECT 1 AS x",
        "@{a=1} CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x",
        "@{a=1} CREATE FUNCTION f(x INT64) AS (x+1)",
        "@{a=1} CREATE TABLE FUNCTION tf() AS (SELECT 1 AS x)",
        "@{a=1} DROP ROW ACCESS POLICY IF EXISTS p ON t",
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            "Hints (@{...}) are unsupported.",
            "`{sql}` answered {error:?}. A statement-level hint on a statement BigQuery runs \
             as a DDL job draws its own sentence rather than the query plan's — dry runs \
             2026-08-02, where `@{{a=1}} CREATE OR REPLACE TABLE … AS SELECT 1 AS x`, `@{{a=1}} \
             CREATE MODEL … AS SELECT …`, `@{{a=1}} ASSERT TRUE` and `@{{a=1}} EXPORT DATA … AS \
             SELECT 1 AS x` answer `Unexpected identifier \"a\"` instead",
        );
    }
}

#[test]
fn every_other_refusal_outranks_the_query_plan_hint_and_none_outranks_the_ddl_one() {
    for (sql, refusal) in [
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
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            refusal,
            "`{sql}` answered {error:?}. The query-plan hint refusal is the last thing the \
             service reaches — dry runs 2026-08-02 prefixing `@{{a=1}} ` to each of these \
             answer the other rule's sentence, unchanged",
        );
    }
    for (sql, refusal) in [
        (
            "@{a=1} CREATE TABLE tt (x INT64) CLUSTER BY x, x",
            "Hints (@{...}) are unsupported.",
        ),
        (
            "@{a=1} CREATE VIEW v OPTIONS(use_longest_match=true) AS SELECT 1 AS x",
            "Hints (@{...}) are unsupported.",
        ),
    ] {
        let error = err(sql);
        assert_eq!(
            error.bigquery_string(),
            refusal,
            "`{sql}` answered {error:?}. The DDL-job sentence is the *first* — dry runs \
             2026-08-02 answer `Hints (@{{...}}) are unsupported.` where the same statements \
             without the hint answer the cluster-by and option refusals",
        );
    }
}

#[test]
fn the_hint_positions_bigquery_keeps_nothing_of_are_resolved_and_accepted() {
    for sql in [
        "SELECT LENGTH(label) @{a=1} FROM t",
        "SELECT COUNT(*) @{a=1} FROM t",
        "SELECT SUM(x) @{a=1} OVER () FROM t",
        "SELECT SUM(x) OVER (ORDER @{a=1} BY label) FROM t",
        "SELECT EXISTS @{a=1} (SELECT 1)",
        "SELECT 1 IN @{a=1} (SELECT 1)",
        "WITH w AS (SELECT 1 AS x) SELECT * FROM w @{a=1}",
        "WITH RECURSIVE w AS (SELECT 1 AS x UNION @{a=1} ALL SELECT x+1 FROM w WHERE x<3) \
         SELECT * FROM w",
        "CREATE VIEW v AS SELECT @{a=1} 1 AS x",
        "CREATE FUNCTION f() AS ((SELECT @{a=1} 1))",
        "@{a=1} DELETE FROM KeyValue WHERE true",
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "`{sql}` should resolve and stand: BigQuery's plan keeps no hint from these \
             positions, and dry runs 2026-08-02 accept every one outright. DML is not measurable \
             on the free-tier project at all — every DML statement short-circuits on billing \
             before analysis — so it stays permissive rather than guessed at",
        );
    }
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
    assert!(
        resolved("SELECT LENGTH(label) @{h=someword} FROM t").contains("h := Literal(String"),
        "a single unparenthesized name is a hint's string value, never a column reference: \
         `SELECT @{{made_up_hint=c_int64}} c_int64 FROM sq_scratch.sweep` reaches BigQuery's \
         hint refusal rather than resolving `c_int64`, where `SELECT @{{made_up_hint=(abc)}} 1` \
         answers `Unrecognized name: abc at [1:24]` (dry runs 2026-08-02)",
    );
}

#[test]
fn an_analytic_calls_hint_is_dropped_where_upstream_drops_it() {
    let dump = resolved("SELECT SUM(x) @{a=1} OVER () FROM t");
    assert!(
        !dump.contains("hints"),
        "an analytic call's hint reaches no ResolvedAnalyticFunctionCall at all, the way \
         upstream's own down-cast misses it; the service accepts the written form outright (dry \
         run 2026-08-02, `SELECT SUM(c_int64) @{{a=1}} OVER () FROM sq_scratch.sweep`). \
         Got:\n{dump}",
    );
}
