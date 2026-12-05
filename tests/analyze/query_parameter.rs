use super::{
    ACCEPTED_OUTRIGHT, assert_replies_with, assert_well_formed, catalog, err_with, resolved_with,
};
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, Error, NamedParameters, QueryParameters, Span, Type,
    UndeclaredParameters, analyze_with, resolved as r,
};
use std::collections::BTreeMap;

fn with_parameters(parameters: QueryParameters) -> AnalyzeOptions {
    AnalyzeOptions::default().with_query_parameters(parameters)
}

fn undeclared_named() -> AnalyzeOptions {
    with_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()))
}

#[track_caller]
fn listing(sql: &str, options: &AnalyzeOptions) -> Option<UndeclaredParameters> {
    let analysis = analyze_with(sql, &catalog(), options)
        .unwrap_or_else(|e| panic!("`{sql}`: {}", e.upstream_string()));
    assert_well_formed(sql, analysis.statement());
    analysis.undeclared_parameters().cloned()
}

#[track_caller]
fn parameter_of(sql: &str, options: &AnalyzeOptions) -> (r::ParameterBinding, Type) {
    let statement = analyze_with(sql, &catalog(), options)
        .expect("a declared parameter resolves")
        .into_statement();
    let found: Vec<_> = statement
        .descendants()
        .filter_map(Node::as_expr)
        .filter_map(|e| match e {
            r::Expr::Parameter { binding, ty, .. } => Some((binding.clone(), ty.clone())),
            _ => None,
        })
        .collect();
    match &found[..] {
        [one] => one.clone(),
        other => panic!("expected exactly one parameter in `{sql}`, found {other:?}"),
    }
}

#[test]
fn a_string_parameter_casts_into_a_temporal_slot() {
    let string_p = with_parameters(QueryParameters::named([("p", Type::String)]));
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
    for (sql, cast) in [
        (
            "UPDATE dated SET d = @p WHERE true",
            "set_value: Cast(Parameter(@p) [STRING]) [DATE]",
        ),
        (
            "SELECT d FROM dated WHERE d = @p",
            "$equal(ColumnRef(dated.d#1) [DATE], Cast(Parameter(@p) [STRING]) [DATE])",
        ),
        ("SELECT DATE(@p)", "date(Parameter(@p) [STRING]) [DATE]"),
        (
            "SELECT @p + 1",
            "$add(Cast(Parameter(@p) [STRING]) [DATE], Literal(Int64(1)) [INT64]) [DATE]",
        ),
    ] {
        let got = dump(sql);
        assert!(got.contains(cast), "for `{sql}`:\n{got}");
    }
    // The INT64 operand, not a blanket STRING-to-DATE rule, picks `DATE + INT64` above.
    assert_eq!(
        err_with("SELECT @p + @p", &string_p)
            .message()
            .lines()
            .next(),
        Some("No matching signature for operator +"),
    );

    assert_replies_with(
        &catalog(),
        &with_parameters(QueryParameters::named([("p", Type::Bool)])),
        &[(
            "INSERT INTO dated (d) VALUES (@p)",
            "ERROR: Value has type BOOL which cannot be inserted into column d, which has type \
             DATE [at 1:31]",
        )],
        Error::upstream_string,
    );
    assert_replies_with(
        &catalog(),
        &string_p,
        &[(
            "INSERT INTO measured (v) VALUES (@p)",
            "ERROR: Value has type STRING which cannot be inserted into column v, which has type \
             FLOAT64 [at 1:34]",
        )],
        Error::upstream_string,
    );
}

#[test]
fn each_parameter_mode_refuses_what_it_cannot_bind() {
    use AnalysisKind::{ParameterNotAllowed, ParameterNotFound};
    for (parameters, sql, reply, kind) in [
        (
            QueryParameters::default(),
            "SELECT x FROM t WHERE x = @cutoff",
            "ERROR: Query parameter 'cutoff' not found [at 1:27]",
            ParameterNotFound,
        ),
        (
            QueryParameters::default(),
            "SELECT x FROM t WHERE x = ?",
            "ERROR: Positional parameters are not supported [at 1:27]",
            ParameterNotAllowed,
        ),
        (
            QueryParameters::named([("p", Type::Int64)]),
            "SELECT x FROM t WHERE label = ? AND x = @p",
            "ERROR: Positional parameters are not supported [at 1:31]",
            ParameterNotAllowed,
        ),
        (
            QueryParameters::positional([]),
            "SELECT ?, ? FROM t",
            "ERROR: Query parameter number 1 is not defined (0 provided) [at 1:8]",
            ParameterNotFound,
        ),
        (
            QueryParameters::positional([Type::String, Type::Bool]),
            "SELECT ?, ?, ? FROM t",
            "ERROR: Query parameter number 3 is not defined (2 provided) [at 1:14]",
            ParameterNotFound,
        ),
        (
            QueryParameters::positional([Type::String, Type::Bool]),
            "SELECT x FROM t WHERE x = @p",
            "ERROR: Named parameters are not supported [at 1:27]",
            ParameterNotAllowed,
        ),
        (
            QueryParameters::None,
            "SELECT x FROM t WHERE x = @p",
            "ERROR: Parameters are not supported [at 1:27]",
            ParameterNotAllowed,
        ),
        (
            QueryParameters::None,
            "SELECT x FROM t WHERE x = ?",
            "ERROR: Parameters are not supported [at 1:27]",
            ParameterNotAllowed,
        ),
        (
            QueryParameters::UndeclaredNamed(NamedParameters::default()),
            "SELECT ?",
            "ERROR: Positional parameters are not supported [at 1:8]",
            ParameterNotAllowed,
        ),
        (
            QueryParameters::UndeclaredPositional,
            "SELECT @p",
            "ERROR: Named parameters are not supported [at 1:8]",
            ParameterNotAllowed,
        ),
    ] {
        let options = with_parameters(parameters);
        let error = err_with(sql, &options);
        assert_eq!(error.upstream_string(), reply, "for `{sql}`");
        assert_eq!(error.analysis_kind(), Some(kind), "for `{sql}`");
    }
}

#[test]
fn a_declared_parameter_resolves_to_its_declared_type() {
    let named = with_parameters(QueryParameters::named([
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
    assert_eq!(
        parameter_of(
            "SELECT ?",
            &with_parameters(QueryParameters::positional([Type::Bool]))
        ),
        (r::ParameterBinding::Position(1), Type::Bool)
    );
}

#[test]
fn bound_parameter_values_keep_their_parameter_nodes() {
    let value =
        r::Value::String("gcp-kms://projects/p/locations/l/keyRings/r/cryptoKeys/k".to_owned());
    let named = with_parameters(QueryParameters::named([("n", Type::String)]))
        .with_query_parameter_values([(r::ParameterBinding::Name("N".to_owned()), value.clone())]);
    assert_eq!(
        parameter_of("SELECT KEYS.REWRAP_KEYSET('x', @N, b'x')", &named),
        (r::ParameterBinding::Name("n".to_owned()), Type::String)
    );
    let positional = with_parameters(QueryParameters::positional([Type::String]))
        .with_query_parameter_values([(r::ParameterBinding::Position(1), value)]);
    assert_eq!(
        parameter_of("SELECT KEYS.REWRAP_KEYSET('x', ?, b'x')", &positional),
        (r::ParameterBinding::Position(1), Type::String)
    );
}

#[test]
fn only_undeclared_modes_report_a_listing() {
    assert_eq!(
        listing("SELECT 1", &undeclared_named()),
        Some(UndeclaredParameters::Named(BTreeMap::new())),
    );
    for parameters in [
        QueryParameters::Named(NamedParameters::default()),
        QueryParameters::positional([Type::Int64]),
        QueryParameters::None,
    ] {
        assert_eq!(listing("SELECT 1", &with_parameters(parameters)), None);
    }
}

#[test]
fn an_undeclared_parameter_takes_the_type_its_use_implies() {
    let options = undeclared_named();
    for (sql, inferred) in [
        ("SELECT CONCAT(@p, 'x')", Type::String),
        ("SELECT @p < 'bar'", Type::String),
        ("SELECT CAST(@p AS INT64)", Type::Int64),
        ("SELECT @p + 1.0", Type::Float64),
        ("SELECT @p = b'a'", Type::Bytes),
        ("SELECT 'a' LIKE @p", Type::String),
        ("SELECT NOT @p", Type::Bool),
        ("SELECT x FROM t WHERE @p", Type::Bool),
        ("SELECT COUNT(*) FROM t HAVING @p", Type::Bool),
        ("SELECT TIMESTAMP(@p)", Type::String),
        ("SELECT @p IN ('a', 'b')", Type::String),
        ("SELECT [@p, 'a']", Type::String),
        ("SELECT COALESCE(@p, 'a')", Type::String),
        (
            "SELECT 'foo' IN UNNEST(@p)",
            Type::Array(Type::String.into()),
        ),
        ("SELECT ARRAY_LENGTH(@p)", Type::Array(Type::Int64.into())),
        ("SELECT @p", Type::Int64),
        ("SELECT @p + 1", Type::Int64),
        ("SELECT @p IS NULL", Type::Int64),
        ("SELECT -@p", Type::Int64),
        ("SELECT INTERVAL @p DAY", Type::Int64),
        ("SELECT STRUCT(@p AS f)", Type::Int64),
        ("SELECT [@p]", Type::Int64),
        ("SELECT FORMAT('%d', @p)", Type::Int64),
    ] {
        assert_eq!(
            listing(sql, &options),
            Some(UndeclaredParameters::Named(BTreeMap::from([(
                "p".to_string(),
                inferred
            )]))),
            "for `{sql}`",
        );
    }
    let declared = with_parameters(QueryParameters::undeclared_named([(
        "declared",
        Type::String,
    )]));
    assert_eq!(
        listing("SELECT @declared, @other", &declared),
        Some(UndeclaredParameters::Named(BTreeMap::from([(
            "other".to_string(),
            Type::Int64
        )]))),
    );
}

#[test]
fn conflicting_assumptions_are_refused_at_the_newly_assuming_use() {
    // The pair reads (already assumed vs newly assumed).
    assert_replies_with(
        &catalog(),
        &undeclared_named(),
        &[
            (
                "SELECT @pArAm < 1 AND @PaRaM > \"foo\"",
                "ERROR: Undeclared parameter 'param' is used assuming different types \
                 (STRING vs INT64) [at 1:8]",
            ),
            (
                "SELECT @pArAm < \"foo\" AND @PaRaM > 1",
                "ERROR: Undeclared parameter 'param' is used assuming different types \
                 (STRING vs INT64) [at 1:27]",
            ),
            (
                "SELECT CAST(@p AS INT64), CONCAT(@p, 'x')",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (INT64 vs STRING) [at 1:34]",
            ),
            (
                "SELECT CONCAT(@p, 'x'), @p, @p + 1",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (STRING vs INT64) [at 1:25]",
            ),
            (
                "SELECT @p + 1, @p, CONCAT(@p, 'x')",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (STRING vs INT64) [at 1:8]",
            ),
            (
                "SELECT ARRAY_LENGTH(@p), @p + 1",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (ARRAY<INT64> vs INT64) [at 1:26]",
            ),
            (
                "SELECT x FROM t WHERE @p AND CONCAT(@p, 'x') = 'y'",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (STRING vs BOOL) [at 1:23]",
            ),
            (
                "SELECT x FROM t WHERE @p AND @p + 1 = 2",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (BOOL vs INT64) [at 1:30]",
            ),
            // Only the default sweep types a shift's operand, so the conflict is reported there.
            (
                "SELECT @p << 1, CONCAT(@p, 'x')",
                "ERROR: Undeclared parameter 'p' is used assuming different types \
                 (STRING vs INT64) [at 1:8]",
            ),
            ("SELECT @p + 1, @p + 2", ACCEPTED_OUTRIGHT),
        ],
        Error::upstream_string,
    );
}

#[test]
fn an_untyped_parameter_is_named_in_rejections() {
    assert_replies_with(
        &catalog(),
        &undeclared_named(),
        &[
            (
                "SELECT @p.x",
                "ERROR: Cannot access field x on parameter p whose type is unknown [at 1:11]",
            ),
            (
                "SELECT @p.x.y",
                "ERROR: Cannot access field x on parameter p whose type is unknown [at 1:11]",
            ),
            (
                "SELECT CAST(@p AS INT64), @p.x",
                "ERROR: Cannot access field x on parameter p whose type is unknown [at 1:30]",
            ),
            // Elsewhere the untyped parameter is spelled by its placeholder type.
            (
                "SELECT * FROM UNNEST(@p)",
                "ERROR: Values referenced in UNNEST must be arrays. UNNEST contains expression of \
                 type INT64 [at 1:22]",
            ),
            (
                "SELECT @p[OFFSET(0)]",
                "ERROR: Subscript access using [OFFSET()] is not supported on values of type \
                 INT64 [at 1:10]",
            ),
            (
                "SELECT MOD(@p, 'x')",
                "ERROR: No matching signature for function MOD\n  Argument types: INT64, STRING\n  \
                 Signature: MOD(INT64, INT64)\n    Argument 2: Unable to coerce type STRING to \
                 expected type INT64\n  Signature: MOD(NUMERIC, NUMERIC)\n    Argument 2: Unable \
                 to coerce type STRING to expected type NUMERIC\n  Signature: MOD(BIGNUMERIC, \
                 BIGNUMERIC)\n    Argument 2: Unable to coerce type STRING to expected type \
                 BIGNUMERIC [at 1:8]",
            ),
        ],
        Error::upstream_string,
    );
    assert_replies_with(
        &catalog(),
        &with_parameters(QueryParameters::UndeclaredPositional),
        &[(
            "SELECT ?.a",
            "ERROR: Cannot access field a on parameter #1 whose type is unknown [at 1:10]",
        )],
        Error::upstream_string,
    );
}

#[test]
fn the_positional_mode_lists_each_occurrence_in_order() {
    let options = with_parameters(QueryParameters::UndeclaredPositional);
    for (sql, types) in [
        ("SELECT ?", vec![Type::Int64]),
        ("SELECT CONCAT(?, ?)", vec![Type::String, Type::String]),
        (
            "SELECT x FROM t WHERE label = ? AND x = ?",
            vec![Type::String, Type::Int64],
        ),
        ("SELECT ? = 'a', ? = 'a'", vec![Type::String, Type::String]),
    ] {
        assert_eq!(
            listing(sql, &options),
            Some(UndeclaredParameters::Positional(types)),
            "for `{sql}`"
        );
    }

    // Each statement of a script lists what its own analysis saw, not positions it lacks.
    let sql = "SELECT ?; SELECT ?;";
    let script = bigquerysql::parse_script(sql).expect(sql);
    let listings: Vec<_> = script
        .statements
        .statements
        .iter()
        .map(|statement| {
            bigquerysql::analyze_parsed(
                bigquerysql::ParsedIn::new(statement, sql),
                &catalog(),
                &options,
            )
            .unwrap_or_else(|e| panic!("`{sql}`: {}", e.upstream_string()))
            .undeclared_parameters()
            .cloned()
        })
        .collect();
    let int64 = Some(UndeclaredParameters::Positional(vec![Type::Int64]));
    assert_eq!(listings, vec![int64.clone(), int64]);
}

#[test]
fn the_dump_tells_the_three_parameter_declarations_apart() {
    let undeclared = undeclared_named();
    let declared = with_parameters(QueryParameters::named([("p", Type::Int64)]));
    for (sql, options, parameter) in [
        (
            "SELECT @p",
            &undeclared,
            "Parameter(@p untyped 7-9) [INT64]",
        ),
        (
            "SELECT CONCAT(@p, 'x')",
            &undeclared,
            "Parameter(@p inferred 14-16) [STRING]",
        ),
        ("SELECT @p", &declared, "Parameter(@p) [INT64]"),
    ] {
        let dump = resolved_with(sql, options);
        assert!(dump.contains(parameter), "for `{sql}`:\n{dump}");
    }
}

#[test]
fn an_inferred_declaration_carries_its_span() {
    let statement = analyze_with("SELECT CONCAT(@p, 'x')", &catalog(), &undeclared_named())
        .expect("resolves")
        .into_statement();
    let seen: Vec<r::ParameterDeclaration> = statement
        .descendants()
        .filter_map(|node| match node {
            Node::Expr(r::Expr::Parameter { declaration, .. }) => Some(*declaration),
            _ => None,
        })
        .collect();
    assert_eq!(
        seen,
        vec![r::ParameterDeclaration::UndeclaredInferred(Span::new(
            14, 16
        ))],
    );
    assert_eq!(seen[0].span(), Some(Span::new(14, 16)));
    assert!(!seen[0].is_untyped());
}
