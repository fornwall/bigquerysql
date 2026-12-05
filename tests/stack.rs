use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::process::Command;

use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{
    Analysis, AnalysisKind, AnalyzeOptions, Column, Error, ExpressionContext, ParsedIn,
    SimpleCatalog, SimpleTable, Type, analyze, analyze_expression, analyze_parsed,
    analyze_statements, analyze_type, catalog::SimplePropertyGraph, parse, parse_expression,
    parse_type, resolved,
};

#[path = "support/nestings.rs"]
mod nestings;
#[path = "support/sink.rs"]
mod sink;
use sink::Sink;

const STACK_SIZE: usize = bigquerysql::REQUIRED_STACK_SIZE;
const _: () = assert!(STACK_SIZE <= 2 * 1024 * 1024);
const CHILD_SUITE: &str = "BIGQUERYSQL_STACK_TEST_SUITE";

fn stack_size(suite: &str) -> usize {
    match suite {
        "call_arguments" => 1536 * 1024,
        "graph_array" => 1792 * 1024,
        "right_operands" => 1280 * 1024,
        _ => STACK_SIZE,
    }
}

fn debug_to_sink(value: &impl std::fmt::Debug) {
    let mut sink = Sink(0);
    write!(sink, "{value:?}").unwrap();
    assert!(std::hint::black_box(sink.0) > 0);
}

fn run_child(suite: &str) {
    let stack_size = stack_size(suite);
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "stack_child", "--nocapture"])
        .env(CHILD_SUITE, suite)
        .output()
        .expect("the isolated stack test starts");
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .contains(&format!("stack-suite-complete:{suite}\n")),
        "{suite} failed on a {stack_size}-byte stack: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn parser_boundaries_and_tree_lifecycle_fit_two_mib() {
    run_child("parser");
}

#[test]
fn analysis_boundaries_and_tree_lifecycle_fit_two_mib() {
    run_child("analyzer");
}

#[test]
fn call_arguments_and_tree_lifecycle_fit_one_and_a_half_mib() {
    run_child("call_arguments");
}

#[test]
fn graph_array_analysis_and_tree_lifecycle_fit_one_and_three_quarters_mib() {
    run_child("graph_array");
}

#[test]
fn right_operands_and_tree_lifecycle_fit_one_and_a_quarter_mib() {
    run_child("right_operands");
}

#[test]
fn predicate_boundaries_and_deepest_errors_fit_two_mib() {
    run_child("predicates");
}

#[test]
fn stack_child() {
    let Ok(suite) = std::env::var(CHILD_SUITE) else {
        return;
    };
    let thread_suite = suite.clone();
    std::thread::Builder::new()
        .stack_size(stack_size(&suite))
        .spawn(move || match thread_suite.as_str() {
            "parser" => parser_lifecycle(nestings::NESTINGS.iter()),
            "call_arguments" => {
                let nesting = nestings::NESTINGS
                    .iter()
                    .find(|nesting| nesting.name == "call_arguments")
                    .expect("the reduced-stack case is in the shared boundary corpus");
                parser_lifecycle(std::iter::once(nesting));
            }
            "analyzer" => analyzer_lifecycle(),
            "graph_array" => graph_array_lifecycle(),
            "right_operands" => right_operand_lifecycle(),
            "predicates" => predicate_lifecycle(),
            _ => panic!("unknown stack suite: {thread_suite}"),
        })
        .unwrap()
        .join()
        .unwrap();
    println!("stack-suite-complete:{suite}");
}

fn hash(value: &impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

fn parser_lifecycle(nestings: impl Iterator<Item = &'static nestings::Nesting>) {
    use nestings::Parsed;

    for nesting in nestings {
        eprintln!(
            "{} at {} levels ({})",
            nesting.name, nesting.depth, nesting.guard
        );
        let sql = (nesting.nest)(nesting.depth);
        let tree = nesting
            .root
            .parse(&sql)
            .unwrap_or_else(|error| panic!("{} lost its baseline boundary: {error}", nesting.name));
        let copy = tree.clone();
        assert_eq!(tree, copy);
        assert_eq!(hash(&tree), hash(&copy));
        debug_to_sink(&tree);
        let dump = match &tree {
            Parsed::Statement(node) => node.debug_string(&sql),
            Parsed::Expression(node) => node.debug_string(&sql),
            Parsed::Script(node) => node.debug_string(&sql),
            Parsed::Type(node) => node.debug_string(&sql),
        };
        assert!(!dump.is_empty());
        drop(copy);
        drop(tree);
        let deeper = (nesting.nest)(nesting.depth + 1);
        let error = nesting.root.parse(&deeper).unwrap_err();
        assert!(
            matches!(error, Error::Parse { .. })
                && error
                    .message()
                    .contains("input nests deeper than 128 levels"),
            "{} no longer reaches its logical guard: {error}",
            nesting.name,
        );
        let malformed = format!("{sql} )");
        let error = nesting.root.parse(&malformed).unwrap_err();
        assert!(
            matches!(error, Error::Parse { .. })
                && !error.message().contains("input nests deeper than"),
            "{} must finish parsing its accepted depth before rejecting the extra ')': {error}",
            nesting.name,
        );
        assert!(!error.caret_string(&malformed).is_empty());
    }
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
}

fn consume_analysis(analysis: Analysis) {
    assert!(resolved::validate::validate(analysis.statement()).is_empty());
    let copy = analysis.clone();
    assert_eq!(copy, analysis);
    debug_to_sink(&analysis);
    assert!(!analysis.statement().debug_string().is_empty());
    drop(copy);
    drop(analysis);
}

fn nested(inner: &str, prefix: &str, suffix: &str, depth: usize) -> String {
    format!("{}{}{}", prefix.repeat(depth), inner, suffix.repeat(depth))
}

fn analyze_nesting(nesting: &nestings::Nesting, depth: usize, marker: &str, leaf: &str) {
    let sql = (nesting.nest)(depth);
    let catalog = catalog();
    let parsed = parse(&sql).unwrap();
    consume_analysis(
        analyze_parsed(
            ParsedIn::new(&parsed, &sql),
            &catalog,
            &AnalyzeOptions::default(),
        )
        .unwrap(),
    );
    consume_analysis(analyze(&sql, &catalog).unwrap());

    assert_eq!(sql.matches(marker).count(), 1, "{}: {marker}", nesting.name);
    let start = sql.find(marker).unwrap() + marker.find(leaf).unwrap();
    let range = start..start + leaf.len();
    let mut invalid = sql.clone();
    invalid.replace_range(range.clone(), ",");
    let error = parse(&invalid).unwrap_err();
    assert!(
        matches!(error, Error::Parse { .. }),
        "{}: {error}",
        nesting.name
    );
    assert!(!error.message().contains("input nests deeper than"));
    assert!(!error.caret_string(&invalid).is_empty());

    let mut invalid = sql;
    invalid.replace_range(range, "missing_column");
    let error = analyze(&invalid, &catalog).unwrap_err();
    assert_eq!(
        error.analysis_kind(),
        Some(AnalysisKind::NameNotFound),
        "{}: {error}",
        nesting.name
    );
    assert!(
        error
            .message()
            .contains("Unrecognized name: missing_column")
    );
    assert!(!error.caret_string(&invalid).is_empty());
}

fn right_operand_lifecycle() {
    for nesting in nestings::NESTINGS
        .iter()
        .filter(|n| n.name.starts_with("right_"))
    {
        parser_lifecycle(std::iter::once(nesting));
        let (marker, leaf) = match nesting.name {
            "right_concat" => ("'x')", "'x'"),
            "right_and" | "right_or" => ("true)", "true"),
            "right_add" | "right_shift" => ("1)", "1"),
            _ => unreachable!("the right-operand corpus supplies a deepest leaf"),
        };
        analyze_nesting(nesting, nesting.depth, marker, leaf);
    }
}

fn predicate_lifecycle() {
    for (name, marker, leaf) in [
        ("between_low", "(TRUE)", "TRUE"),
        ("between_high", "(TRUE)", "TRUE"),
        ("not_between_low", "(TRUE)", "TRUE"),
        ("in_list", "TRUE)", "TRUE"),
        ("not_in_list", "TRUE)", "TRUE"),
        ("in_subquery", "TRUE)", "TRUE"),
        ("in_unnest", "TRUE]", "TRUE"),
        ("in_graph", "TRUE AS c", "TRUE"),
        ("like_operand", "TRUE", "TRUE"),
        ("quantified_like", "'x')", "'x'"),
        ("is_distinct_from", "(TRUE)", "TRUE"),
        ("mixed_hint_subquery", "SELECT 1", "1"),
    ] {
        let nesting = nestings::NESTINGS.iter().find(|n| n.name == name).unwrap();
        let depth = if name == "in_graph" {
            54
        } else {
            nesting.depth
        };
        eprintln!("analyze {name} at {depth} levels");
        analyze_nesting(nesting, depth, marker, leaf);
    }
}

fn graph_array_lifecycle() {
    let nesting = nestings::NESTINGS
        .iter()
        .find(|nesting| nesting.name == "resolved_graph_array")
        .unwrap();
    parser_lifecycle(std::iter::once(nesting));
    let sql = (nesting.nest)(nesting.depth);
    let catalog = catalog();
    let tree = parse(&sql).unwrap();
    consume_analysis(
        analyze_parsed(
            ParsedIn::new(&tree, &sql),
            &catalog,
            &AnalyzeOptions::default(),
        )
        .unwrap(),
    );
    consume_analysis(analyze(&sql, &catalog).unwrap());

    let invalid = sql.replace("RETURN 1 AS c", "RETURN , AS c");
    assert_ne!(invalid, sql);
    let error = parse(&invalid).unwrap_err();
    assert!(matches!(error, Error::Parse { .. }));
    assert!(!error.message().contains("input nests deeper than"));
    assert!(!error.caret_string(&invalid).is_empty());

    let invalid = sql.replace("RETURN 1 AS c", "RETURN missing_column AS c");
    assert_ne!(invalid, sql);
    let error = analyze(&invalid, &catalog).unwrap_err();
    assert_eq!(error.analysis_kind(), Some(AnalysisKind::NameNotFound));
    assert!(
        error
            .message()
            .contains("Unrecognized name: missing_column")
    );
    assert!(!error.caret_string(&invalid).is_empty());
}

fn analyzer_lifecycle() {
    let catalog = catalog();
    let options = AnalyzeOptions::default();
    let cases = [
        ("concat", nested("'a'", "CONCAT('x', 'y', ", ")", 126)),
        ("parentheses", nested("1", "(", ")", 126)),
        ("cast", nested("1", "CAST(", " AS INT64)", 126)),
        ("not", format!("{}TRUE", "NOT ".repeat(126))),
        (
            "case",
            nested("1", "CASE WHEN TRUE THEN ", " ELSE 0 END", 126),
        ),
        ("if", nested("1", "IF(TRUE, ", ", 0)", 126)),
        ("coalesce", nested("1", "COALESCE(", ", 0)", 126)),
        ("function_hints", nested("1", "ABS(1) @{h=", "}", 126)),
        ("struct", nested("1", "STRUCT(", " AS f).f", 74)),
        ("typed_struct", nested("1", "STRUCT<f INT64>(", ").f", 74)),
        ("struct_tuple", nested("1", "(", ", 2)", 126)),
        (
            "mixed_struct_cast",
            nested("1", "STRUCT(CAST(", " AS INT64) AS f).f", 49),
        ),
        ("mixed_right_subquery", nested("1", "1 + (SELECT ", ")", 42)),
        (
            "mixed_hint_call",
            nested("1", "ABS(1) @{h=COALESCE(", ", 0)}", 63),
        ),
        ("scalar_subquery", nested("1", "(SELECT ", ")", 63)),
        ("add", format!("1{}", " + 1".repeat(149))),
        (
            "boolean_chain",
            format!("TRUE{}", " AND TRUE".repeat(10_000)),
        ),
        (
            "mixed",
            nested("1", "IF(TRUE, (SELECT CAST(", " AS INT64)), 0)", 25),
        ),
    ];
    for (name, expression) in cases {
        eprintln!("analyze {name}");
        let sql = format!("SELECT {expression}");
        let parsed = parse(&sql).unwrap();
        consume_analysis(analyze_parsed(ParsedIn::new(&parsed, &sql), &catalog, &options).unwrap());
        consume_analysis(analyze(&sql, &catalog).unwrap());
        let malformed = format!("SELECT {expression}, missing_column");
        let error = analyze(&malformed, &catalog).unwrap_err();
        assert!(
            error.analysis_kind() == Some(AnalysisKind::NameNotFound)
                && error.message().contains("Unrecognized name"),
            "{name}: {error}"
        );
        assert!(!error.caret_string(&malformed).is_empty());
    }
    for (name, sql) in [
        (
            "table_subquery",
            nested("SELECT 1 AS x", "SELECT x FROM (", ")", 126),
        ),
        ("with", nested("SELECT 1", "WITH q AS (", ") SELECT 1", 126)),
        (
            "union",
            nested("SELECT 1 AS x", "((", ") UNION ALL (SELECT 1 AS x))", 63),
        ),
        (
            "dot_star_subquery",
            nested("SELECT AS STRUCT 1 AS x", "SELECT AS STRUCT (", ").*", 30),
        ),
        (
            "star_replace_subquery",
            nested(
                "SELECT 1 AS x",
                "SELECT * REPLACE(x + 1 AS x) FROM (",
                ")",
                126,
            ),
        ),
    ] {
        eprintln!("analyze {name}");
        consume_analysis(analyze(&sql, &catalog).unwrap());
    }
    for depth in [150, 20_000] {
        let sql = format!("SELECT 1{}", " + 1".repeat(depth));
        let error = analyze(&sql, &catalog).unwrap_err();
        assert!(
            error.analysis_kind() == Some(AnalysisKind::ResourceExhausted)
                && error
                    .message()
                    .contains("deeply nested query expression during query resolution")
        );
    }
    for nesting in nestings::NESTINGS
        .iter()
        .filter(|case| case.name.starts_with("resolved_graph_"))
    {
        eprintln!("analyze {}", nesting.name);
        let sql = (nesting.nest)(nesting.depth);
        consume_analysis(analyze(&sql, &catalog).unwrap());
    }
    let sql = nested("1", "IF(TRUE, ", ", 0)", 127);
    let expr = parse_expression(&sql).unwrap();
    let analysis = analyze_expression(
        ParsedIn::new(&expr, &sql),
        &catalog,
        &options,
        ExpressionContext::Standalone,
        None,
    )
    .unwrap();
    consume_analysis(analysis.into_query());
    let sql = nested("INT64", "STRUCT<f ", ">", 127);
    let parsed = parse_type(&sql).unwrap();
    let ty = analyze_type(ParsedIn::new(&parsed, &sql), &catalog).unwrap();
    debug_to_sink(&ty);
    let copy = ty.clone();
    assert_eq!(copy, ty);
    assert_eq!(hash(&copy.ty), hash(&ty.ty));
    assert_eq!(hash(&copy.type_parameters), hash(&ty.type_parameters));
    assert!(!ty.ty.type_name().is_empty());
    drop(copy);
    drop(ty);
    for analysis in analyze_statements(
        "SELECT 1; SELECT IF(TRUE, 2, 3)",
        &catalog,
        &AnalyzeOptions::default(),
    ) {
        consume_analysis(analysis.unwrap());
    }
}
