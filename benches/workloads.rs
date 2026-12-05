#![allow(dead_code)]

use bigquerysql::{parse, parse_script};
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Root {
    Statement,
    Script,
}

pub(crate) struct Workload {
    pub name: &'static str,
    pub sql: String,
    pub root: Root,
}

pub(crate) enum Parsed {
    Statement(bigquerysql::ast::Statement),
    Script(bigquerysql::ast::Script),
}

impl Workload {
    pub(crate) fn run(&self) -> Parsed {
        self.try_run()
            .unwrap_or_else(|e| panic!("workload {} must parse: {e:?}", self.name))
    }

    pub(crate) fn try_run(&self) -> bigquerysql::Result<Parsed> {
        Ok(match self.root {
            Root::Statement => Parsed::Statement(parse(&self.sql)?),
            Root::Script => Parsed::Script(parse_script(&self.sql)?),
        })
    }

    pub(crate) fn statements(&self) -> usize {
        match self.root {
            Root::Statement => 1,
            Root::Script => self.sql.matches(';').count(),
        }
    }
}

pub(crate) fn runnable() -> Vec<Workload> {
    let mut out = Vec::new();
    for w in all() {
        if let Err(e) = w.try_run() {
            panic!(
                "workload {} does not parse: {e:?}\n\
                 Either the parser regressed, or this workload's SQL is malformed. \
                 Every benchmark workload must contain valid SQL and exercise the parser.",
                w.name
            );
        }
        out.push(w);
    }
    out
}

pub(crate) fn all() -> Vec<Workload> {
    let stmt = |name, sql| Workload {
        name,
        sql,
        root: Root::Statement,
    };
    vec![
        stmt("select_small", select_small()),
        stmt("select_typical", select_typical()),
        stmt("corpus_analytic", corpus_analytic()),
        stmt("analytic_large", analytic_large()),
        stmt("analytic_qualify", analytic_qualify()),
        stmt("ddl_heavy", ddl_heavy(200)),
        stmt("nested_paren_30", nested_paren(30)),
        stmt(
            "nested_query_126",
            format!(
                "{}SELECT 1{}",
                "WITH q AS (".repeat(126),
                ") SELECT 1".repeat(126)
            ),
        ),
        stmt(
            "graph_exists_42",
            format!(
                "GRAPH g MATCH (x WHERE {}true{}) RETURN *",
                "EXISTS { MATCH (a WHERE ".repeat(42),
                ") }".repeat(42),
            ),
        ),
        stmt("in_list_10k", in_list(10_000)),
        stmt("spine_join_1k", spine_join(1_000)),
        Workload {
            name: "script_1k",
            sql: script(1_000),
            root: Root::Script,
        },
        stmt("spine_add_100k", spine_add(100_000)),
    ]
}

pub(crate) fn scaling() -> Vec<(&'static str, usize, Workload)> {
    let mut out = Vec::new();
    for n in [1_000, 10_000, 100_000] {
        out.push((
            "spine_add",
            n,
            Workload {
                name: "spine_add",
                sql: spine_add(n),
                root: Root::Statement,
            },
        ));
    }
    for n in [1_000, 10_000, 50_000] {
        out.push((
            "in_list",
            n,
            Workload {
                name: "in_list",
                sql: in_list(n),
                root: Root::Statement,
            },
        ));
    }
    for n in [100, 1_000, 5_000] {
        out.push((
            "spine_join",
            n,
            Workload {
                name: "spine_join",
                sql: spine_join(n),
                root: Root::Statement,
            },
        ));
    }
    for n in [100, 1_000, 5_000] {
        out.push((
            "script",
            n,
            Workload {
                name: "script",
                sql: script(n),
                root: Root::Script,
            },
        ));
    }
    out
}

fn select_small() -> String {
    "SELECT a, b + 1 AS c FROM dataset.t WHERE a > 10 ORDER BY c LIMIT 5".into()
}

fn select_typical() -> String {
    "SELECT\n  o.customer_id,\n  COUNT(*) AS orders,\n  SUM(o.total) AS revenue,\n  \
     MAX(o.created_at) AS last_order\nFROM `proj.sales.orders` AS o\n\
     JOIN `proj.sales.customers` AS c ON c.id = o.customer_id\n\
     WHERE o.created_at >= TIMESTAMP('2024-01-01')\n  AND c.region IN ('EU', 'US')\n\
     GROUP BY o.customer_id\nHAVING SUM(o.total) > 1000\n\
     ORDER BY revenue DESC\nLIMIT 100"
        .into()
}

fn corpus_analytic() -> String {
    "select f() over (), (f() over ())+1,\n       \
     f(f() over ()) over (partition by f() over () order by f() over ()\n\
     \x20                           rows f() over () preceding)\n\
     from T\n\
     where f() over () and (f() over ())+1\n\
     group by f() over (), (f() over ())+1\n\
     having f() over () and (f() over ())+1\n\
     order by f() over (), (f() over ())+1"
        .into()
}

fn analytic_qualify() -> String {
    analytic_select("QUALIFY COUNT(*) OVER () > 1\n")
}

fn analytic_large() -> String {
    analytic_select("")
}

fn analytic_select(qualify_clause: &str) -> String {
    let mut sql = String::from(
        "WITH base AS (\n  SELECT\n    user_id,\n    event_name,\n    event_ts,\n    \
         device.category AS device,\n    SAFE_CAST(params.value AS INT64) AS v\n  \
         FROM `proj.analytics.events` AS e\n  \
         LEFT JOIN `proj.analytics.params` AS params ON params.event_id = e.id\n  \
         WHERE _PARTITIONDATE BETWEEN '2024-01-01' AND '2024-03-31'\n),\n\
         ranked AS (\n  SELECT\n    *,\n    ROW_NUMBER() OVER w AS rn,\n    \
         SUM(v) OVER (PARTITION BY user_id ORDER BY event_ts \
         ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) AS running,\n    \
         LAG(event_ts, 1) OVER w AS prev_ts,\n    \
         NTILE(4) OVER (PARTITION BY device ORDER BY v DESC) AS quartile\n  \
         FROM base\n  WINDOW w AS (PARTITION BY user_id ORDER BY event_ts)\n)\nSELECT\n",
    );
    for i in 0..40 {
        writeln!(
            sql,
            "  CASE WHEN running > {i} THEN CONCAT('hi', CAST(v AS STRING)) \
             WHEN v IS NULL THEN 'none' ELSE FORMAT('%d', quartile) END AS col_{i},",
        )
        .unwrap();
    }
    sql.push_str(
        "  ANY_VALUE(device) AS device\nFROM ranked\nWHERE rn <= 10\n\
         GROUP BY ROLLUP(1, 2)\n",
    );
    sql.push_str(qualify_clause);
    sql.push_str("ORDER BY col_0\nLIMIT 1000");
    sql
}

fn spine_add(terms: usize) -> String {
    let mut sql = String::with_capacity(terms * 4 + 8);
    sql.push_str("SELECT 1");
    for _ in 1..terms {
        sql.push_str(" + 1");
    }
    sql
}

fn spine_join(joins: usize) -> String {
    let mut sql = String::from("SELECT 1 FROM t0");
    for i in 1..=joins {
        write!(sql, " JOIN t{i} ON t{i}.k = t{}.k", i - 1).unwrap();
    }
    sql
}

fn in_list(n: usize) -> String {
    let mut sql = String::from("SELECT * FROM t WHERE x IN (0");
    for i in 1..n {
        write!(sql, ",{i}").unwrap();
    }
    sql.push(')');
    sql
}

fn nested_paren(depth: usize) -> String {
    let mut sql = String::from("SELECT ");
    for _ in 0..depth {
        sql.push('(');
    }
    sql.push_str("1 + 2");
    for _ in 0..depth {
        sql.push(')');
    }
    sql
}

fn script(n: usize) -> String {
    let mut sql = String::new();
    for i in 0..n {
        writeln!(
            sql,
            "SELECT c{i} AS a{i}, c{i} * 2 AS b{i} FROM t{i} WHERE c{i} > {i};",
        )
        .unwrap();
    }
    sql
}

pub(crate) fn validated_scripts() -> Vec<Workload> {
    let script_workload = |name, sql| Workload {
        name,
        sql,
        root: Root::Script,
    };
    vec![
        script_workload("script_1k", script(1_000)),
        script_workload("script_blocks_200", script_blocks(200)),
    ]
}

fn script_blocks(n: usize) -> String {
    let mut sql = String::new();
    for i in 0..n {
        writeln!(
            sql,
            "BEGIN\n  DECLARE v{i} INT64 DEFAULT {i};\n  \
             IF v{i} > 0 THEN SELECT v{i}; ELSEIF v{i} < 0 THEN SELECT -v{i}; \
             ELSE SELECT 0; END IF;\n  \
             l{i}: WHILE v{i} < 10 DO\n    SET v{i} = v{i} + 1;\n    \
             IF v{i} = 5 THEN BREAK l{i}; END IF;\n  END WHILE l{i};\n  \
             CASE WHEN v{i} = 1 THEN SELECT 1; ELSE SELECT 2; END CASE;\n\
             EXCEPTION WHEN ERROR THEN\n  RAISE;\nEND;",
        )
        .unwrap();
    }
    sql
}

fn ddl_heavy(columns: usize) -> String {
    let types = [
        "INT64",
        "STRING(1024)",
        "NUMERIC(38, 9)",
        "ARRAY<STRUCT<a INT64, b STRING>>",
        "TIMESTAMP",
        "STRUCT<x FLOAT64, y GEOGRAPHY, z ARRAY<DATE>>",
        "BYTES(MAX)",
        "JSON",
    ];
    let mut sql = String::from("CREATE OR REPLACE TABLE `proj.ds.big` (\n");
    for i in 0..columns {
        let ty = types[i % types.len()];
        writeln!(
            sql,
            "  col_{i} {ty} OPTIONS (description = 'column number {i}'),",
        )
        .unwrap();
    }
    sql.push_str(
        "  id INT64 NOT NULL,\n  PRIMARY KEY (id) NOT ENFORCED\n)\n\
         PARTITION BY DATE(col_4)\nCLUSTER BY col_0, col_8, col_16\n\
         OPTIONS (\n  description = 'a wide table',\n  \
         labels = [('team', 'analytics'), ('tier', 'gold')],\n  \
         require_partition_filter = TRUE\n)",
    );
    sql
}
