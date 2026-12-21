use std::fmt::Write as _;

pub(crate) struct Workload {
    pub name: &'static str,
    pub sql: String,
}

/// Statements for `parse`.
pub(crate) fn statements() -> Vec<Workload> {
    let joins: String = (1..=1_000)
        .map(|i| format!(" JOIN t{i} ON t{i}.k = t{}.k", i - 1))
        .collect();
    let numbers: Vec<_> = (0..10_000).map(|i| i.to_string()).collect();
    [
        (
            "select_small",
            "SELECT a, b + 1 AS c FROM dataset.t WHERE a > 10 ORDER BY c LIMIT 5".into(),
        ),
        ("select_typical", select_typical()),
        ("corpus_analytic", corpus_analytic()),
        ("analytic_large", analytic_select("")),
        (
            "analytic_qualify",
            analytic_select("QUALIFY COUNT(*) OVER () > 1\n"),
        ),
        ("ddl_heavy", ddl_heavy(200)),
        (
            "nested_paren_30",
            format!("SELECT {}1 + 2{}", "(".repeat(30), ")".repeat(30)),
        ),
        (
            "nested_query_126",
            format!(
                "{}SELECT 1{}",
                "WITH q AS (".repeat(126),
                ") SELECT 1".repeat(126)
            ),
        ),
        (
            "graph_exists_42",
            format!(
                "GRAPH g MATCH (x WHERE {}true{}) RETURN *",
                "EXISTS { MATCH (a WHERE ".repeat(42),
                ") }".repeat(42),
            ),
        ),
        (
            "in_list_10k",
            format!("SELECT * FROM t WHERE x IN ({})", numbers.join(",")),
        ),
        ("spine_join_1k", format!("SELECT 1 FROM t0{joins}")),
        (
            "spine_add_100k",
            format!("SELECT 1{}", " + 1".repeat(99_999)),
        ),
    ]
    .map(|(name, sql)| Workload { name, sql })
    .into()
}

/// Scripts for `parse_script` and `validate`.
pub(crate) fn scripts() -> Vec<Workload> {
    let statements = (0..1_000)
        .map(|i| format!("SELECT c{i} AS a{i}, c{i} * 2 AS b{i} FROM t{i} WHERE c{i} > {i};\n"));
    [
        ("script_1k", statements.collect()),
        ("script_blocks_200", script_blocks(200)),
    ]
    .map(|(name, sql)| Workload { name, sql })
    .into()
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
