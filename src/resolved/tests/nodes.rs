use super::*;

#[test]
fn resolved_column_clones_share_one_payload_and_mutation_detaches() {
    let original = ResolvedColumn::new(1, "table", "column", Type::Array(Arc::new(Type::Int64)));
    let mut cloned = original.clone();

    assert_eq!(
        std::mem::size_of::<ResolvedColumn>(),
        std::mem::size_of::<Arc<ResolvedColumnFields>>()
    );
    assert!(Arc::ptr_eq(&original.0, &cloned.0));

    cloned.id = 2;
    assert!(!Arc::ptr_eq(&original.0, &cloned.0));
    assert_eq!(original.id, 1);
    assert_eq!(cloned.id, 2);
}

#[test]
fn operation_collation_encodes_upstreams_zero_or_one_invariant() {
    let empty = OperationCollation::new();
    assert_eq!(empty.operation(), None);

    let one = OperationCollation::one(crate::types::Collation::UndCi);
    assert_eq!(one.operation(), Some(&crate::types::Collation::UndCi));
}

#[test]
fn clearing_a_result_collation_restores_the_operation_only_state() {
    use crate::types::Collation;

    for original in [
        OperationCollation::new(),
        OperationCollation::one(Collation::UndCi),
    ] {
        let annotated = original.clone().with_result(Collation::UndCi);
        assert_eq!(annotated.result(), &Collation::UndCi);
        for empty in [
            Collation::Unspecified,
            Collation::Children(vec![Collation::Unspecified].into()),
        ] {
            assert_eq!(annotated.clone().with_result(empty), original);
        }
    }
}

#[test]
fn float_literal_occurrence_ids_do_not_change_expression_equality() {
    let literal = |id| Expr::Literal {
        value: Value::Float64(1.5),
        ty: Type::Float64,
        has_explicit_type: false,
        float_literal_id: FloatLiteralId::new(id),
    };
    assert_eq!(
        literal(1),
        literal(2),
        "the ID selects source digits during analysis but is not part of the literal's semantic \
         value; analyzer paths that compare expressions must continue to see equal FLOAT64 \
         literals as equal"
    );
}

#[test]
fn graph_table_identity_uses_catalog_object_identity() {
    let graph: Arc<dyn PropertyGraph> = Arc::new(SimplePropertyGraph::new(["catalog", "graph"]));
    let scan = GraphTableScan {
        property_graph: Arc::clone(&graph),
        input_scan: Box::new(Scan::SingleRow),
        shape_expr_list: Vec::new(),
        column_list: Vec::new(),
    };
    assert_eq!(scan, scan.clone());

    let same_name_different_object = GraphTableScan {
        property_graph: Arc::new(SimplePropertyGraph::new(["catalog", "graph"])),
        ..scan.clone()
    };
    assert_ne!(scan, same_name_different_object);
}

#[test]
fn table_scan_identity_uses_catalog_object_identity() {
    let scan = table_scan_over(Vec::new());
    assert_eq!(scan, scan.clone());

    let same_schema_different_object = TableScan {
        table: Arc::new(SimpleTable::new("t", vec![Column::new("a", Type::Int64)])),
        ..scan.clone()
    };
    assert_ne!(scan, same_schema_different_object);
}
