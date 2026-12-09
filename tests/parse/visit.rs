use bigquerysql::Span;
use bigquerysql::ast::visit::{Node, Visitable};
use bigquerysql::ast::{Expr, Statement};
use bigquerysql::parse_script;

fn parse(sql: &str) -> Statement {
    bigquerysql::parse(sql).unwrap_or_else(|e| panic!("{sql}\n{e}"))
}

#[test]
fn a_deep_left_spine_walks_without_recursion() {
    let n = 100_000;
    let inputs = [
        format!("SELECT 1{}", "+1".repeat(n)),
        format!("SELECT (1){}", "[0]".repeat(n)),
        format!("SELECT 1 FROM t{}", ", t".repeat(n)),
    ];
    let parsed: Vec<_> = inputs
        .iter()
        .map(|sql| bigquerysql::parse(sql).expect("a deep spine parses"))
        .collect();

    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            for stmt in parsed {
                let walked = stmt.descendants().count();
                assert!(
                    walked > n,
                    "the walk stopped short: {walked} nodes for {n} levels"
                );
                drop(stmt);
            }
        })
        .expect("the walking thread spawns")
        .join()
        .expect("a deep spine walks without overflowing the stack");
}

#[test]
fn a_parenthesized_node_is_seen_only_by_the_raw_accessor() {
    for (sql, wrappers) in [
        ("SELECT CAST(x AS DATE)", 0),
        ("SELECT (CAST(x AS DATE))", 1),
        ("SELECT (((CAST(x AS DATE))))", 3),
    ] {
        let stmt = parse(sql);
        let casts = stmt
            .descendants()
            .filter_map(Node::as_expr)
            .filter(|e| matches!(e, Expr::Cast { .. }))
            .count();
        assert_eq!(casts, 1, "{sql}");
        assert!(
            stmt.descendants()
                .filter_map(Node::as_expr)
                .all(|e| !matches!(e, Expr::Parenthesized { .. })),
            "{sql}"
        );
        let raw = stmt
            .descendants()
            .filter_map(Node::as_expr_raw)
            .filter(|e| matches!(e, Expr::Parenthesized { .. }))
            .count();
        assert_eq!(raw, wrappers, "{sql}");
    }

    let sql = "SELECT (1 + 2)";
    let stmt = parse(sql);
    let paren = stmt
        .descendants()
        .find(|n| matches!(n.as_expr_raw(), Some(Expr::Parenthesized { .. })))
        .expect("the fixture has a parenthesized expression");
    let Span { start, end } = paren.span();
    assert_eq!(&sql[start..end], "(1 + 2)");
    assert!(
        stmt.debug_string(sql).contains("[8-13]"),
        "{}",
        stmt.debug_string(sql)
    );
}

#[test]
fn a_walk_is_pre_order_and_starts_from_any_node() {
    let stmt = parse("SELECT a + b FROM t");
    let kinds: Vec<&str> = stmt.descendants().map(Node::kind).take(6).collect();
    assert_eq!(
        kinds,
        [
            "Statement",
            "QueryStatement",
            "Query",
            "QueryBody",
            "QueryPrimary",
            "Select",
        ]
    );

    let stmt = parse("SELECT (a + b) * c FROM t");
    let inner = stmt
        .descendants()
        .find(|n| matches!(n.as_expr(), Some(Expr::Binary { .. })))
        .expect("the fixture has a binary expression");
    assert_eq!(inner.kind(), "Expr");
    assert!(inner.descendants().count() < stmt.descendants().count());
    assert_eq!(inner.descendants().next().map(Node::kind), Some("Expr"));
}

#[test]
fn skip_children_prunes_the_subtree() {
    let sql = "SELECT (SELECT 1), 2";
    let stmt = parse(sql);
    let full = stmt.descendants().count();

    let mut walk = stmt.descendants();
    let mut pruned = 0;
    while let Some(node) = walk.next() {
        pruned += 1;
        if matches!(node.as_expr(), Some(Expr::ExpressionSubquery { .. })) {
            walk.skip_children();
        }
    }
    assert!(pruned < full, "{pruned} should be fewer than {full}");

    let mut walk = stmt.descendants();
    walk.next();
    walk.skip_children();
    assert_eq!(walk.count(), 0);
}

#[test]
fn every_table_a_script_references() {
    let sql = "\
        CREATE TABLE out.t AS SELECT * FROM src.a;\n\
        INSERT INTO out.t SELECT * FROM src.b WHERE id IN (SELECT id FROM src.c);\n\
        UPDATE out.t SET v = 1 FROM src.d WHERE TRUE;\n\
        DELETE FROM out.t WHERE TRUE;\n\
        MERGE out.t USING src.e ON TRUE WHEN MATCHED THEN DELETE;\n\
        SELECT * FROM src.f JOIN src.g USING (k);\n";
    let script = parse_script(sql).unwrap_or_else(|e| panic!("{e}"));

    let tables: Vec<String> = script
        .descendants()
        .filter_map(Node::as_table_path)
        .map(|path| {
            path.names
                .iter()
                .map(|name| name.name.as_str())
                .collect::<Vec<_>>()
                .join(".")
        })
        .collect();

    assert_eq!(
        tables,
        [
            "src.a", "out.t", "src.b", "src.c", "out.t", "src.d", "out.t", "out.t", "src.e",
            "src.f", "src.g",
        ]
    );
}

#[test]
fn a_dump_reads_the_same_through_the_trait_and_from_a_node_found_mid_walk() {
    let sql = "SELECT x FROM t WHERE x > 1";
    let stmt = bigquerysql::parse(sql).expect("should parse");

    let inherent = stmt.debug_string(sql);
    let by_trait = Visitable::debug_string(&stmt, sql);
    assert_eq!(inherent, by_trait);
    assert!(inherent.starts_with("QueryStatement [0-27]"), "{inherent}");

    let sql = "SELECT x FROM ds.t";
    let stmt = bigquerysql::parse(sql).expect("should parse");

    let path = stmt
        .descendants()
        .find_map(Node::as_table_path)
        .expect("a table path");
    assert_eq!(
        path.debug_string(sql),
        "PathExpression [14-18] [ds.t]\n  \
           Identifier(ds) [14-16] [ds]\n  \
           Identifier(t) [17-18] [t]\n",
    );

    let indented: String = path
        .debug_string(sql)
        .lines()
        .map(|line| format!("          {line}\n"))
        .collect();
    assert!(stmt.debug_string(sql).contains(&indented), "{indented}");
}

#[test]
fn the_walk_reports_a_depth_that_survives_a_pruned_subtree() {
    let sql = "SELECT (SELECT 1) AS x FROM t";
    let stmt = bigquerysql::parse(sql).expect("should parse");

    let mut walk = stmt.descendants();
    assert_eq!(walk.depth(), 0);

    let mut seen: Vec<(usize, &'static str)> = Vec::new();
    while let Some(node) = walk.next() {
        seen.push((walk.depth(), node.kind()));
    }

    assert_eq!(seen[0], (0, "Statement"));
    assert_eq!(seen[1], (1, "QueryStatement"));

    for pair in seen.windows(2) {
        assert!(pair[1].0 <= pair[0].0 + 1, "{pair:?}");
    }

    let selects: Vec<usize> = seen
        .iter()
        .filter(|(_, kind)| *kind == "Select")
        .map(|(depth, _)| *depth)
        .collect();
    assert_eq!(selects.len(), 2, "{seen:?}");
    assert!(selects[0] < selects[1], "{selects:?}");

    let last = seen.last().expect("a node").0;
    assert_eq!(walk.depth(), last);

    let sql = "SELECT (SELECT 1) AS x FROM t";
    let stmt = bigquerysql::parse(sql).expect("should parse");

    let mut walk = stmt.descendants();
    let mut kinds = Vec::new();
    let mut queries = 0;
    let mut pruned_at = None;
    while let Some(node) = walk.next() {
        kinds.push(node.kind());
        if node.kind() == "Query" {
            queries += 1;
            if queries == 2 {
                pruned_at = Some(walk.depth());
                walk.skip_children();
                assert_eq!(walk.depth(), pruned_at.unwrap());
            }
        }
    }
    assert_eq!(queries, 2, "{kinds:?}");
    let pruned_at = pruned_at.expect("pruned");
    assert!(pruned_at > 2, "the subquery hangs below the outer query");
    assert_eq!(kinds.iter().filter(|k| **k == "Select").count(), 1);
}

#[test]
fn the_typed_accessors_return_only_their_own_node_kind() {
    let sql = "SELECT LOWER(a) AS x FROM ds.t \
               UNION ALL SELECT b AS y FROM (SELECT c FROM ds.u) AS s";
    let stmt = parse(sql);

    let names: Vec<&str> = stmt
        .descendants()
        .filter_map(Node::as_identifier)
        .map(bigquerysql::ast::Identifier::as_str)
        .collect();
    assert_eq!(
        names,
        ["LOWER", "a", "x", "ds", "t", "b", "y", "c", "ds", "u", "s"],
    );

    let paths: Vec<String> = stmt
        .descendants()
        .filter_map(Node::as_path)
        .map(std::string::ToString::to_string)
        .collect();
    assert_eq!(paths, ["LOWER", "a", "ds.t", "b", "c", "ds.u"]);
    let tables: Vec<String> = stmt
        .descendants()
        .filter_map(Node::as_table_path)
        .map(std::string::ToString::to_string)
        .collect();
    assert_eq!(tables, ["ds.t", "ds.u"]);
}

#[test]
fn a_call_reports_its_written_arguments_and_nothing_else() {
    let stmt = parse("SELECT f(x).g(y), SUM(z) OVER (ORDER BY w) FROM t");
    let calls: Vec<(String, usize)> = stmt
        .descendants()
        .filter_map(Node::as_expr_raw)
        .filter_map(|expr| match expr {
            Expr::FunctionCall { name, args, .. } => Some((name.to_string(), args.len())),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            ("g".to_string(), 1),
            ("f".to_string(), 1),
            ("SUM".to_string(), 1),
        ],
    );
}

#[test]
fn a_variant_names_itself_without_naming_the_dump() {
    use bigquerysql::ast::StatementKind;

    for (sql, name) in [
        ("SELECT 1", "SELECT"),
        ("@{a = 1} SELECT 1", "SELECT"),
        ("INSERT INTO t (a) VALUES (1)", "INSERT"),
        ("CREATE TABLE t (a INT64)", "CREATE TABLE"),
        ("DROP TABLE t", "DROP"),
        ("SET x = 1", "SET"),
        (
            "MERGE t USING u ON t.k = u.k WHEN MATCHED THEN DELETE",
            "MERGE",
        ),
    ] {
        let stmt = parse(sql);
        assert_eq!(stmt.kind.name(), name, "{sql}");
        assert_ne!(stmt.debug_string(sql).lines().next().unwrap(), name);
    }

    let hinted = parse("@{a = 1} SELECT 1");
    assert!(matches!(hinted.kind, StatementKind::Hinted(_)));
    assert_eq!(hinted.kind.name(), "SELECT");

    let stmt = parse("SELECT LOWER(a) + 1, (b) FROM t");
    let kinds: Vec<&str> = stmt
        .descendants()
        .filter_map(Node::as_expr_raw)
        .map(Expr::kind_name)
        .collect();
    assert_eq!(
        kinds,
        [
            "Binary",
            "FunctionCall",
            "Path",
            "IntLiteral",
            "Parenthesized",
            "Path",
        ],
    );

    let stmt = parse("SELECT 1 FROM t");
    for node in stmt.descendants() {
        match node {
            Node::Statement(statement) => {
                assert_eq!(node.kind(), "Statement");
                assert_ne!(statement.kind.name(), node.kind());
            }
            Node::Expr(expr) => {
                assert_eq!(node.kind(), "Expr");
                assert_ne!(expr.kind_name(), node.kind());
            }
            _ => assert!(!matches!(node.kind(), "Statement" | "Expr")),
        }
    }
}
