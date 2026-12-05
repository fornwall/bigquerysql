use super::assert_well_formed;
use bigquerysql as fe;
use bigquerysql::{
    AnalyzeOptions, Column, NamedParameters, QueryParameters, SimpleCatalog, SimpleTable, Type,
};
use bigquerysql_compliance::reference::dump::upstream_debug_string;

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
        "t",
        vec![
            Column::new("x", Type::Int64),
            Column::new("label", Type::String),
        ],
    ))
}

fn undeclared_named() -> AnalyzeOptions {
    AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::UndeclaredNamed(NamedParameters::default()))
}

fn tree(sql: &str, options: &AnalyzeOptions) -> String {
    let statement = fe::analyze_with(sql, &catalog(), options)
        .unwrap_or_else(|e| panic!("{sql}: {}", e.upstream_string()))
        .into_statement();
    assert_well_formed(sql, &statement);
    upstream_debug_string(&statement)
}

#[test]
fn an_untyped_parameter_carries_its_parse_location_and_its_untyped_marker() {
    let options = undeclared_named();
    assert_eq!(
        tree("SELECT @p", &options),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [INT64]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 := Parameter(parse_location=7-9, type=INT64, name=\"p\", is_untyped=TRUE)
    +-input_scan=
      +-SingleRowScan
",
        "`undeclared_parameters.test:3-16` records exactly this, down to the parse \
         location the resolver keys the parameter by",
    );
}

#[test]
fn an_inferred_parameter_is_retyped_in_place_rather_than_wrapped_in_a_cast() {
    let options = undeclared_named();
    assert_eq!(
        tree("SELECT @p < \"bar\"", &options),
        "\
QueryStmt
+-output_column_list=
| +-$query.$col1#1 AS `$col1` [BOOL]
+-query=
  +-ProjectScan
    +-column_list=[$query.$col1#1]
    +-expr_list=
    | +-$col1#1 :=
    |   +-FunctionCall(GoogleSQL:$less(STRING, STRING) -> BOOL)
    |     +-Parameter(parse_location=7-9, type=STRING, name=\"p\")
    |     +-Literal(type=STRING, value=\"bar\")
    +-input_scan=
      +-SingleRowScan
",
        "`undeclared_parameters.test:19-36`: the coercion assigns the type to the \
         parameter node instead of casting it, so no Cast node appears",
    );
    assert!(
        tree("SELECT CAST(@p AS DATE)", &options)
            .contains("Parameter(parse_location=12-14, type=DATE, name=\"p\")"),
        "an explicit CAST assigns the target type the same way and disappears",
    );
    assert!(
        tree("SELECT @p < 1", &options)
            .contains("Parameter(parse_location=7-9, type=INT64, name=\"p\", is_untyped=TRUE)"),
        "an INT64 slot needs no coercion, so the node keeps the placeholder it was born \
         with even though the inferred type is INT64 either way \
         (`undeclared_parameters.test:38-55`)",
    );
}

#[test]
fn a_declared_name_renders_without_a_parse_location_or_an_untyped_marker() {
    let options = AnalyzeOptions::default().with_query_parameters(
        QueryParameters::undeclared_named([("declared", Type::String)]),
    );
    let dump = tree("SELECT @declared, @other", &options);
    assert!(
        dump.contains("Parameter(type=STRING, name=\"declared\")"),
        "a declared name resolves as it always did, with no parse location and no \
         untyped marker: {dump}",
    );
    assert!(
        dump.contains(
            "Parameter(parse_location=18-24, type=INT64, name=\"other\", is_untyped=TRUE)"
        ),
        "{dump}",
    );
}

#[test]
fn a_positional_parameter_is_rendered_by_its_position() {
    assert!(
        tree(
            "SELECT ?",
            &AnalyzeOptions::default().with_query_parameters(QueryParameters::UndeclaredPositional)
        )
        .contains("Parameter(parse_location=7-8, type=INT64, position=1, is_untyped=TRUE)"),
    );
}

#[test]
fn a_slot_that_already_holds_the_placeholder_type_leaves_the_parameter_untyped() {
    let options = undeclared_named();
    for (sql, at) in [("SELECT @p << 1", "7-9"), ("SELECT 1 << @p", "12-14")] {
        assert!(
            tree(sql, &options).contains(&format!(
                "Parameter(parse_location={at}, type=INT64, name=\"p\", is_untyped=TRUE)"
            )),
            "the service answers `Cannot access field x on parameter p whose type is \
             unknown` for `{sql}, @p.x` (dry run 2026-08-04), so the INT64 slot assigned \
             nothing: {}",
            tree(sql, &options),
        );
    }
}
