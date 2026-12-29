use super::catalog;
use bigquerysql::analyze;
use bigquerysql::resolved as r;

#[test]
fn a_long_set_operation_resolves_dumps_clones_and_drops() {
    let branches = 5_000;
    let sql = (1..=branches)
        .map(|i| format!("SELECT {i}"))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let stmt = analyze(&sql, &catalog())
        .expect("should analyze")
        .into_statement();

    let r::Statement::Query(query) = &stmt else {
        panic!("a set operation is a query statement")
    };
    let r::Scan::SetOperation(set_op) = &query.query else {
        panic!("a set operation resolves into one scan, not a nesting of them");
    };
    assert_eq!(set_op.input_item_list.len(), branches);
    assert_eq!(set_op.op_type, r::SetOperationType::UnionAll);

    assert_eq!(
        stmt.debug_string().matches("SetOperationScan").count(),
        1,
        "one scan, not one per operator"
    );
    let clone = stmt.clone();
    assert_eq!(clone.debug_string(), stmt.debug_string());
    assert!(format!("{stmt:?}").contains("SetOperation"));
    drop(clone);
    drop(stmt);
}
