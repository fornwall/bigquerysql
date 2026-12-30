use bigquerysql::Span;
use bigquerysql::ast::visit::{Node, Visitable};
use bigquerysql::ast::{Expr, Statement};

fn parse(sql: &str) -> Statement {
    bigquerysql::parse(sql).unwrap_or_else(|e| panic!("{sql}\n{e}"))
}

#[test]
fn as_expr_leaves_out_parentheses() {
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
            .filter(|node| matches!(node, Node::Expr(Expr::Parenthesized { .. })))
            .count();
        assert_eq!(raw, wrappers, "{sql}");
    }

    let sql = "SELECT (1 + 2)";
    let stmt = parse(sql);
    let paren = stmt
        .descendants()
        .find(|n| matches!(n, Node::Expr(Expr::Parenthesized { .. })))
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
fn a_part_of_a_tree_renders_as_it_does_in_its_statement() {
    let sql = "SELECT x FROM ds.t";
    let statement = parse(sql);
    let path = statement.as_node().catalog_paths()[0];
    let lines = [
        "PathExpression [14-18] [ds.t]",
        "  Identifier(ds) [14-16] [ds]",
        "  Identifier(t) [17-18] [t]",
    ];
    assert_eq!(path.debug_string(sql), lines.join("\n") + "\n");
    assert!(
        statement
            .debug_string(sql)
            .contains(&lines.map(|line| format!("          {line}\n")).concat())
    );
}

#[test]
fn a_path_renders_as_a_value_and_as_syntax() {
    for (sql, literal, text) in [
        ("SELECT * FROM proj.ds.tbl", "proj.ds.tbl", "proj.ds.tbl"),
        (
            "SELECT * FROM `my project`.`select`",
            "`my project`.`select`",
            "my project.select",
        ),
        ("SELECT * FROM t", "t", "t"),
    ] {
        let tree = parse(sql);
        let path = tree.as_node().catalog_paths()[0];
        assert_eq!(path.to_sql(), literal);
        assert_eq!(path.to_string(), text);
    }
}
