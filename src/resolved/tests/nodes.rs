use super::statements::STATEMENTS;
use super::*;

#[test]
fn a_cloned_column_shares_its_fields_until_one_changes() {
    let original = ResolvedColumn::new(1, "table", "column", Type::Array(Arc::new(Type::Int64)));
    let mut cloned = original.clone();
    assert_eq!(
        std::mem::size_of::<ResolvedColumn>(),
        std::mem::size_of::<Arc<ResolvedColumnFields>>()
    );
    assert!(Arc::ptr_eq(&original.0, &cloned.0));

    cloned.id = 2;
    assert!(!Arc::ptr_eq(&original.0, &cloned.0));
    assert_eq!((original.id, cloned.id), (1, 2));
}

#[test]
fn an_operation_collation_keeps_its_two_collations_apart() {
    let unspecified_element = Collation::Children(vec![Collation::Unspecified].into());
    for (operation, expected) in [
        (Collation::Unspecified, None),
        (Collation::UndCi, Some(&Collation::UndCi)),
    ] {
        let both = OperationCollation::new(operation.clone(), Collation::UndCi);
        assert_eq!(both.operation(), expected);
        assert_eq!(both.result(), &Collation::UndCi);
        let uncollated = OperationCollation::new(operation.clone(), Collation::Unspecified);
        assert_eq!(uncollated.operation(), expected);
        assert_eq!(
            uncollated,
            OperationCollation::new(operation, unspecified_element.clone())
        );
    }
    assert_eq!(
        OperationCollation::new(Collation::Unspecified, unspecified_element),
        OperationCollation::default()
    );
}

#[test]
fn float_literals_compare_without_the_id_of_their_source_digits() {
    let literal = |id| Expr::Literal {
        value: Value::Float64(1.5),
        ty: Type::Float64,
        has_explicit_type: false,
        float_literal_id: FloatLiteralId::new(id),
    };
    assert_eq!(literal(1), literal(2));
}

#[test]
fn catalog_objects_compare_by_identity() {
    let (first, second) = (catalog(), catalog());
    for sql in ["SELECT 1 AS a FROM t", "GRAPH g LET a = 1 RETURN a"] {
        let analyze = |catalog| crate::analyze(sql, catalog).unwrap().into_statement();
        assert_eq!(analyze(&first), analyze(&first), "{sql}");
        assert_ne!(analyze(&first), analyze(&second), "{sql}");
    }
}

/// The first scan of each kind that the filter accepts.
pub(super) fn one_of_each_scan(filter: impl Fn(&Scan) -> bool) -> Vec<Scan> {
    let mut scans: Vec<Scan> = Vec::new();
    for sql in STATEMENTS {
        for scan in analyzed(sql).descendants().filter_map(Node::as_scan) {
            let kind = std::mem::discriminant(scan);
            let mut seen = scans.iter().map(std::mem::discriminant);
            if filter(scan) && !seen.any(|seen| seen == kind) {
                scans.push(scan.clone());
            }
        }
    }
    scans
}

#[test]
fn scan_accessors_cover_every_field_of_that_name() {
    let hints = vec![ResolvedOption {
        qualifier: None,
        name: "h".to_owned(),
        value: int64(1),
        assignment_op: AssignmentOp::Assign,
    }];
    let scans = one_of_each_scan(|_| true);
    assert_eq!(scans.len(), Scan::VARIANT_COUNT);
    for mut scan in scans {
        let text = format!("{scan:#?}");
        let has_field = |name: &str| {
            let is_named = |line: &str| line.trim_start().split(':').next() == Some(name);
            // `Kind(` and `KindScan {` come before the fields.
            let own = text.lines().filter(|line| line.starts_with("        "));
            let mut own = own.filter(|line| !line.starts_with("         "));
            own.any(is_named)
        };
        let has_columns = has_field("column_list") || scan.aggregate_base().is_some();
        assert_eq!(scan.column_list_mut().is_some(), has_columns, "{text}");
        assert_eq!(
            scan.hint_list_mut().is_some(),
            has_field("hint_list"),
            "{text}"
        );
        assert_eq!(
            scan.node_source_mut().is_some(),
            has_field("node_source"),
            "{text}"
        );
        if has_columns {
            let column = ResolvedColumn::new(9_999, "$new", "c", Type::Int64);
            scan.column_list_mut().unwrap().push(column.clone());
            assert_eq!(scan.column_list().last(), Some(&column));
        }
        if has_field("hint_list") {
            scan.set_hint_list(hints.clone());
            assert_eq!(scan.hint_list(), hints);
        }
        if has_field("node_source") {
            scan.set_node_source(NodeSource::TableClause);
            assert_eq!(scan.node_source(), Some(NodeSource::TableClause));
        }
        let is_ordered = text.contains("\n        is_ordered: true");
        assert_eq!(scan.is_ordered(), is_ordered, "{text}");
        scan.clear_is_ordered();
        assert!(!scan.is_ordered());
    }
}

#[test]
fn clearing_the_order_of_a_projection_keeps_its_inputs_order() {
    let mut statement = analyzed("FROM t |> ORDER BY x |> SELECT x");
    let Statement::Query(QueryStmt { query, .. }) = &mut statement else {
        unreachable!();
    };
    let ordered = query.clone();
    query.clear_is_ordered();
    assert!(ordered.is_ordered() && !query.is_ordered());
    assert!(query.spine_child().unwrap().is_ordered());
    assert_ne!(*query, ordered);
}
