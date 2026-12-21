use super::deep_chains::{DEEP, deep_chain};
use super::statements::STATEMENTS;
use super::*;

fn node_kinds(statement: &Statement) -> Vec<&'static str> {
    statement.descendants().map(Node::kind).collect()
}

#[test]
fn the_statements_build_every_node_and_expression() {
    let mut kinds = Vec::new();
    let mut exprs = Vec::new();
    for sql in STATEMENTS {
        let statement = analyzed(sql);
        kinds.extend(node_kinds(&statement));
        for node in statement.descendants() {
            if let Node::Expr(expr) = node {
                let text = format!("{expr:?}");
                exprs.push(text.split([' ', '(']).next().unwrap().to_owned());
            }
        }
    }
    let unseen = |kind: &&&str| !kinds.contains(*kind);
    let unseen: Vec<_> = Node::VARIANTS.iter().filter(unseen).collect();
    // The analyzer reports `ASSERT_ROWS_MODIFIED` as unsupported.
    assert_eq!(unseen, [&"AssertRowsModified"]);
    exprs.sort_unstable();
    exprs.dedup();
    assert_eq!(exprs.len(), 20, "{exprs:?}");
}

#[test]
fn every_walk_visits_the_same_nodes() {
    for sql in STATEMENTS {
        let mut statement = analyzed(sql);
        let kinds = node_kinds(&statement);
        let mut mutable = Vec::new();
        statement.for_each_node_mut(|node| mutable.push(node.kind()));
        assert_eq!(mutable, kinds, "{sql}");

        // The validator gives each child a scope of its own, so it has a walk of its own.
        let nodes = statement.descendants();
        let mut nodes: Vec<_> = nodes.map(|node| (node.kind(), node.address())).collect();
        let mut validated = super::super::validate::walked_nodes(&statement);
        nodes.sort_unstable();
        validated.sort_unstable();
        assert_eq!(validated, nodes, "{sql}");
    }
}

#[test]
fn a_walk_yields_a_node_before_its_children_in_field_order() {
    for (sql, expected) in [
        (
            "SELECT ARRAY_AGG(x ORDER BY label LIMIT 1) AS a FROM t",
            "Statement QueryStmt OutputColumn Scan Scan Scan ComputedColumn Expr Expr OrderByItem Expr",
        ),
        (
            "SELECT ANY_VALUE(x HAVING MAX label) AS a FROM t",
            "Statement QueryStmt OutputColumn Scan Scan Scan ComputedColumn Expr Expr Expr",
        ),
        (
            "SELECT CAST(ts AS STRING FORMAT 'YYYY' AT TIME ZONE 'UTC') AS s FROM series",
            "Statement QueryStmt OutputColumn Scan Scan ComputedColumn Expr Expr Expr Expr",
        ),
        (
            "DELETE FROM t WHERE TRUE",
            "Statement DeleteStmt TableScan Expr",
        ),
    ] {
        assert_eq!(node_kinds(&analyzed(sql)).join(" "), expected, "{sql}");
    }
}

#[test]
fn skipping_children_leaves_out_the_subtree() {
    let statement = analyzed("WITH q AS (SELECT x FROM t) SELECT x FROM q");
    let mut walk = statement.descendants();
    let mut kinds = Vec::new();
    while let Some(node) = walk.next() {
        kinds.push(node.kind());
        if node.kind() == "WithEntry" {
            walk.skip_children();
        }
    }
    let expected = "Statement QueryStmt OutputColumn Scan WithEntry Scan Scan";
    assert_eq!(kinds.join(" "), expected);

    let mut walk = statement.descendants();
    assert!(walk.next().is_some());
    walk.skip_children();
    assert!(walk.next().is_none());
}

#[test]
fn a_deep_chain_is_walked_without_recursion() {
    let scan = deep_chain(DEEP);
    assert_eq!(scan.descendants().count(), 2 * DEEP + 1);
}

#[test]
fn renumbering_columns_and_back_restores_the_tree() {
    let bodies = [
        "(SELECT n FROM UNNEST([1,2]) n WITH OFFSET o WHERE n=x ORDER BY o LIMIT 1)",
        "(WITH a AS (SELECT n FROM UNNEST([1,2]) n) SELECT (SELECT MAX(b.n) FROM a b WHERE b.n=a.n) FROM a LIMIT 1)",
        "ARRAY(SELECT n FROM UNNEST([1,2]) n UNION DISTINCT SELECT x)",
        "(SELECT ARRAY_AGG(n ORDER BY n DESC LIMIT 1)[OFFSET(0)] FROM UNNEST([1,2]) n)",
        "(SELECT SUM(n) OVER (PARTITION BY n ORDER BY n) FROM UNNEST([1]) n)",
        "(SELECT one FROM (SELECT x AS n, 1 AS k) PIVOT(SUM(n) FOR k IN (1 AS one)))",
        "(SELECT n FROM (SELECT x AS a) UNPIVOT(n FOR label IN (a)))",
        "WITH(a AS x, b AS a+1, (SELECT b))",
    ];
    for body in bodies {
        let sql = format!("CREATE TEMP FUNCTION f(x INT64) AS ({body})");
        let mut statement = analyzed(&sql);
        let original = statement.clone();
        let mut renumber = |change: fn(usize) -> usize| {
            let Statement::CreateFunction(function) = &mut statement else {
                unreachable!("{sql}");
            };
            let body = function.function_expression.as_mut().unwrap();
            body.map_column_ids(change);
            assert_eq!(super::super::validate::validate(&statement), [], "{sql}");
            statement.clone()
        };
        assert_ne!(renumber(|id| id + 1_000), original, "{sql}");
        assert_eq!(renumber(|id| id - 1_000), original, "{sql}");
    }
}
