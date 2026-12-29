use super::{assert_well_formed, catalog};
use crate::schema::columns;
use bigquerysql::resolved::Value;
use bigquerysql::{
    AnalyzeOptions, Error, QueryParameter, QueryParameters, Type, UndeclaredParameter, analyze_with,
};

/// Analyzes the statement after `<parameters>: `. The parameters are `@p DATE` or `?DATE, INT64`
/// to declare them, `@…` or `?…` to have them inferred, or `default`. The types that were inferred
/// follow the tree.
pub(crate) fn tree(case: &str) -> Result<String, Error> {
    let (parameters, sql) = case.split_once(": ").expect("parameters and a statement");
    let options = AnalyzeOptions {
        query_parameters: given(parameters),
        ..AnalyzeOptions::default()
    };
    let analysis = analyze_with(sql, &catalog(), &options)?;
    assert_well_formed(sql, analysis.statement());
    let inferred = analysis.undeclared_parameters().iter().map(|parameter| {
        let name = parameter.name.as_deref();
        format!("{} {}", name.unwrap_or("?"), parameter.ty)
    });
    let inferred = inferred.collect::<Vec<_>>().join(", ");
    Ok(format!(
        "{}inferred: {inferred}\n",
        analysis.statement().debug_string()
    ))
}

fn given(parameters: &str) -> QueryParameters {
    match parameters {
        "@…" => QueryParameters::undeclared_named(),
        "?…" => QueryParameters::undeclared_positional(),
        "default" => QueryParameters::default(),
        declared => match declared.strip_prefix('?') {
            Some(types) => {
                let types: Vec<_> = types.split(", ").map(|ty| format!("p {ty}")).collect();
                let declared = columns(&types.join(", "));
                QueryParameters::positional(declared.into_iter().map(|column| column.ty))
            }
            None => {
                let declared = columns(declared.trim_start_matches('@'));
                let named = declared
                    .into_iter()
                    .map(|column| (column.name.to_string(), column.ty));
                QueryParameters::named(named)
            }
        },
    }
}

#[test]
fn bound_parameter_values_keep_their_parameter_nodes() {
    let key = "gcp-kms://projects/p/locations/l/keyRings/r/cryptoKeys/k";
    let known = QueryParameter {
        ty: Type::String,
        value: Some(Value::String(key.to_owned())),
    };
    for (query_parameters, sql, node) in [
        (
            QueryParameters::named([("N", known.clone())]),
            "SELECT KEYS.REWRAP_KEYSET('x', @n, b'x')",
            "Parameter(@n, STRING)",
        ),
        (
            QueryParameters::positional([known]),
            "SELECT KEYS.REWRAP_KEYSET('x', ?, b'x')",
            "Parameter(?1, STRING)",
        ),
    ] {
        let options = AnalyzeOptions {
            query_parameters,
            ..AnalyzeOptions::default()
        };
        let tree = super::tree_with(&catalog(), &options, sql).unwrap();
        assert!(tree.contains(node), "for `{sql}`:\n{tree}");
    }
}

#[test]
fn each_statement_of_a_script_lists_the_parameters_that_its_own_analysis_saw() {
    let options = AnalyzeOptions {
        query_parameters: given("?…"),
        ..AnalyzeOptions::default()
    };
    let sql = "SELECT ?; SELECT ?;";
    for statement in &bigquerysql::parse_script(sql).unwrap().statements {
        let analysis = bigquerysql::analyze_parsed(statement, sql, &catalog(), &options).unwrap();
        assert_eq!(
            analysis.undeclared_parameters(),
            [UndeclaredParameter {
                name: None,
                ty: Type::Int64
            }]
        );
    }
}
