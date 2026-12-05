#![forbid(unsafe_code)]

//! Upstream-renderer fidelity tests for the reference dump.

mod aggregate_and_analytic_modifiers;
mod alter_table;
mod analytic;
mod assert_and_depth;
mod collation;
mod column_default;
mod connection;
mod ctas_and_options;
mod ddl_pseudo_columns;
mod expr_subquery_and_constructor;
mod graph;
mod hint;
mod join;
mod match_recognize;
mod privacy;
mod query_composition;
mod row_access_policy;
mod signature_argument_names;
mod star_and_pseudo_columns;
mod subscript_array_struct;
mod time_travel;
mod tvf_relation_arguments;
mod undeclared_parameters;
mod upstream_format;
mod value_table;
mod with_clause;

use bigquerysql as fe;
use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    catalog::SimpleConnection,
    resolved as r,
    types::{ParameterBound, TypeParameters},
};
use bigquerysql_compliance::reference::dump as upstream_dump;

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_connection(SimpleConnection::new(["$connection_default"]))
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("x", Type::Int64),
                Column::new("label", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "KeyValue",
            vec![
                Column::new("Key", Type::Int64),
                Column::new("Value", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "ParameterizedValue",
            vec![
                Column::new("Value", Type::String)
                    .with_type_parameters(TypeParameters::StringLength(ParameterBound::Written(1))),
            ],
        ))
        .with_table(SimpleTable::new(
            "PassthroughTableWithPseudoColumn",
            vec![
                Column::new("b", Type::Int64),
                Column::pseudo("_PSEUDO", Type::Int64),
            ],
        ))
}

fn analyzed(sql: &str) -> r::Statement {
    let stmt = fe::analyze(sql, &catalog())
        .expect("should analyze")
        .into_statement();
    assert_well_formed(sql, &stmt);
    stmt
}

fn assert_well_formed(sql: &str, stmt: &r::Statement) {
    let violations = r::validate::validate(stmt);
    assert!(
        violations.is_empty(),
        "`{sql}` resolved to a malformed tree:\n{}\n\n{}",
        violations
            .iter()
            .map(|v| format!("  {v}"))
            .collect::<Vec<_>>()
            .join("\n"),
        stmt.debug_string(),
    );
}

fn upstream(sql: &str) -> String {
    upstream_dump::upstream_debug_string(&analyzed(sql))
}

fn upstream_in_a_script(sql: &str) -> String {
    let options = fe::AnalyzeOptions::default()
        .with_temporary_table_holder(fe::service::session::TemporaryTableHolder::ScriptOrSession);
    let stmt = fe::analyze_with(sql, &catalog(), &options)
        .expect("should analyze in a script")
        .into_statement();
    assert_well_formed(sql, &stmt);
    upstream_dump::upstream_debug_string(&stmt)
}
