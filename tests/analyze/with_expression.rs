use super::{analyzed, resolved};
use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::types::Collation;

#[test]
fn with_bindings_preserve_scalar_and_nested_expression_collations() {
    for (sql, expected) in [
        (
            "SELECT WITH(a AS COLLATE('foo', 'und:ci'), b AS CONCAT(a, 'bar'), b)",
            Collation::UndCi,
        ),
        (
            "SELECT WITH(s AS STRUCT(COLLATE('foo', 'und:ci') AS value), s)",
            Collation::nested([Collation::UndCi]),
        ),
        (
            "SELECT WITH(a AS [COLLATE('foo', 'und:ci')], a)",
            Collation::nested([Collation::UndCi]),
        ),
    ] {
        let statement = analyzed(sql);
        let mut found = false;
        for node in statement.descendants() {
            let Node::Expr(r::Expr::WithExpr(with_expr)) = node else {
                continue;
            };
            found = true;
            for assignment in &with_expr.assignment_list {
                assert_eq!(assignment.column.collation, expected, "{sql}");
                assert_eq!(
                    assignment.column.collation,
                    assignment.expr.value_collation(),
                    "{sql}",
                );
            }
            assert_eq!(with_expr.expr.value_collation(), expected, "{sql}");
        }
        assert!(found, "{sql}");
    }
}

#[test]
fn a_variable_shadows_a_column_and_a_range_variable_of_the_same_name() {
    let shadowed_column =
        resolved("SELECT WITH(Value AS 2, Key + Value + LENGTH(KeyValue.Value)) FROM KeyValue");
    assert!(
        shadowed_column.contains("ColumnRef($with_expr.Value#3 INT64)"),
        "{shadowed_column}",
    );
    assert!(
        shadowed_column.contains("FunctionCall(length, args=[ColumnRef(KeyValue.Value#2 STRING)]"),
        "a table-qualified path still reaches the column:\n{shadowed_column}",
    );
}

/// The highest number of a column in the resolved `sql`, which counts how often it resolved.
fn highest_column(sql: &str) -> usize {
    let tree = resolved(sql);
    let ids = tree.split('#').skip(1).filter_map(|text| {
        let digits = text.find(|c: char| !c.is_ascii_digit());
        text[..digits.unwrap_or(text.len())].parse::<usize>().ok()
    });
    ids.max().expect("the tree has columns")
}

#[test]
fn nested_lists_with_window_calls_resolve_each_subquery_once() {
    const LEVELS: usize = 20;
    let query = (0..LEVELS).fold("SELECT 1 AS m".to_owned(), |inner, _| {
        format!(
            "SELECT WITH(v AS x, (SELECT MAX(m + v) FROM ({inner}))) AS m, SUM(x) OVER () AS s \
             FROM UNNEST([1]) AS x"
        )
    });
    let highest = highest_column(&query);
    assert!(highest < 12 * LEVELS, "{highest} columns");
}

#[test]
fn nested_aggregating_lists_resolve_a_subquery_that_reads_none_of_their_columns_once() {
    const LEVELS: usize = 20;
    for (item, innermost) in [
        ("COUNT(*) + t + {inner}", "t"),
        ("WITH(v AS MAX(q) + t, v + {inner})", "t"),
        ("WITH(v AS MAX(q), (SELECT v + {inner}))", "t"),
    ] {
        let nested = (0..LEVELS).fold(innermost.to_owned(), |inner, _| {
            let item = item.replace("{inner}", &inner);
            format!("(SELECT {item} FROM UNNEST([1]) AS q)")
        });
        let highest = highest_column(&format!("SELECT {nested} FROM UNNEST([1]) AS t"));
        assert!(highest < 12 * LEVELS, "{highest} columns: {item}");
    }
}

#[test]
fn nested_aggregating_lists_resolve_a_subquery_that_reads_their_grouping_key_once() {
    const LEVELS: usize = 20;
    for item in [
        "COUNT(*) + k{outer} + {inner}",
        "MAX(k{level}) + k{level} + k{outer} + {inner}",
        "WITH(v AS MAX(k{level}) + k{level}, (SELECT v + k{outer} + {inner}))",
    ] {
        let nested = (1..LEVELS).rev().fold("0".to_owned(), |inner, level| {
            let item = (item.replace("{level}", &level.to_string()))
                .replace("{outer}", &(level - 1).to_string())
                .replace("{inner}", &inner);
            format!("(SELECT {item} FROM UNNEST([1]) AS k{level} GROUP BY k{level})")
        });
        let query = format!("SELECT {nested} FROM UNNEST([1]) AS k0 GROUP BY k0");
        let highest = highest_column(&query);
        assert!(highest < 12 * LEVELS, "{highest} columns: {item}");
    }
}
