use super::{assert_well_formed, catalog};
use bigquerysql::analyze_with;
use bigquerysql::{
    AnalyzeOptions, NamedParameters, QueryParameters, Type, UndeclaredParameters, resolved as r,
};
use std::collections::BTreeMap;

fn undeclared_named() -> AnalyzeOptions {
    AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()))
}

fn analyzed(sql: &str, options: &AnalyzeOptions) -> bigquerysql::Analysis {
    let analysis = analyze_with(sql, &catalog(), options)
        .unwrap_or_else(|e| panic!("{sql}: {}", e.upstream_string()));
    assert_well_formed(sql, analysis.statement());
    analysis
}

fn refusal(sql: &str, options: &AnalyzeOptions) -> String {
    analyze_with(sql, &catalog(), options)
        .map(|analysis| analysis.into_statement().debug_string())
        .expect_err(sql)
        .upstream_string()
}

fn named_types(sql: &str, options: &AnalyzeOptions) -> BTreeMap<String, Type> {
    match analyzed(sql, options).undeclared_parameters() {
        Some(UndeclaredParameters::Named(types)) => types.clone(),
        other => panic!("{sql}: named mode reports named types, not {other:?}"),
    }
}

fn positional_types(sql: &str) -> Vec<Type> {
    let options =
        AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional);
    match analyzed(sql, &options).undeclared_parameters() {
        Some(UndeclaredParameters::Positional(types)) => types.clone(),
        other => panic!("{sql}: positional mode reports positional types, not {other:?}"),
    }
}

#[test]
fn a_statement_with_no_parameter_is_listed_as_an_empty_listing() {
    let options = undeclared_named();
    assert_eq!(
        analyzed("SELECT 1", &options)
            .undeclared_parameters()
            .expect("the mode is on, so the answer is an empty listing rather than none"),
        &UndeclaredParameters::Named(BTreeMap::new()),
    );
}

#[test]
fn every_inference_the_service_was_asked_for_lands_where_it_said() {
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
            named_types(sql, &options),
            BTreeMap::from([("p".to_string(), inferred)]),
            "the service accepted {sql} outright (dry runs 2026-08-04)",
        );
    }
}

#[test]
fn two_uses_that_assume_different_types_are_refused_where_the_second_one_lands() {
    let options = undeclared_named();
    for (sql, reply) in [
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
    ] {
        assert_eq!(
            refusal(sql, &options),
            reply,
            "dry run 2026-08-04; the pair reads (already assumed vs newly assumed) and the \
             position is the newly assuming occurrence",
        );
    }
    analyzed("SELECT @p + 1, @p + 2", &options);
}

#[test]
fn a_field_access_on_a_parameter_no_context_typed_names_the_parameter() {
    let options = undeclared_named();
    for (sql, reply) in [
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
    ] {
        assert_eq!(refusal(sql, &options), reply, "dry run, 2026-08-04");
    }
    assert_eq!(
        refusal(
            "SELECT ?.a",
            &AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional),
        ),
        "ERROR: Cannot access field a on parameter #1 whose type is unknown [at 1:10]",
        "a positional occurrence is spelled `#<position>`",
    );
}

#[test]
fn a_declared_name_wins_and_never_joins_the_listing() {
    let options = AnalyzeOptions::default().with_query_parameters(
        QueryParameters::undeclared_named([("declared", Type::String)]),
    );
    assert_eq!(
        named_types("SELECT @declared, @other", &options),
        BTreeMap::from([("other".to_string(), Type::Int64)]),
        "a declared parameter never joins the undeclared listing",
    );
}

#[test]
fn the_positional_mode_numbers_what_it_infers_and_declares_nothing() {
    assert_eq!(positional_types("SELECT ?"), vec![Type::Int64]);
    assert_eq!(
        positional_types("SELECT CONCAT(?, ?)"),
        vec![Type::String, Type::String],
        "`concat.test`'s undeclared positional case",
    );
    assert_eq!(
        positional_types("SELECT x FROM t WHERE label = ? AND x = ?"),
        vec![Type::String, Type::Int64],
    );
    assert_eq!(
        positional_types("SELECT ? = 'a', ? = 'a'"),
        vec![Type::String, Type::String],
        "each occurrence is its own position, so a positional listing never disagrees with \
         itself the way a named one can",
    );
}

#[test]
fn a_positional_listing_names_the_positions_it_saw_rather_than_indexing_by_them() {
    let sql = "SELECT ?; SELECT ?;";
    let script = bigquerysql::parse_script(sql).expect(sql);
    let options =
        AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional);
    let types: Vec<Vec<Type>> = script
        .statements
        .statements
        .iter()
        .map(|statement| {
            let analysis = bigquerysql::analyze_statement(
                bigquerysql::ParsedIn::new(statement, sql),
                &catalog(),
                &options,
            )
            .unwrap_or_else(|e| panic!("{sql}: {}", e.upstream_string()));
            match analysis.undeclared_parameters() {
                Some(UndeclaredParameters::Positional(types)) => types.clone(),
                other => panic!("{sql}: positional mode reports positional types, not {other:?}"),
            }
        })
        .collect();
    assert_eq!(
        types,
        vec![vec![Type::Int64], vec![Type::Int64]],
        "the second statement's only parameter is position 2, and each listing is what that \
         one analysis saw rather than an indexing by position",
    );
}

#[test]
fn every_mode_refuses_the_spelling_it_is_not_in() {
    let cases: [(QueryParameters, &str, &str); 6] = [
        (
            QueryParameters::UndeclaredNamed(NamedParameters::default()),
            "SELECT ?",
            "ERROR: Positional parameters are not supported [at 1:8]",
        ),
        (
            QueryParameters::UndeclaredPositional,
            "SELECT @p",
            "ERROR: Named parameters are not supported [at 1:8]",
        ),
        (
            QueryParameters::Named(NamedParameters::default()),
            "SELECT @p",
            "ERROR: Query parameter 'p' not found [at 1:8]",
        ),
        (
            QueryParameters::positional([]),
            "SELECT ?",
            "ERROR: Query parameter number 1 is not defined (0 provided) [at 1:8]",
        ),
        (
            QueryParameters::None,
            "SELECT @p",
            "ERROR: Parameters are not supported [at 1:8]",
        ),
        (
            QueryParameters::None,
            "SELECT ?",
            "ERROR: Parameters are not supported [at 1:8]",
        ),
    ];
    for (parameters, sql, reply) in cases {
        let allows_undeclared = parameters.allows_undeclared();
        let options = AnalyzeOptions::default().with_query_parameters(parameters);
        assert_eq!(refusal(sql, &options), reply, "{sql}");
        assert_eq!(
            allows_undeclared,
            options.query_parameters().allows_undeclared(),
        );
    }
    for parameters in [
        QueryParameters::Named(NamedParameters::default()),
        QueryParameters::positional([Type::Int64]),
        QueryParameters::None,
    ] {
        let options = AnalyzeOptions::default().with_query_parameters(parameters);
        assert!(
            analyzed("SELECT 1", &options)
                .undeclared_parameters()
                .is_none(),
            "a mode that infers nothing reports no listing, not an empty one",
        );
    }
}

#[test]
fn an_untyped_parameter_is_spelled_by_its_placeholder_type_in_a_rejection() {
    let options = undeclared_named();
    assert_eq!(
        refusal("SELECT * FROM UNNEST(@p)", &options),
        "ERROR: Values referenced in UNNEST must be arrays. UNNEST contains expression of \
         type INT64 [at 1:22]",
        "dry run, 2026-08-04: an untyped parameter is named by its placeholder type where an \
         untyped NULL is named `NULL`",
    );
    assert_eq!(
        refusal("SELECT @p[OFFSET(0)]", &options),
        "ERROR: Subscript access using [OFFSET()] is not supported on values of type \
         INT64 [at 1:10]",
        "dry run, 2026-08-04",
    );
    assert_eq!(
        refusal("SELECT MOD(@p, 'x')", &options),
        "ERROR: No matching signature for function MOD\n  Argument types: INT64, STRING\n  \
         Signature: MOD(INT64, INT64)\n    Argument 2: Unable to coerce type STRING to \
         expected type INT64\n  Signature: MOD(NUMERIC, NUMERIC)\n    Argument 2: Unable \
         to coerce type STRING to expected type NUMERIC\n  Signature: MOD(BIGNUMERIC, \
         BIGNUMERIC)\n    Argument 2: Unable to coerce type STRING to expected type \
         BIGNUMERIC [at 1:8]",
        "dry run, 2026-08-04: the untyped parameter is spelled INT64",
    );
}

#[test]
fn a_conflict_a_placeholder_slot_never_resolved_is_reported_at_the_default_sweep() {
    let options = undeclared_named();
    assert_eq!(
        refusal("SELECT @p << 1, CONCAT(@p, 'x')", &options),
        "ERROR: Undeclared parameter 'p' is used assuming different types \
         (STRING vs INT64) [at 1:8]",
        "dry run, 2026-08-04: the shift's occurrence is recorded only by the default sweep, \
         so the conflict is reported there and not at the CONCAT",
    );
}

#[test]
fn the_crates_own_dump_tells_the_three_parameter_shapes_apart() {
    let options = undeclared_named();
    let dump = |sql: &str| analyzed(sql, &options).into_statement().debug_string();
    assert!(
        dump("SELECT @p").contains("Parameter(@p untyped 7-9) [INT64]"),
        "{}",
        dump("SELECT @p")
    );
    assert!(
        dump("SELECT CONCAT(@p, 'x')").contains("Parameter(@p inferred 14-16) [STRING]"),
        "{}",
        dump("SELECT CONCAT(@p, 'x')"),
    );
    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert!(
        analyzed("SELECT @p", &declared)
            .into_statement()
            .debug_string()
            .contains("Parameter(@p) [INT64]"),
        "two parameter nodes that are not equal must not dump alike",
    );
}

#[test]
fn the_resolved_declaration_is_readable_and_carries_the_span() {
    let options = undeclared_named();
    use bigquerysql::resolved::visit::{Node, Visitable};
    let statement = analyzed("SELECT CONCAT(@p, 'x')", &options).into_statement();
    let seen: Vec<r::ParameterDeclaration> = statement
        .descendants()
        .filter_map(|node| match node {
            Node::Expr(r::Expr::Parameter { declaration, .. }) => Some(*declaration),
            _ => None,
        })
        .collect();
    assert_eq!(
        seen,
        vec![r::ParameterDeclaration::UndeclaredInferred(
            bigquerysql::Span::new(14, 16)
        )],
    );
    assert_eq!(seen[0].span(), Some(bigquerysql::Span::new(14, 16)));
    assert!(!seen[0].is_untyped());
}
