use super::support::{analyzed, catalog, inner_linear, outer_linear};
use crate::analysis::assert_outcomes_with;
use bigquerysql::analyze;
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalyzeOptions, Column, QueryParameters, SimpleTable, Type, resolved as r};

fn graph_set(statement: &r::Statement) -> &r::SetOperationScan {
    let r::Scan::SetOperation(set) = &outer_linear(statement).scan_list[0] else {
        panic!("graph set operation")
    };
    set
}

#[test]
fn with_projects_a_new_working_table_for_the_next_operator() {
    let statement = analyzed("GRAPH g LET x = 1 WITH x + 1 AS y RETURN y * 2 AS result");
    let linear = inner_linear(&statement);
    assert_eq!(linear.scan_list.len(), 3);
    let r::Scan::Project(with_scan) = &linear.scan_list[1] else {
        panic!("WITH resolves to a projection")
    };
    assert_eq!(with_scan.column_list.len(), 1);
    assert_eq!(with_scan.column_list[0].name.as_ref(), "y");
    assert_eq!(with_scan.column_list[0].table_name.as_ref(), "$graph_table");

    let r::Scan::Project(return_scan) = &linear.scan_list[2] else {
        panic!("RETURN resolves after WITH")
    };
    assert!(matches!(&*return_scan.input, r::Scan::GraphRef(_)));
}

#[test]
fn for_flattens_an_array_and_exposes_element_and_offset_columns() {
    let statement =
        analyzed("GRAPH g LET xs = [10, 20] FOR x IN xs WITH OFFSET AS off RETURN x, off");
    let linear = inner_linear(&statement);
    let r::Scan::Array(for_scan) = &linear.scan_list[1] else {
        panic!("FOR resolves to ArrayScan")
    };
    assert_eq!(for_scan.array_expr_list.len(), 1);
    assert_eq!(for_scan.element_column_list.len(), 1);
    assert_eq!(for_scan.element_column_list[0].name.as_ref(), "x");
    assert_eq!(
        for_scan
            .array_offset_column
            .as_ref()
            .expect("WITH OFFSET column")
            .name
            .as_ref(),
        "off"
    );
    assert_eq!(for_scan.column_list.len(), 3);
    assert!(matches!(
        for_scan.input.as_deref(),
        Some(r::Scan::GraphRef(_))
    ));
}

#[test]
fn a_sample_operand_parameter_is_type_checked_rather_than_coerced() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("i", Type::Int64),
        ("f", Type::Float64),
        ("s", Type::String),
    ]));
    // BigQuery has no BERNOULLI, so a well-typed operand passes the operand type check and can only
    // get as far as the unpositioned post-resolver method gate
    assert_outcomes_with(
        &catalog(),
        &options,
        &[
            (
                "GRAPH g TABLESAMPLE BERNOULLI (@i PERCENT) RETURN 1 AS x",
                "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            ),
            (
                "GRAPH g TABLESAMPLE BERNOULLI (@f PERCENT) RETURN 1 AS x",
                "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            ),
            (
                "GRAPH g TABLESAMPLE BERNOULLI (@i ROWS) RETURN 1 AS x",
                "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            ),
        ],
    );
    // a mistyped parameter is refused by a positioned resolver gate, before the post-resolver ever
    // sees the method
    assert_outcomes_with(
        &catalog(),
        &options,
        &[
            (
                "GRAPH g TABLESAMPLE BERNOULLI (@s PERCENT) RETURN 1 AS x",
                "PERCENT expects either a double or an integer literal or parameter at [1:32]",
            ),
            (
                "GRAPH g TABLESAMPLE BERNOULLI (@f ROWS) RETURN 1 AS x",
                "ROWS expects an integer literal or parameter at [1:32]",
            ),
            (
                "GRAPH g TABLESAMPLE BERNOULLI (5 PERCENT) REPEATABLE(@f) RETURN 1",
                "REPEATABLE expects an integer literal or parameter at [1:54]",
            ),
        ],
    );
}

#[test]
fn tablesample_partition_by_is_checked_like_any_partition_by() {
    let error = analyze(
        "GRAPH g LET a = [1, 2] TABLESAMPLE RESERVOIR (5 ROWS PARTITION BY a) RETURN 1 AS x",
        &catalog(),
    )
    .expect_err("BigQuery has no RESERVOIR");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Unsupported sampling method RESERVOIR for TABLESAMPLE."
    );
}

#[test]
fn a_colliding_weight_name_is_reported_at_the_star() {
    let error = analyze(
        "GRAPH g LET weight = 1 TABLESAMPLE BERNOULLI (5 PERCENT) WITH WEIGHT RETURN *",
        &catalog(),
    )
    .expect_err("two columns named weight cannot expand");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Ambiguous name: weight [at 1:77]"
    );
}

#[test]
fn the_sample_operators_weight_may_not_redeclare_a_correlated_graph_variable() {
    let analyze = |sql: &str| analyze(sql, &catalog());
    let error = analyze(
        "GRAPH g LET n = 1 CALL (n) { LET x = 1 TABLESAMPLE SYSTEM (5 PERCENT) \
         WITH WEIGHT AS n RETURN x } RETURN x",
    )
    .expect_err("the weight name is taken by the captured variable");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Variable name: n already exists [at 1:40]"
    );

    let error = analyze(
        "GRAPH g LET n = 1 CALL (n) { LET x = 1 TABLESAMPLE SYSTEM (5 PERCENT) \
         WITH WEIGHT RETURN x } RETURN x",
    )
    .expect_err("BigQuery has no WITH WEIGHT at all");
    assert_eq!(
        error.upstream_string(),
        "ERROR: WITH WEIGHT is unsupported with TABLESAMPLE.",
        "an uncontended weight name clears the positioned redeclaration gate and is left to \
         the unpositioned post-resolver",
    );
}

#[test]
fn tablesample_partition_by_sees_no_correlated_name() {
    let catalog = catalog().with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
    let error = analyze(
        "SELECT (SELECT COUNT(*) FROM GRAPH_TABLE(g LET y = 1 RETURN y) gt \
             TABLESAMPLE RESERVOIR (5 ROWS PARTITION BY x)) FROM t",
        &catalog,
    )
    .expect_err("the sample clause is not correlated");
    assert_eq!(
        error.upstream_string(),
        "ERROR: Unrecognized name: x [at 1:110]"
    );
}

#[test]
fn graph_set_operation_aligns_strict_outputs_by_name() {
    let statement = analyzed(
        "GRAPH g RETURN 1 AS x, 2 AS y \
         UNION ALL RETURN 3 AS y, 4 AS x",
    );
    let set = graph_set(&statement);
    assert_eq!(set.op_type, r::SetOperationType::UnionAll);
    assert_eq!(set.input_item_list.len(), 2);
    assert_eq!(set.column_list[0].name.as_ref(), "x");
    assert_eq!(set.column_list[1].name.as_ref(), "y");
    assert_eq!(
        set.input_item_list[1].output_column_list[0].name.as_ref(),
        "x"
    );
    assert_eq!(
        set.input_item_list[1].output_column_list[1].name.as_ref(),
        "y"
    );
}

#[test]
fn bigquery_preserves_the_graph_set_propagation_feature_gate() {
    for mode in ["FULL", "LEFT", "INNER"] {
        let sql = format!("GRAPH g RETURN 1 AS x {mode} UNION ALL RETURN 2 AS x");
        let error =
            analyze(&sql, &catalog()).expect_err("BigQuery has graph set propagation disabled");
        assert_eq!(
            error.message(),
            "Gql set operation does not support column propagation mode"
        );
    }
}

#[test]
fn graph_set_operation_casts_cross_type_columns_to_the_common_supertype() {
    let statement = analyzed("GRAPH g RETURN 1 AS x UNION ALL RETURN 2.5 AS x");
    let set = graph_set(&statement);
    assert_eq!(set.column_list[0].ty, bigquerysql::Type::Float64);
    assert_eq!(
        set.column_match_mode,
        r::SetOperationColumnMatchMode::Corresponding
    );
    assert_eq!(
        set.column_propagation_mode,
        r::SetOperationColumnPropagationMode::Strict
    );
    let r::Scan::GraphLinear(first) = &*set.input_item_list[0].scan else {
        panic!("set branch is a graph linear scan")
    };
    let r::Scan::Project(cast) = first.scan_list.last().expect("RETURN tail") else {
        panic!("the first branch needs a cast project")
    };
    assert_eq!(cast.column_list[0].ty, bigquerysql::Type::Float64);
    assert!(matches!(
        cast.exprs[0].expr,
        r::Expr::Literal {
            value: r::Value::Float64(value),
            ..
        } if value == 1.0
    ));
}

#[test]
fn for_carries_the_arrays_element_collation_onto_the_element_column() {
    let statement = analyzed(
        "GRAPH g LET xs = [COLLATE('a','und:ci')] FOR x IN xs WITH OFFSET AS off RETURN x, off",
    );
    let linear = inner_linear(&statement);
    let r::Scan::Array(for_scan) = &linear.scan_list[1] else {
        panic!("FOR resolves to ArrayScan")
    };
    assert_eq!(
        for_scan.element_column_list[0].collation,
        bigquerysql::types::Collation::UndCi
    );
    assert_eq!(
        for_scan
            .array_offset_column
            .as_ref()
            .expect("WITH OFFSET column")
            .collation,
        bigquerysql::types::Collation::Unspecified
    );
}
