use super::{catalog, err, err_with, resolved_with};
use bigquerysql::analyze_with;
use bigquerysql::resolved::visit::Visitable;
use bigquerysql::{AnalysisKind, AnalyzeOptions, QueryParameters, Type, resolved as r};

#[test]
fn a_string_query_parameter_reaches_a_temporal_position() {
    let string_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    let dump = |sql: &str| resolved_with(sql, &string_p);

    assert_eq!(
        dump("SELECT ARRAY<DATE>[@p]"),
        "\
QueryStmt
  output_columns:
    $col1 := $query.$col1#1 [ARRAY<DATE>]
  ProjectScan [$query.$col1#1]
    $col1#1 := $make_array(Cast(Parameter(@p) [STRING]) [DATE]) [ARRAY<DATE>]
    SingleRowScan
"
    );
    assert_eq!(
        dump("SELECT STRUCT<d DATE>(@p)"),
        "\
QueryStmt
  output_columns:
    $col1 := $query.$col1#1 [STRUCT<d DATE>]
  ProjectScan [$query.$col1#1]
    $col1#1 := MakeStruct(Cast(Parameter(@p) [STRING]) [DATE]) [STRUCT<d DATE>]
    SingleRowScan
"
    );

    assert_eq!(
        dump("INSERT INTO dated (d) VALUES (@p)"),
        "\
InsertStmt
  insert_column_list: dated.d#1
  column_access_list: WRITE
  table_scan:
    TableScan(dated) [dated.d#1] column_index_list=[0]
  InsertRow
    value: Cast(Parameter(@p) [STRING]) [DATE]
"
    );
    assert!(
        dump("UPDATE dated SET d = @p WHERE true")
            .contains("set_value: Cast(Parameter(@p) [STRING]) [DATE]")
    );

    assert!(
        dump("SELECT d FROM dated WHERE d = @p")
            .contains("$equal(ColumnRef(dated.d#1) [DATE], Cast(Parameter(@p) [STRING]) [DATE])")
    );
    assert!(dump("SELECT DATE(@p)").contains("date(Parameter(@p) [STRING]) [DATE]"));

    assert!(
        dump("SELECT @p + 1").contains(
            "$add(Cast(Parameter(@p) [STRING]) [DATE], Literal(Int64(1)) [INT64]) [DATE]"
        ),
        "the service dry-runs `SELECT @s + 1` with `@s STRING` to an accepted statement whose \
         one output column has type DATE (2026-08-02)"
    );
    assert_eq!(
        err_with("SELECT @p + @p", &string_p)
            .message()
            .lines()
            .next(),
        Some("No matching signature for operator +"),
        "the service rejects this where it accepts `@p + 1` (dry run 2026-08-02), so the \
         coercion above is the INT64 operand's doing, not a blanket STRING->DATE"
    );

    let bool_p = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Bool)]));
    assert_eq!(
        err_with("INSERT INTO dated (d) VALUES (@p)", &bool_p).upstream_string(),
        "ERROR: Value has type BOOL which cannot be inserted into column d, which has type DATE \
         [at 1:31]"
    );
    assert_eq!(
        err_with("INSERT INTO measured (v) VALUES (@p)", &string_p).upstream_string(),
        "ERROR: Value has type STRING which cannot be inserted into column v, which has type \
         FLOAT64 [at 1:34]"
    );
}

#[test]
fn an_undeclared_named_parameter_is_not_found_at_the_at_sign() {
    let e = err("SELECT x FROM t WHERE x = @cutoff");
    assert_eq!(
        e.upstream_string(),
        "ERROR: Query parameter 'cutoff' not found [at 1:27]"
    );
    assert_eq!(e.analysis_kind(), Some(AnalysisKind::ParameterNotFound));
}

#[test]
fn a_positional_parameter_is_not_allowed_in_named_mode() {
    let e = err("SELECT x FROM t WHERE x = ?");
    assert_eq!(
        e.upstream_string(),
        "ERROR: Positional parameters are not supported [at 1:27]"
    );
    assert_eq!(e.analysis_kind(), Some(AnalysisKind::ParameterNotAllowed));

    let mixed = "SELECT x FROM t WHERE label = ? AND x = @p";
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert_eq!(
        err_with(mixed, &options).upstream_string(),
        "ERROR: Positional parameters are not supported [at 1:31]"
    );
}

#[test]
fn positional_mode_declares_by_index_and_reports_the_count_it_has() {
    let two = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::positional([Type::String, Type::Bool]));

    let none = AnalyzeOptions::default().with_query_parameters(QueryParameters::positional([]));
    let e = err_with("SELECT ?, ? FROM t", &none);
    assert_eq!(
        e.upstream_string(),
        "ERROR: Query parameter number 1 is not defined (0 provided) [at 1:8]"
    );
    assert_eq!(e.analysis_kind(), Some(AnalysisKind::ParameterNotFound));

    let e = err_with("SELECT ?, ?, ? FROM t", &two);
    assert_eq!(
        e.upstream_string(),
        "ERROR: Query parameter number 3 is not defined (2 provided) [at 1:14]"
    );
    assert_eq!(e.analysis_kind(), Some(AnalysisKind::ParameterNotFound));

    let e = err_with("SELECT x FROM t WHERE x = @p", &two);
    assert_eq!(
        e.upstream_string(),
        "ERROR: Named parameters are not supported [at 1:27]"
    );
    assert_eq!(e.analysis_kind(), Some(AnalysisKind::ParameterNotAllowed));
}

#[test]
fn parameter_mode_none_refuses_both_spellings_with_one_sentence() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::None);
    for sql in [
        "SELECT x FROM t WHERE x = @p",
        "SELECT x FROM t WHERE x = ?",
    ] {
        let e = err_with(sql, &options);
        assert_eq!(
            e.upstream_string(),
            "ERROR: Parameters are not supported [at 1:27]"
        );
        assert_eq!(e.analysis_kind(), Some(AnalysisKind::ParameterNotAllowed));
    }
}

#[test]
fn a_declared_parameter_resolves_to_the_type_its_declaration_gave_it() {
    let named = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("cutoff", Type::Int64),
        ("Label", Type::String),
    ]));
    assert_eq!(
        parameter_of("SELECT x FROM t WHERE x = @cutoff", &named),
        (r::ParameterBinding::Name("cutoff".to_owned()), Type::Int64)
    );

    assert_eq!(
        parameter_of("SELECT @LABEL", &named),
        (r::ParameterBinding::Name("label".to_owned()), Type::String)
    );

    assert_eq!(
        parameter_of("SELECT @ cutoff", &named),
        (r::ParameterBinding::Name("cutoff".to_owned()), Type::Int64)
    );

    let positional =
        AnalyzeOptions::default().with_query_parameters(QueryParameters::positional([Type::Bool]));
    assert_eq!(
        parameter_of("SELECT ?", &positional),
        (r::ParameterBinding::Position(1), Type::Bool)
    );
}

fn parameter_of(sql: &str, options: &AnalyzeOptions) -> (r::ParameterBinding, Type) {
    let statement = analyze_with(sql, &catalog(), options)
        .expect("a declared parameter resolves")
        .into_statement();
    let found: Vec<_> = statement
        .descendants()
        .filter_map(r::visit::Node::as_expr)
        .filter_map(|e| match e {
            r::Expr::Parameter { binding, ty, .. } => Some((binding.clone(), ty.clone())),
            _ => None,
        })
        .collect();
    match &found[..] {
        [one] => one.clone(),
        other => panic!("expected exactly one parameter in {sql:?}, found {other:?}"),
    }
}

#[test]
fn bound_parameter_values_preserve_resolved_parameter_nodes() {
    let value =
        r::Value::String("gcp-kms://projects/p/locations/l/keyRings/r/cryptoKeys/k".to_owned());
    let named = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("n", Type::String)]))
        .with_query_parameter_values([(r::ParameterBinding::Name("N".to_owned()), value.clone())]);
    assert_eq!(
        parameter_of("SELECT KEYS.REWRAP_KEYSET('x', @N, b'x')", &named),
        (r::ParameterBinding::Name("n".to_owned()), Type::String)
    );
    let positional = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::positional([Type::String]))
        .with_query_parameter_values([(r::ParameterBinding::Position(1), value)]);
    assert_eq!(
        parameter_of("SELECT KEYS.REWRAP_KEYSET('x', ?, b'x')", &positional),
        (r::ParameterBinding::Position(1), Type::String)
    );
}
