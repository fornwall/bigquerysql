mod aggregate_and_analytic_modifiers;
mod aggregate_user_defined_call;
mod alter_table;
mod analytic;
mod analyze_entry_points;
mod assert_and_depth;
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
mod crypto_search_signatures;
mod ctas_and_options;
mod data_movement;
mod ddl_column_refusals;
mod ddl_create;
mod ddl_derived_tables;
mod ddl_keys_and_partitioning;
mod ddl_pseudo_columns;
mod dml;
mod dml_nested;
mod dml_subquery;
mod dml_writability;
mod dot_star_proto_enum;
mod drop_function;
mod drop_target_kind;
mod expr_operator;
mod expr_subquery_and_constructor;
mod external_query_catalog;
mod extract_and_quantified;
mod float_literal_images;
mod from_clause;
mod function_call;
mod function_declaration;
mod geography_signatures;
mod grant;
mod graph;
mod group_by;
mod hint;
mod index_ddl;
mod interval_and_datetime;
mod join;
mod keys_and_constraints;
mod literal_coercion;
mod match_recognize;
mod multi_level_aggregation;
mod namespace_ddl;
mod next;
mod null_and_scalar_literals;
mod operator_messages;
mod option_constant_expression;
mod options_and_alter_mixing;
mod order_by_and_limit;
mod order_by_literal;
mod pipe;
mod pivot;
mod post_resolver_ordering;
mod post_resolver_schema;
mod privacy;
mod property_graph;
mod query_parameter;
mod range_functions;
mod range_type;
mod range_variables_and_table_subqueries;
mod request_options;
mod row_access_policy;
mod safe_prefix_and_view_exemptions;
mod scan_and_name_resolution;
mod scope_and_alias;
mod script;
mod set_operation;
#[path = "../support/sink.rs"]
mod sink;
#[path = "../support/stack_budget.rs"]
mod stack_budget;
mod star_and_pseudo_columns;
mod stored_body_reads;
mod subquery_scope;
mod subscript_array_struct;
mod system_variable;
mod table_name_and_sample;
mod temporal_literal;
mod time_travel;
mod tvf_relation_arguments;
mod txn;
mod type_parameters;
mod type_spelling;
mod undeclared_parameters;
mod unported_frontier;
mod value_table;
mod vector_search_metadata;
mod with_clause;
mod with_expression;

use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Catalog, Column, Error, SimpleCatalog, SimpleTable, Type,
    resolved as r,
};
use bigquerysql::{analyze, analyze_with};

#[path = "../support/analyze_fixture.rs"]
mod analyze_fixture;
pub(crate) use analyze_fixture::catalog;

#[path = "../support/well_formed.rs"]
mod well_formed;
pub(crate) use well_formed::{analyzed_against, assert_well_formed};

#[path = "../support/reply.rs"]
pub(crate) mod reply;
pub(crate) use reply::{
    ACCEPTED_OUTRIGHT, assert_messages, assert_replies_against, assert_replies_with,
    assert_service_replies_with_evidence, assert_upstream_replies,
    assert_upstream_replies_with_evidence, rejected_against, rejected_with,
};

#[path = "../support/udf_stub.rs"]
pub(crate) mod udf_stub;

fn analyzed(sql: &str) -> r::Statement {
    analyzed_against(&catalog(), sql)
}

fn rejection(sql: &str, catalog: &dyn Catalog) -> (String, String) {
    let rendered = analyze(sql, catalog)
        .expect_err("BigQuery rejects this")
        .upstream_string();
    let body = rendered
        .strip_prefix("ERROR: ")
        .expect("an analysis rejection");
    match body.rfind(" [at ") {
        Some(at) => (body[..at].to_string(), body[at + 1..].to_string()),
        None => (body.to_string(), String::new()),
    }
}

fn resolved(sql: &str) -> String {
    analyzed(sql).debug_string()
}

fn err(sql: &str) -> Error {
    rejected_against(&catalog(), sql)
}

fn reply(sql: &str) -> String {
    err(sql).bigquery_string()
}

#[track_caller]
fn assert_resolves(sqls: &[&str]) {
    for sql in sqls {
        analyzed(sql);
    }
}

#[track_caller]
fn assert_resolved_contains(cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        let dump = resolved(sql);
        assert!(
            dump.contains(want),
            "`{sql}` should contain `{want}`:\n{dump}"
        );
    }
}

#[track_caller]
fn assert_analysis_messages(cases: &[(&str, &str)]) {
    for (sql, message) in cases {
        match err(sql) {
            Error::Analysis { message: got, .. } => assert_eq!(got, *message, "for `{sql}`"),
            other => panic!("expected an analysis error for `{sql}`, got {other:?}"),
        }
    }
}

#[track_caller]
fn assert_unpositioned_messages(cases: &[(&str, &str)]) {
    for (sql, message) in cases {
        let error = err(sql);
        assert_eq!(error.message(), *message, "for `{sql}`");
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

#[track_caller]
fn assert_product_restrictions(cases: &[(&str, &str)]) {
    for (sql, message) in cases {
        let error = err(sql);
        assert_eq!(error.message(), *message, "for `{sql}`");
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

#[track_caller]
fn assert_diverging_product_restrictions(cases: &[(&str, &str, &str)], why: &str) {
    for (sql, port, service) in cases {
        assert_ne!(
            port, service,
            "`{sql}` agrees with the service, so `{why}` looks closed"
        );
        let error = err(sql);
        assert_eq!(
            error.message(),
            *port,
            "for `{sql}`: the service answers `{service}`; {why}"
        );
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::ProductRestriction),
            "for `{sql}`"
        );
        assert_eq!(error.span(), None, "for `{sql}`");
    }
}

fn assert_unsupported(sqls: &[&str]) {
    assert_rejected(sqls, "Unsupported", |e| {
        matches!(e, Error::Unsupported { .. })
    });
}

fn assert_analysis_error(sqls: &[&str]) {
    assert_rejected(sqls, "an Analysis error", |e| {
        matches!(e, Error::Analysis { .. })
    });
}

fn assert_rejected(sqls: &[&str], want: &str, pred: fn(&Error) -> bool) {
    for sql in sqls {
        match analyze(sql, &catalog()) {
            Ok(_) => panic!("expected {want} for `{sql}`, but it resolved"),
            Err(e) if pred(&e) => {}
            Err(e) => panic!("expected {want} for `{sql}`, got {e:?}"),
        }
    }
}

#[track_caller]
fn assert_service_replies<S: AsRef<str>>(cases: &[(S, &str)]) {
    assert_service_replies_with_evidence(cases, "");
}

#[track_caller]
fn assert_messages_with_evidence<S: AsRef<str>>(cases: &[(S, &str)], evidence: &str) {
    assert_replies_against(&catalog(), cases, evidence, reply::message);
}

fn err_with(sql: &str, options: &AnalyzeOptions) -> Error {
    rejected_with(&catalog(), sql, options)
}

fn resolved_with(sql: &str, options: &AnalyzeOptions) -> String {
    let stmt = analyze_with(sql, &catalog(), options)
        .expect("should analyze")
        .into_statement();
    assert_well_formed(sql, &stmt);
    stmt.debug_string()
}

#[track_caller]
fn assert_analysis_grows_linearly(
    label: &str,
    width: usize,
    sql_of_width: impl Fn(usize) -> String,
) {
    let fastest = |width: usize| {
        let sql = sql_of_width(width);
        (0..3)
            .map(|_| {
                let started = std::time::Instant::now();
                let analyzed = analyze(&sql, &catalog());
                let elapsed = started.elapsed();
                assert!(
                    analyzed.is_ok(),
                    "{label} at width {width}: {:?}",
                    analyzed.err()
                );
                elapsed
            })
            .min()
            .expect("three runs")
    };
    let narrow = fastest(width);
    let wide = fastest(width * 10);
    let ratio = wide.as_secs_f64() / narrow.as_secs_f64().max(1e-6);
    assert!(
        ratio < 40.0,
        "{label}: ten times the width took {ratio:.0} times as long ({narrow:?} -> {wide:?}); \
         linear work grows about tenfold and quadratic work about a hundredfold"
    );
}
