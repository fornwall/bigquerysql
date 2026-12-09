mod aggregate_and_analytic_modifiers;
mod aggregate_user_defined_call;
mod alter_table;
mod analytic;
mod analyze_entry_points;
mod analyze_statements;
mod builtin_identity;
mod builtin_signatures;
mod cast;
mod catalog_downcast;
mod catalog_failures;
#[path = "../support/catalog_stub.rs"]
mod catalog_stub;
mod check_ordering;
mod cluster_by;
mod collation;
mod column_default;
mod composite_and_grouping_refusals;
mod create_model;
mod create_table;
mod create_table_like_clone_copy;
mod create_view;
mod data_movement;
mod ddl_column_refusals;
mod dml;
mod dml_nested;
mod dml_writability;
mod dot_star_proto_enum;
mod drop_function;
mod drop_target_kind;
mod entity_ddl;
mod expr_subquery_and_constructor;
mod external_query_catalog;
mod extract_and_quantified;
mod from_clause;
mod function_call;
mod function_declaration;
mod grant;
mod group_by;
mod hint;
mod index_ddl;
mod interval_and_datetime;
mod join;
mod keys_and_constraints;
mod labels;
mod literal;
mod match_recognize;
mod multi_level_aggregation;
mod name_resolution;
mod namespace_ddl;
mod nesting_depth;
mod operator;
mod option_constant_expression;
mod options;
mod order_by_and_limit;
mod partition_by;
mod pipe;
mod pivot;
mod privacy;
mod property_graph;
mod query_block_order;
mod query_parameter;
mod range;
mod request_options;
mod row_access_policy;
mod safe_prefix_and_view_exemptions;
mod script;
mod set_operation;
#[path = "../support/sink.rs"]
mod sink;
#[path = "../support/stack_budget.rs"]
mod stack_budget;
mod star_and_pseudo_columns;
mod statement_support;
mod stored_body_reads;
mod subscript_array_struct;
mod system_variable;
mod table_scan;
mod table_valued_function;
mod tablesample;
mod temporal_literal;
mod time_travel;
mod type_parameters;
mod type_spelling;
mod user_defined_call;
mod value_table;
mod vector_search_metadata;
mod with_clause;
mod with_expression;

use bigquerysql::ErrorKind;
use bigquerysql::{Analysis, AnalysisKind, AnalyzeOptions, Catalog, analyze_with, parse};

#[path = "../support/analyze_fixture.rs"]
mod analyze_fixture;
pub(crate) use analyze_fixture::catalog;

#[path = "../support/well_formed.rs"]
mod well_formed;

#[path = "../support/analysis.rs"]
mod analysis;
pub(crate) use analysis::{
    ACCEPTED, analyzed, analyzed_against, assert_outcomes, assert_outcomes_against,
    assert_outcomes_with, assert_well_formed, rejected, rejected_against, rejected_with,
};

#[path = "../support/udf_stub.rs"]
pub(crate) mod udf_stub;

/// The debug string of the tree `sql` resolves to against the fixture catalog.
#[track_caller]
fn resolved(sql: &str) -> String {
    analyzed(sql).debug_string()
}

#[track_caller]
fn resolved_with(sql: &str, options: &AnalyzeOptions) -> String {
    let stmt = analyze_with(sql, &catalog(), options)
        .expect("should analyze")
        .into_statement();
    assert_well_formed(sql, &stmt);
    stmt.debug_string()
}

/// Analyzes `sql` through the service's request entry point, which adds the request checks.
fn request(sql: &str, catalog: &dyn Catalog) -> bigquerysql::Result<Analysis> {
    let parsed = parse(sql)?;
    bigquerysql::service::analyze_request(&parsed, sql, catalog, &AnalyzeOptions::default())
}

#[track_caller]
fn assert_trees_contain(cases: &[(&str, &str)]) {
    for (sql, fragment) in cases {
        let tree = resolved(sql);
        assert!(tree.contains(fragment), "for `{sql}`:\n{tree}");
    }
}

#[track_caller]
fn assert_resolves<S: AsRef<str>>(sqls: &[S]) {
    for sql in sqls {
        analyzed(sql.as_ref());
    }
}

/// Pins known divergences from BigQuery as `(sql, this crate's outcome, BigQuery's outcome)`,
/// both written as [`assert_outcomes`] expects them.
#[track_caller]
fn assert_divergences(cases: &[(&str, &str, &str)]) {
    for (sql, ours, bigquery) in cases {
        assert_ne!(
            ours, bigquery,
            "`{sql}` no longer diverges: pin it with `assert_outcomes`"
        );
        assert_outcomes(&[(sql, ours)]);
    }
}

/// Checks each `(sql, message)` row is rejected without a position by a BigQuery product
/// restriction.
#[track_caller]
fn assert_product_restrictions<S: AsRef<str>, M: AsRef<str>>(cases: &[(S, M)]) {
    for (sql, message) in cases {
        let sql = sql.as_ref();
        let error = rejected(sql);
        assert_eq!(error.message(), message.as_ref(), "for `{sql}`");
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

#[track_caller]
fn assert_unsupported(sqls: &[&str]) {
    for sql in sqls {
        let error = rejected(sql);
        assert_eq!(error.kind(), ErrorKind::Unsupported, "`{sql}`: {error:?}");
    }
}

#[track_caller]
fn assert_analysis_error(sqls: &[&str]) {
    for sql in sqls {
        let error = rejected(sql);
        assert!(
            matches!(error.kind(), ErrorKind::Analysis(_)),
            "`{sql}`: {error:?}"
        );
    }
}
