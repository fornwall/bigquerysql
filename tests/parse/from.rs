use crate::support::{assert_parse_errors, assert_parses, assert_too_deep};
use bigquerysql::parse;

#[test]
fn every_from_clause_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "select 1 from A, B RIGHT JOIN C",
            "Syntax error: RIGHT JOIN must be parenthesized when following a comma join.  Also, if \
             the preceding comma join is a correlated CROSS JOIN that unnests an array, then \
             CROSS JOIN syntax must be used in place of the comma join at [1:20]",
        ),
        (
            "select 1 from a JOIN b USING ()",
            "Syntax error: Unexpected \")\" at [1:31]",
        ),
        (
            "select 1 from a JOIN b USING id",
            "Syntax error: Expected \"(\" but got identifier \"id\" at [1:30]",
        ),
    ]);
}

#[test]
fn every_from_clause_the_parser_accepts() {
    assert_parses(&[
        "SELECT * FROM t, LATERAL tvf() TABLESAMPLE bernoulli (10 percent)",
        "SELECT * FROM t, LATERAL (SELECT 1) TABLESAMPLE bernoulli (10 percent)",
        "SELECT * FROM t, LATERAL tvf() PIVOT(sum(a) FOR b IN (1))",
        "SELECT * FROM t, LATERAL (SELECT 1) PIVOT(sum(a) FOR b IN (1))",
        "SELECT * FROM t, LATERAL IF(1)",
        "SELECT * FROM LATERAL (SELECT 1) CROSS JOIN t2",
        "SELECT * FROM t, LATERAL tvf() LEFT JOIN LATERAL tvf2() ON cond",
        "select 1 from graph_table(aml insert (a))",
        "select 1 from graph_table(aml match (a) insert (b))",
        "select 1 from ts ALIGN",
        "select 1 from a FULL UNION ALL CORRESPONDING select 1 from b",
        "select 1 from a LEFT OUTER EXCEPT ALL CORRESPONDING select 1 from b",
        "select 1 from a INNER UNION ALL CORRESPONDING select 1 from b",
        "select 1 from a FULL JOIN b ON x",
        "SELECT 1 FROM UNNEST([1]) a INNER HASH JOIN UNNEST([1]) b USING (x)",
        "SELECT 1 FROM a LEFT HASH JOIN b ON TRUE",
        "SELECT 1 FROM a INNER LOOKUP JOIN b ON TRUE",
        "SELECT 1 FROM a FULL OUTER LOOKUP JOIN b ON TRUE",
        "SELECT 1 FROM a LEFT OUTER HASH JOIN b ON TRUE",
        "SELECT 1 FROM (a INNER HASH JOIN b ON TRUE)",
        "SELECT 1 FROM (SELECT 1) INNER HASH JOIN b ON TRUE",
        "SELECT 1 FROM a, b LEFT HASH JOIN c ON TRUE",
        "SELECT 1 FROM a LEFT JOIN b ON TRUE INNER HASH JOIN c ON TRUE",
        "SELECT 1 FROM a NATURAL INNER HASH JOIN b",
        "select * from a join ((select 1 x) join (select 2 x) using (x))",
        "select * from (((select 1)) union all (select 2))",
        "select * from (((select 1) limit 3) order by 1)",
        "select * from ((select 1) t join b on true)",
        "select * from ((select 1) AS t join b on true)",
        "select * from ((select 1) TABLESAMPLE RESERVOIR (1 ROWS) join b on true)",
        "select * from ((select 1 x) PIVOT(sum(x) FOR y IN (1)) join b on true)",
        "select * from ((select 1) t TABLESAMPLE RESERVOIR (1 ROWS) join b on true)",
        "select * from ((select 1) union all (select 2))",
        "select * from ((select 1) limit 1)",
        "select * from ((select 1) order by 1)",
        "select * from ((select 1) AS x)",
        "select * from ((select 1) AS x limit 3)",
        "select * from ((select 1) AS x union all select 2)",
        "select * from ((select 1) AS x order by 1)",
        "select * from ((select 1) AS x |> where true)",
        "select * from (select 1) TABLESAMPLE RESERVOIR (1 ROWS)",
        "select * from t1 join t2 join t3 on c1 using (c2)",
        "select * from a join b join c join d using (cond1) on cond2 using (cond3)",
        "select * from a join b cross join c join d on cond1 on cond2",
        "select * from a join b natural join c join d on cond1 on cond2",
        "select * from (a join b) join c join d on cond1 on cond2",
        "select * from t1 join t2 join t3 join t4 on c1 on c2 join t5 on c3 on c4",
        "select * from t1 JOIN (t2 JOIN t3 JOIN t4 ON c1 ON c2) JOIN t5 ON c3 ON c4",
        "select * from a join b, c join d on cond1",
        "select * from a left join b full outer join c on cond1 on cond2",
        "select * from a HASH join @{h1=v1} b join c on cond1 on cond2",
        "select * from a join b cross hash join @{h1=v1} c join d on cond1 on cond2",
        "select * from (a join b join c on cond1 on cond2), d",
        "select * from a, (b join c join d on cond1 on cond2)",
        "select * from (a join b join c on cond1 on cond2) RIGHT JOIN d ON e",
        "select 1 from a HASH JOIN b ON x",
        "select 1 from t1 LOOKUP JOIN t2",
        "select x, y from Table1 T1 natural left outer join Table2 T2 on T1.x = T2.y",
        "select 1 from UNNEST(a, b)",
        "select 1 from UNNEST(a AS x, b AS y)",
        "SELECT 1 FROM UNNEST([1], mode => e -> e)",
        "select * from UNNEST(a) TABLESAMPLE BERNOULLI (1 PERCENT)",
        "select * from UNNEST(a) PIVOT(sum(x) FOR y IN (1))",
        "select * from T.arr WITH OFFSET",
        "select * from T.arr WITH OFFSET AS pos",
        "select * from T.arr AS arr WITH OFFSET AS pos",
        "select * from UNNEST(a) WITH OFFSET PIVOT(sum(x) FOR y IN (1))",
        "select * from T.arr WITH OFFSET o TABLESAMPLE BERNOULLI (1 PERCENT)",
        "SELECT 1 FROM (TABLE t)",
        "SELECT 1 FROM (TABLE t.u)",
        "SELECT 1 FROM (TABLE t.u.v)",
        "SELECT 1 FROM (TABLE t WHERE x)",
        "SELECT 1 FROM (TABLE t UNION ALL SELECT 1)",
        "SELECT 1 FROM (TABLE t INTERSECT ALL SELECT 1)",
        "SELECT 1 FROM (TABLE t ORDER BY 1)",
        "SELECT 1 FROM (TABLE t LIMIT 1)",
        "SELECT 1 FROM (TABLE mytvf(1))",
        "SELECT 1 FROM ((TABLE t))",
        "SELECT 1 FROM (TABLE t) AS x",
        "SELECT 1 FROM (TABLE t CROSS JOIN u)",
        "SELECT 1 FROM (TABLE t LEFT JOIN u ON true)",
        "SELECT ARRAY(SELECT col FROM GROUP ROWS) FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM GROUP ROWS gr) FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM GROUP ROWS UNPIVOT(a FOR c IN (x, y))) FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM GROUP ROWS MATCH_RECOGNIZE(\
           ORDER BY col MEASURES A.col AS col PATTERN (A) DEFINE A AS A.col > 5)) \
         FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM T t, GROUP ROWS) FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM T t JOIN GROUP ROWS) FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM (GROUP ROWS JOIN T t ON TRUE)) FROM T GROUP BY State",
        "SELECT ARRAY(SELECT col FROM (SELECT * FROM GROUP ROWS)) FROM T GROUP BY State",
        "SELECT * FROM GROUP ROWS WHERE x",
    ]);
    assert_parse_errors(&[(
        "select * from ((a join b))",
        "Syntax error: Expected keyword JOIN but got \")\" at [1:26]",
    )]);
}

#[test]
fn a_rewritten_chain_is_bounded_like_every_other_right_nesting() {
    let deep = |n: usize| {
        format!(
            "select 1 from t{}{}",
            " join t".repeat(n),
            " on c".repeat(n)
        )
    };
    assert_parses(&[&deep(3), &deep(20), &deep(60), &deep(127)]);
    assert_too_deep(&[&deep(129), &deep(4_000)]);

    let sql = deep(128);
    let err = parse(&sql).expect_err("128 joins nest past the guard");
    assert!(
        err.message().contains("input nests deeper than 128 levels"),
        "{err}"
    );
    assert_eq!(
        err.span().map(|span| span.start),
        Some(sql.len()),
        "the guard refuses the chain at the end of its input: {err}"
    );
}
