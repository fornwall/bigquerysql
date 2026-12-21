use super::{catalog, resolved};
use bigquerysql::analyze;
use bigquerysql::resolved as r;

#[test]
fn a_set_operation_resolves_into_one_scan_with_an_item_per_branch() {
    let three = resolved("SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3");
    assert_eq!(three.matches("SetOperationScan").count(), 1);
    assert_eq!(three.matches("input:").count(), 3);
}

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
    assert_eq!(clone, stmt);
    assert!(format!("{stmt:?}").contains("SetOperation"));
    drop(clone);
    drop(stmt);
}

#[test]
fn recursive_by_name_terms_map_columns_and_collations_in_seed_order() {
    for modifier in ["BY NAME", "STRICT CORRESPONDING"] {
        let sql = format!(
            "WITH RECURSIVE t AS (SELECT 1 AS a, COLLATE('x', 'und:ci') AS b \
             UNION ALL {modifier} SELECT b, a + 1 AS a FROM t WHERE a < 2) SELECT * FROM t"
        );
        let statement = super::analyzed(&sql);
        let r::Statement::Query(query) = &statement else {
            panic!("query")
        };
        let r::Scan::With(with) = &query.query else {
            panic!("WITH")
        };
        let r::Scan::Recursive(recursive) = &with.entries[0].subquery else {
            panic!("recursive")
        };
        for columns in [
            &recursive.column_list,
            &recursive.non_recursive_term.output_column_list,
            &recursive.recursive_term.output_column_list,
        ] {
            assert_eq!(
                columns
                    .iter()
                    .map(|column| column.name.as_ref())
                    .collect::<Vec<_>>(),
                ["a", "b"]
            );
            assert_eq!(columns[0].ty, bigquerysql::Type::Int64);
            assert_eq!(columns[1].ty, bigquerysql::Type::String);
            assert_eq!(columns[1].collation, recursive.column_list[1].collation);
        }
        assert_ne!(
            recursive.column_list[1].collation,
            bigquerysql::types::Collation::Unspecified
        );
        let r::Scan::Project(project) = &*recursive.recursive_term.scan else {
            panic!("reordered project")
        };
        assert_eq!(
            project.node_source,
            Some(r::NodeSource::SetOperationCorresponding)
        );
        assert!(project.exprs.is_empty());

        let mut broken = statement.clone();
        let r::Statement::Query(query) = &mut broken else {
            unreachable!()
        };
        let r::Scan::With(with) = &mut query.query else {
            unreachable!()
        };
        let r::Scan::Recursive(recursive) = &mut with.entries[0].subquery else {
            unreachable!()
        };
        recursive.recursive_term.output_column_list.swap(0, 1);
        assert!(!r::validate::validate(&broken).is_empty());
    }
}

#[test]
fn recursive_by_name_seed_union_retains_matching_metadata_and_casts_by_name() {
    let statement = super::analyzed(
        "WITH RECURSIVE t AS (SELECT 1 AS a, 'x' AS b UNION ALL BY NAME \
         SELECT 'y' AS b, 2.5 AS a UNION ALL BY NAME \
         SELECT b, a + 1 AS a FROM t WHERE a < 2) SELECT * FROM t",
    );
    let r::Statement::Query(query) = &statement else {
        panic!("query")
    };
    let r::Scan::With(with) = &query.query else {
        panic!("WITH")
    };
    let r::Scan::Recursive(recursive) = &with.entries[0].subquery else {
        panic!("recursive")
    };
    let r::Scan::SetOperation(seed) = &*recursive.non_recursive_term.scan else {
        panic!("seed union")
    };
    assert_eq!(
        seed.column_match_mode,
        r::SetOperationColumnMatchMode::Corresponding
    );
    assert_eq!(
        seed.column_propagation_mode,
        r::SetOperationColumnPropagationMode::Strict
    );
    assert_eq!(seed.input_item_list.len(), 2);
    for item in &seed.input_item_list {
        assert_eq!(item.output_column_list[0].name.as_ref(), "a");
        assert_eq!(item.output_column_list[0].ty, bigquerysql::Type::Float64);
        assert_eq!(item.output_column_list[1].name.as_ref(), "b");
        assert_eq!(item.output_column_list[1].ty, bigquerysql::Type::String);
    }
}

#[test]
fn aliased_set_operation_operands_preserve_each_input_producer() {
    let statement = super::analyzed("(SELECT 1 AS x) AS q1 UNION ALL (SELECT 2 AS x) AS q2");
    let r::Statement::Query(query) = &statement else {
        panic!("query")
    };
    let r::Scan::SetOperation(set) = &query.query else {
        panic!("set operation")
    };
    assert_eq!(
        set.input_item_list[0].output_column_list[0]
            .table_name
            .as_ref(),
        "q1"
    );
    assert_eq!(
        set.input_item_list[1].output_column_list[0]
            .table_name
            .as_ref(),
        "q2"
    );
    assert_eq!(set.column_list[0].table_name.as_ref(), "$union_all");
}

#[test]
fn aliased_set_operation_recursive_terms_preserve_seed_and_step_producers() {
    for modifier in ["", "BY NAME", "STRICT CORRESPONDING"] {
        let sql = format!(
            "WITH RECURSIVE t AS ((SELECT 1 AS n) AS seed UNION ALL {modifier} (SELECT n + 1 AS n FROM t WHERE n < 3) AS step) SELECT * FROM t"
        );
        let statement = super::analyzed(&sql);
        let r::Statement::Query(query) = &statement else {
            panic!("query")
        };
        let r::Scan::With(with) = &query.query else {
            panic!("WITH")
        };
        let r::Scan::Recursive(recursive) = &with.entries[0].subquery else {
            panic!("recursive")
        };
        assert_eq!(
            recursive.non_recursive_term.output_column_list[0]
                .table_name
                .as_ref(),
            "seed"
        );
        assert_eq!(
            recursive.recursive_term.output_column_list[0]
                .table_name
                .as_ref(),
            "step"
        );
        assert_eq!(recursive.column_list[0].table_name.as_ref(), "$union_all");
        assert_eq!(recursive.column_list[0].name.as_ref(), "n");
    }
}
