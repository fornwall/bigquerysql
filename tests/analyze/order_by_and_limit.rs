use super::analyzed;
use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, Visitable as _};

#[test]
fn a_scan_is_ordered_only_while_its_order_is_read() {
    for (sql, ordered) in [
        ("SELECT x FROM t ORDER BY x", vec!["OrderBy"]),
        (
            "SELECT x FROM t ORDER BY x LIMIT 1",
            vec!["LimitOffset", "OrderBy"],
        ),
        // The limit still keeps the first rows, though nobody reads its own order.
        (
            "SELECT * FROM (SELECT x FROM t ORDER BY x LIMIT 1)",
            vec!["OrderBy"],
        ),
        (
            "SELECT (SELECT x FROM t ORDER BY x LIMIT 1)",
            vec!["OrderBy"],
        ),
        (
            "(SELECT x FROM t ORDER BY x LIMIT 1) ORDER BY x",
            vec!["OrderBy", "OrderBy"],
        ),
        ("SELECT ARRAY(SELECT x FROM t ORDER BY x)", vec!["OrderBy"]),
        ("SELECT * FROM (SELECT x FROM t ORDER BY x)", vec![]),
        (
            "(SELECT x FROM t ORDER BY x) UNION ALL (SELECT x FROM t ORDER BY x)",
            vec![],
        ),
        (
            "FROM t |> ORDER BY x |> SELECT x",
            vec!["Project", "OrderBy"],
        ),
        ("FROM t |> ORDER BY x |> WHERE x > 1", vec![]),
        ("FROM t |> ORDER BY x |> AGGREGATE COUNT(*)", vec![]),
        (
            "FROM t |> ORDER BY x |> LIMIT 1 |> WHERE x > 1",
            vec!["OrderBy"],
        ),
    ] {
        let statement = analyzed(sql);
        let scans: Vec<_> = statement
            .descendants()
            .filter_map(|node| match node {
                Node::Scan(scan) if scan.is_ordered() => Some(match scan {
                    r::Scan::LimitOffset(_) => "LimitOffset",
                    r::Scan::OrderBy(_) => "OrderBy",
                    r::Scan::Project(_) => "Project",
                    _ => "another scan",
                }),
                _ => None,
            })
            .collect();
        assert_eq!(scans, ordered, "{sql}");
    }
}
