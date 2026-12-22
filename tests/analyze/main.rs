mod aggregate_and_analytic_modifiers;
mod aggregate_user_defined_call;
mod alter_table;
mod analytic;
mod analyze_entry_points;
mod builtin_identity;
mod builtin_signatures;
mod called_body;
#[path = "../support/cases.rs"]
mod cases;
mod catalog_lookup;
mod cluster_by;
mod collation;
mod column_default;
mod column_definitions;
mod create_table;
mod data_movement;
mod default_time_zone;
mod dml;
mod dml_nested;
mod dml_writability;
mod dot_star;
mod expr_subquery_and_constructor;
mod external_query_catalog;
mod extract_and_quantified;
mod from_clause;
mod function_call;
mod function_declaration;
mod generated_column;
mod grant;
mod group_by;
mod hint;
mod join;
mod keys_and_constraints;
mod labels;
mod literal;
mod malformed_catalog;
mod malformed_tree;
mod match_recognize;
mod namespace_ddl;
#[path = "../support/nest.rs"]
mod nest;
mod nesting_depth;
mod option_constant_expression;
mod options;
mod order_by_and_limit;
mod partition_by;
mod pipe;
mod privacy;
mod query_parameter;
mod request_options;
mod row_access_policy;
mod safe_prefix;
#[path = "../support/schema.rs"]
mod schema;
mod script;
mod set_operation;
#[path = "../support/sink.rs"]
mod sink;
#[path = "../support/stack_budget.rs"]
mod stack_budget;
mod star_and_pseudo_columns;
mod statement_support;
mod stored_body_reads;
mod stub_function;
mod subscript_array_struct;
mod table_valued_function;
mod tablesample;
mod time_travel;
mod type_spelling;
mod user_defined_call;
mod with_expression;

use bigquerysql::{Analysis, AnalysisKind, AnalyzeOptions, Catalog, parse};

#[path = "../support/analyze_fixture.rs"]
mod analyze_fixture;
pub(crate) use analyze_fixture::catalog;

#[path = "../support/well_formed.rs"]
mod well_formed;

#[path = "../support/analysis.rs"]
mod analysis;
pub(crate) use analysis::{
    analyzed, analyzed_against, assert_cases, assert_well_formed, tree, tree_with,
};

/// The debug string of the tree `sql` resolves to against the fixture catalog.
#[track_caller]
fn resolved(sql: &str) -> String {
    analyzed(sql).debug_string()
}

/// Analyzes `sql` through `bigquerysql::service::analyze_request`, which adds the checks BigQuery
/// applies to a whole request.
fn request(sql: &str, catalog: &dyn Catalog) -> bigquerysql::Result<Analysis> {
    let parsed = parse(sql)?;
    bigquerysql::service::analyze_request(&parsed, sql, catalog, &AnalyzeOptions::default())
}

/// Expands `50 «(»1«)»`.
fn nested(line: &str) -> String {
    let (levels, template) = line.split_once(' ').expect("a count and a template");
    nest::nest(template, levels.parse().expect("a count"))
}

#[test]
fn case_files_have_their_recorded_outcomes() {
    cases::assert_case_files("tests/analyze", |topic| {
        let catalog = match topic {
            "aggregate_user_defined_call" => aggregate_user_defined_call::catalog(),
            "alter_table" => alter_table::catalog_with_parameterized_columns(),
            "collation" => collation::catalog(),
            "dml" => dml::catalog(),
            "dml_nested" => dml_nested::catalog(),
            "dml_writability" => dml_writability::catalog(),
            "from_clause" => from_clause::catalog(),
            "function_call" => function_call::catalog(),
            "generated_column" => generated_column::catalog(),
            "keys_and_constraints" => keys_and_constraints::catalog(),
            "privacy_policy" => privacy::catalog_with_a_privacy_policy(),
            "table_valued_function" => table_valued_function::catalog(),
            "time_travel" => time_travel::catalog(),
            "type_spelling" => type_spelling::catalog(),
            "user_defined_call" => user_defined_call::catalog(),
            _ => catalog(),
        };
        let topic = topic.to_string();
        move |sql: &str| match topic.as_str() {
            "called_body" => called_body::tree(sql),
            "default_time_zone" => default_time_zone::tree(sql),
            "in_a_script" => cluster_by::tree_in_a_script(sql),
            "nesting_depth" => tree(&catalog, &nested(sql)),
            "privacy_call" => tree(&catalog, &privacy::call(sql)),
            "column_default_call" => tree(&catalog, &column_default::calling(sql)),
            "query_parameter" => query_parameter::tree(sql),
            "request_option" => request_options::unevaluated_key(sql),
            "script_nesting" => script::validated(&nested(sql)),
            "script_validation" => script::validated(sql),
            "script_variable" => script::variables(sql),
            _ => tree(&catalog, sql),
        }
    });
}
