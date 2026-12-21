use super::{analyzed, catalog};
use bigquerysql::analyze;
use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, Visitable};

#[test]
fn a_long_from_list_resolves_without_recursing_per_operand() {
    let n = 20_000;
    let operands = (0..n)
        .map(|i| format!("NoColumns t{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let stmt = analyze(&format!("SELECT 1 FROM {operands}"), &catalog())
        .expect("a long FROM list resolves")
        .into_statement();
    assert_eq!(
        stmt.descendants()
            .filter(|node| matches!(node, Node::Scan(r::Scan::Join(_))))
            .count(),
        n - 1,
        "one JoinScan per comma in the FROM list"
    );
    drop(stmt);

    let short = (0..2_000)
        .map(|i| format!("NoColumns t{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let dump = analyze(&format!("SELECT 1 FROM {short}"), &catalog())
        .expect("a long FROM list resolves")
        .into_statement()
        .debug_string();
    assert_eq!(dump.matches("JoinScan").count(), 1_999);
}

#[test]
fn pipe_distinct_keeps_a_value_tables_using_exclusions() {
    let output_names = |sql: &str| {
        let r::Statement::Query(query) = analyzed(sql) else {
            panic!("{sql} is a query statement")
        };
        query
            .output_columns
            .into_iter()
            .map(|out| out.name.to_string())
            .collect::<Vec<_>>()
    };
    let joined = "FROM UNNEST([STRUCT(1 AS b, 2 AS c)]) x \
                  JOIN UNNEST([STRUCT(1 AS b, 3 AS d)]) y USING (b)";
    assert_eq!(
        output_names(&format!("{joined} |> SELECT *")),
        ["b", "c", "d"]
    );
    // DISTINCT rebuilds every name over fresh grouping columns; without the USING exclusions
    // the star would expand `b` once per side.
    assert_eq!(
        output_names(&format!("{joined} |> DISTINCT |> SELECT *")),
        ["b", "c", "d"]
    );
}
