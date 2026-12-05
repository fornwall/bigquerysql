use crate::support::{
    Sink, assert_parses, assert_unsupported, parses_clones_and_dumps,
    renders_and_drops_on_a_small_stack,
};
use bigquerysql::parse;
use std::fmt::Write as _;

#[test]
fn every_pipe_operator_the_parser_accepts() {
    assert_parses(&[
        "select 1 |> where true |> limit 3 offset 2",
        "select 1 |> order @{hint=1} by y NULLS FIRST",
        "select 1 |> select 1 window w as ()",
        "select 1 |> extend 1 x window w as (), ",
        "select 1 |> WINDOW f() OVER (), g() OVER (PARTITION BY x)",
        "select 1 |> assert false, 'hello'",
        "select 1 |> STATIC_DESCRIBE |> DESCRIBE |> FINISH |> FINISH @{hint=1}",
        "select 1 |> TABLESAMPLE bernoulli (1 PERCENT)",
        "select 1 |> PIVOT(SUM(a) FOR b IN (0, 1)) p",
        "select 1 |> UNPIVOT(a FOR b IN (c, d)) u",
        "select 1 |> drop **cols, a",
        "select 1 |> LOG |> LOG () |> LOG (|> where true)",
        "select 1 |> FORK (|> where false), (),",
        "select 1 |> TEE |> TEE @{hint=1} (|> where false),",
        "select 1 |> IF true THEN (|> where false) ELSEIF false THEN () ELSE ()",
        "select 1\n|> AGGREGATE count(*) ASC\n   GROUP BY a NULLS LAST",
        "from t\n|> export data\n|> where true",
        "EXPORT DATA AS\nFROM Table\n|> EXPORT DATA",
        "select 1 x\n|> join t2.x.y\n|> join t3 using (x)",
        "select 1 x\n|> hash join t7\n|> lookup join t7\n|> cross join t6",
        "select 1 x\n|> left outer join tr\n|> right outer join tr\n|> full outer join tr",
        "select 1 x\n|> inner join (select zzz from zzz)",
        "select 1 x\n|> join (t2 join t3 join t4) using (x)",
        "select 1 x\n|> join tvf((select 1))",
        "select 1\n|> join (t1 join t2 join t3 on cond1 on cond2)",
        "select 1\n|> join (t1 join t2 join t3 using (x) using (y))",
        "select 1\n|> call f()",
        "select 1\n|> call f(TABLE t, (select 1))\n|> call f(DESCRIPTOR(col))",
        "select 1\n|> call f(MODEL m, CONNECTION c)\n|> call f(MODEL m, CONNECTION DEFAULT)",
        "select 1\n|> call f() @{hint=1}\n|> call g() y\n|> call h() @{hint=1} AS z",
        "from t\n|> CREATE TABLE t2 CLONE t4 FOR SYSTEM_TIME AS OF ts",
        "|> WHERE true;",
        "@{hint=1} |> WHERE true",
        "select 1\n|> UNION ALL CORRESPONDING (select 2)",
        "select 1\n|> EXCEPT ALL STRICT CORRESPONDING BY (x) (select 4)",
        "select 1\n|> UNION ALL BY NAME ON (x) (select 3)",
        "select 1\n|> FULL OUTER UNION ALL (select 2)",
        "select 1\n|> union all (select 2),",
        "select 1\n|> intersect distinct (select 2), (select 2),",
        "select 1 |> union all by name TABLE t2",
        "select 1 |> union all TABLE t2 where x",
        "select 1 |> union all TABLE t2(1) as a",
        "from t\n|> recursive union all (\n  |> extend 1\n)",
        "from t\n|> recursive union distinct ()",
        "from t\n|> recursive union distinct (from t)",
        "from t\n|> recursive union distinct (|> where false) as alias",
        "from t\n|> recursive intersect all (select 1)",
        "from t\n|> recursive union all with depth (select 1)",
        "from t\n|> recursive union all with depth as d (select 1)",
        "from t\n|> recursive union all with depth between 10 and 12 (select 1)",
        "from t\n|> recursive union all with depth between @p and unbounded (select 1)",
        "from t\n|> recursive union all strict corresponding by (a) (|> extend 1)",
        "from t |> recursive union all (table t)",
        "from t |> recursive union all with depth max 3 (table t)",
        "from t |> recursive union all with depth max 0x10 (table t)",
        "from t |> recursive union all with depth max unbounded (table t)",
        "from t |> recursive union all with depth between @@p.a and 0x10 (table t)",
        "from t |> recursive union all with depth max 3 (table s.t)",
        "from t |> recursive union all with depth max 3 (table t where x)",
        "from t |> recursive union all with depth ((table t))",
        "from t |> recursive union all with depth max @@p.a ((table t))",
        "FROM t1\n|> WITH RECURSIVE t2 AS (from t2),\n                  t3 AS (from t3),",
        "FROM t1\n|> WITH RECURSIVE t2 AS (\n     FROM t2) WITH DEPTH AS depth between 5 AND 8",
        "FROM t1\n|> IF cond THEN (\n    |> WITH t2 AS (select x)\n   ) ELSE (\n    \
         |> WITH y AS (from t4)\n   )",
        "WITH t1 AS (\n  select 1\n)\nFROM t2\n|> WITH t3 AS (from t5)\n|> SELECT x",
        "from t\n|> CREATE TABLE t2 (\n      x INT64,\n      y STRING PRIMARY KEY\n    )",
        "from t\n|> CREATE TABLE t2 LIKE t3",
        "from t\n|> CREATE TABLE t2\n   PARTITION BY x,y\n   CLUSTER BY a,b\n   \
         WITH CONNECTION abc.def\n   OPTIONS (opt1=2, opt3=abc)",
        "CREATE TABLE t1\nAS\nFROM t2\n|> CREATE TABLE t3",
        "from t1\n|> insert t2\n|> insert into t3.t4 (c1, c2)\n|> where true",
        "from t1\n|> INSERT IGNORE t3",
        "INSERT INTO t1\nFROM t2\n|> INSERT INTO t3\n   ASSERT_ROWS_MODIFIED 100\n   THEN RETURN *",
        "FROM t |> UNION ALL (TABLE pivot(1))",
        "FROM t |> UNION ALL BY NAME TABLE t",
        "FROM t |> UNION ALL (SELECT 1), (TABLE t)",
        "FROM t |> UNION ALL (SELECT 1), TABLE t",
        "FROM t |> RECURSIVE UNION ALL (TABLE pivot(1))",
    ]);
}

#[test]
fn every_pipe_operator_that_is_unported() {
    assert_unsupported(&["SELECT * FROM t1\n|> JOIN (select COUNT() WITHIN (RANGE FROM 1 TO 2))"]);
}

#[test]
fn a_long_pipe_chain_parses_clones_dumps_and_drops_without_overflowing_the_stack() {
    fn chain(n: usize) -> String {
        format!("SELECT 1{}", " |> WHERE true".repeat(n))
    }

    parse(&chain(200_000)).expect("a long chain parses");
    let sql = format!(
        "SELECT * FROM (SELECT 1{})",
        " |> WHERE true".repeat(200_000)
    );
    parse(&sql).expect("a long chain parses inside a subquery");
    parse(&format!(
        "SELECT 1 x{}",
        " |> JOIN t ON true".repeat(200_000)
    ))
    .expect("a long pipe join chain parses");

    let sql = chain(50_000);
    let stmt = parse(&sql).expect("a long chain parses");
    assert!(stmt == stmt.clone(), "a clone of a long chain differs");
    drop(stmt);

    let stmt = parses_clones_and_dumps(&chain(2_000), 3 * 2_000);
    let mut sink = Sink(0);
    write!(sink, "{stmt:#?}").expect("rendering a long chain");
    assert!(
        sink.0 > 2_000 * 20,
        "the rendering is truncated: {}",
        sink.0
    );

    let plain = parse(&chain(10_000)).expect("a long chain parses");
    renders_and_drops_on_a_small_stack(vec![plain], 10_000 * 20, false);
}
