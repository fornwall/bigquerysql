use super::{assert_well_formed, catalog};
use crate::schema::columns;
use bigquerysql::resolved::{ParameterBinding, Value};
use bigquerysql::{
    AnalyzeOptions, Error, QueryParameters, Type, UndeclaredParameters, analyze_with,
};

/// Analyzes the statement after `<parameters>: `. The parameters are `@p DATE` or `?DATE, INT64`
/// to declare them, `@…`, `@p DATE, …` or `?…` to have the others inferred, `none` to refuse any,
/// or `default`. The types that were inferred follow the tree.
pub(crate) fn tree(case: &str) -> Result<String, Error> {
    let (parameters, sql) = case.split_once(": ").expect("parameters and a statement");
    let options = AnalyzeOptions::default().with_query_parameters(given(parameters));
    let analysis = analyze_with(sql, &catalog(), &options)?;
    assert_well_formed(sql, analysis.statement());
    let inferred = match analysis.undeclared_parameters() {
        None => "none inferred".to_string(),
        Some(UndeclaredParameters::Named(types)) => format!("inferred: {types:?}"),
        Some(UndeclaredParameters::Positional(types)) => format!("inferred: {types:?}"),
    };
    Ok(analysis.statement().debug_string() + &inferred)
}

fn given(parameters: &str) -> QueryParameters {
    if let Some(declared) = parameters.strip_prefix('@') {
        let inferring = declared.strip_suffix('…');
        let declared = columns(inferring.unwrap_or(declared).trim_end_matches(", "));
        let declared = declared.iter().map(|c| (c.name(), c.ty().clone()));
        return match inferring {
            Some(_) => QueryParameters::undeclared_named(declared),
            None => QueryParameters::named(declared),
        };
    }
    match parameters {
        "?…" => QueryParameters::UndeclaredPositional,
        "none" => QueryParameters::None,
        "default" => QueryParameters::default(),
        types => {
            let types = types.trim_start_matches('?').split(", ");
            let declared: Vec<_> = types.map(|ty| format!("p {ty}")).collect();
            let declared = columns(&declared.join(", "));
            QueryParameters::positional(declared.iter().map(|c| c.ty().clone()))
        }
    }
}

#[test]
fn bound_parameter_values_keep_their_parameter_nodes() {
    let key = "gcp-kms://projects/p/locations/l/keyRings/r/cryptoKeys/k";
    for (parameters, binding, sql, node) in [
        (
            "@n STRING",
            ParameterBinding::Name("N".to_owned()),
            "SELECT KEYS.REWRAP_KEYSET('x', @N, b'x')",
            "Parameter(@n) [STRING]",
        ),
        (
            "?STRING",
            ParameterBinding::Position(1),
            "SELECT KEYS.REWRAP_KEYSET('x', ?, b'x')",
            "Parameter(?1) [STRING]",
        ),
    ] {
        let options = AnalyzeOptions::default()
            .with_query_parameters(given(parameters))
            .with_query_parameter_values([(binding, Value::String(key.to_owned()))]);
        let tree = super::tree_with(&catalog(), &options, sql).unwrap();
        assert!(tree.contains(node), "for `{sql}`:\n{tree}");
    }
}

#[test]
fn each_statement_of_a_script_lists_the_parameters_that_its_own_analysis_saw() {
    let options = AnalyzeOptions::default().with_query_parameters(given("?…"));
    let sql = "SELECT ?; SELECT ?;";
    for statement in &bigquerysql::parse_script(sql).unwrap().statements {
        let analysis = bigquerysql::analyze_parsed(statement, sql, &catalog(), &options).unwrap();
        assert_eq!(
            analysis.undeclared_parameters(),
            Some(&UndeclaredParameters::Positional(vec![Type::Int64]))
        );
    }
}
