use std::fmt::Write as _;

use bigquerysql::{
    Analysis, AnalysisKind, AnalyzeOptions, Column, Error, ErrorKind, SimpleCatalog, SimpleTable,
    Type, analyze, analyze_expression, analyze_parsed, analyze_type, catalog::PropertyGraph, parse,
    parse_expression, parse_type, resolved,
};

#[path = "support/nestings.rs"]
mod nestings;
#[path = "support/sink.rs"]
mod sink;
use nestings::{Nesting, nest, nesting, nestings};
use sink::Sink;

const REQUIRED_KIB: usize = bigquerysql::REQUIRED_STACK_SIZE / 1024;
const _: () = assert!(REQUIRED_KIB <= 2 * 1024);

/// Runs `body` on a thread with a stack of `kib` KiB. An overflow aborts the process, after the
/// line that names the input.
fn with_stack(kib: usize, body: fn()) {
    let thread = std::thread::Builder::new().stack_size(kib * 1024);
    thread.spawn(body).unwrap().join().unwrap();
}

#[test]
fn every_nesting_parses_on_the_required_stack() {
    with_stack(REQUIRED_KIB, || {
        nestings().for_each(|nesting| check_parsing(&nesting));
    });
}

#[test]
fn call_arguments_parse_on_1536_kib() {
    with_stack(1536, || check_parsing(&nesting("call_arguments")));
}

#[test]
fn right_operands_parse_and_resolve_on_1280_kib() {
    with_stack(1280, || {
        for nesting in nestings().filter(|nesting| nesting.name.starts_with("right_")) {
            check_parsing(&nesting);
            check_analysis(nesting.template, nesting.depth);
        }
    });
}

#[test]
fn graph_arrays_parse_and_resolve_on_1792_kib() {
    with_stack(1792, || {
        let nesting = nesting("resolved_graph_array");
        check_parsing(&nesting);
        check_analysis(nesting.template, nesting.depth);
    });
}

#[test]
fn predicates_resolve_on_the_required_stack() {
    with_stack(REQUIRED_KIB, || {
        for name in [
            "between_low",
            "between_high",
            "not_between_low",
            "in_list",
            "not_in_list",
            "in_subquery",
            "in_unnest",
            "in_graph",
            "like_operand",
            "quantified_like",
            "is_distinct_from",
            "mixed_hint_subquery",
        ] {
            let nesting = nesting(name);
            let levels = if name == "in_graph" {
                54
            } else {
                nesting.depth
            };
            check_analysis(nesting.template, levels);
        }
    });
}

#[test]
fn expressions_resolve_on_the_required_stack() {
    with_stack(REQUIRED_KIB, || {
        for (template, levels) in [
            ("SELECT «CONCAT('x', 'y', »'a'«)»", 126),
            ("SELECT «(»1«)»", 126),
            ("SELECT «CAST(»1« AS INT64)»", 126),
            ("SELECT «NOT »TRUE", 126),
            ("SELECT «CASE WHEN TRUE THEN »1« ELSE 0 END»", 126),
            ("SELECT «IF(TRUE, »1«, 0)»", 126),
            ("SELECT «COALESCE(»1«, 0)»", 126),
            ("SELECT «STRUCT(»1« AS f).f»", 74),
            ("SELECT «STRUCT<f INT64>(»1«).f»", 74),
            ("SELECT «(»1«, 2)» IS NULL", 126),
            ("SELECT «STRUCT(CAST(»1« AS INT64) AS f).f»", 49),
            ("SELECT «1 + (SELECT »1«)»", 42),
            ("SELECT «ABS(1) @{h=COALESCE(»1«, 0)}»", 63),
            ("SELECT «(SELECT »1«)»", 63),
            ("SELECT «IF(TRUE, (SELECT CAST(»1« AS INT64)), 0)»", 25),
        ] {
            check_analysis(template, levels);
            let sql = nest(template, levels) + ", missing_column";
            check_missing_column(&sql);
        }
        for (template, levels) in [
            ("SELECT 1« + 1»", 944),
            ("SELECT TRUE« AND TRUE»", 10_000),
            ("SELECT «ABS(1) @{h=»1«}»", 126),
        ] {
            let sql = nest(template, levels);
            check_tree(&analyze(&sql, &catalog()).unwrap());
            check_missing_column(&(sql + ", missing_column"));
        }
        for levels in [945, 20_000] {
            let error = analyze(&nest("SELECT 1« + 1»", levels), &catalog()).unwrap_err();
            let message = "deeply nested query expression during query resolution";
            check_error(&error, AnalysisKind::ResourceExhausted, message);
        }

        let sql = nest("«IF(TRUE, »1«, 0)»", 127);
        let tree = parse_expression(&sql).unwrap();
        let options = AnalyzeOptions::default();
        let analysis = analyze_expression(&tree, &sql, &catalog(), &options, None).unwrap();
        check_tree(&analysis.into_query());
    });
}

#[test]
fn queries_and_graph_patterns_resolve_on_the_required_stack() {
    with_stack(REQUIRED_KIB, || {
        for (template, levels) in [
            ("«SELECT x FROM (»SELECT 1 AS x«)»", 126),
            ("«WITH q AS (»SELECT 1«) SELECT 1»", 126),
            ("«((»SELECT 1 AS x«) UNION ALL (SELECT 1 AS x))»", 63),
            ("«SELECT AS STRUCT (»SELECT AS STRUCT 1 AS x«).*»", 30),
            ("«SELECT * REPLACE(x + 1 AS x) FROM (»SELECT 1 AS x«)»", 126),
        ] {
            eprintln!("{template}");
            check_tree(&analyze(&nest(template, levels), &catalog()).unwrap());
        }
        for nesting in nestings().filter(|nesting| nesting.name.starts_with("resolved_graph_")) {
            eprintln!("{}", nesting.name);
            check_tree(&analyze(&nesting.sql(nesting.depth), &catalog()).unwrap());
        }
    });
}

/// Eight times the stack allows eight times the levels, of which each may still take as much.
#[test]
fn the_body_of_a_procedure_resolves_on_the_required_stack() {
    with_stack(REQUIRED_KIB, || {
        for (template, levels) in [
            (
                "CREATE PROCEDURE ds.p() BEGIN SELECT «CONCAT('x', 'y', »'a'«)»; END",
                125,
            ),
            (
                "CREATE PROCEDURE ds.p() BEGIN SELECT «IF(TRUE, (SELECT CAST(»1« AS INT64)), 0)»; END",
                24,
            ),
        ] {
            check_analysis(template, levels);
        }
        let blocks = "CREATE PROCEDURE ds.p() BEGIN «BEGIN »SELECT 1 + (SELECT 1);« END;» END";
        check_tree(&analyze(&nest(blocks, 48), &catalog()).unwrap());
    });
}

#[test]
fn nestings_need_no_more_stack_per_level_on_a_larger_stack() {
    const TIMES: usize = 8;
    with_stack(TIMES * REQUIRED_KIB, || {
        bigquerysql::with_stack_size(TIMES * bigquerysql::REQUIRED_STACK_SIZE, || {
            for nesting in nestings() {
                eprintln!("parse {}", nesting.name);
                let sql = nesting.sql(TIMES * nesting.depth);
                let tree = nesting.parse(&sql).unwrap();
                debug_to_sink(&tree);
                drop(tree);
                let error = nesting.parse(&nesting.sql(20_000)).unwrap_err();
                let message = "Syntax error: input nests deeper than 1024 levels";
                assert_eq!(error.message(), message);
            }
            for (template, levels) in [
                ("SELECT «CONCAT('x', 'y', »'a'«)»", 1008),
                ("SELECT «(»1«)»", 1008),
                ("SELECT «NOT »TRUE", 1008),
                ("SELECT «IF(TRUE, »1«, 0)»", 1008),
                ("SELECT «STRUCT(»1« AS f).f»", 592),
                ("SELECT «STRUCT(CAST(»1« AS INT64) AS f).f»", 392),
                ("SELECT «1 + (SELECT »1«)»", 336),
                ("SELECT «(SELECT »1«)»", 504),
                ("SELECT «IF(TRUE, (SELECT CAST(»1« AS INT64)), 0)»", 200),
                ("SELECT 1« + 1»", 944 * TIMES),
                ("«SELECT x FROM (»SELECT 1 AS x«)»", 1008),
                ("«((»SELECT 1 AS x«) UNION ALL (SELECT 1 AS x))»", 504),
            ] {
                eprintln!("resolve {template}");
                check_tree(&analyze(&nest(template, levels), &catalog()).unwrap());
            }
        });
    });
    let error = parse(&nest("SELECT «(»1«)»", 127)).unwrap_err();
    assert!(error.message().contains("deeper than 128 levels"));
}

#[test]
fn types_resolve_on_the_required_stack() {
    with_stack(REQUIRED_KIB, || {
        let sql = nest("«STRUCT<f »INT64«>»", 127);
        let ty = analyze_type(&parse_type(&sql).unwrap(), &sql).unwrap();
        debug_to_sink(&ty);
        let copy = ty.clone();
        assert_eq!(copy, ty);
        assert!(!ty.ty.type_name().is_empty());
    });
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(PropertyGraph::new(["g"]))
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
}

fn debug_to_sink(value: &impl std::fmt::Debug) {
    let mut sink = Sink(0);
    write!(sink, "{value:?}").unwrap();
    assert!(sink.0 > 0);
}

fn check_parsing(nesting: &Nesting) {
    eprintln!("parse {} at {} levels", nesting.name, nesting.depth);
    let sql = nesting.sql(nesting.depth);
    let tree = nesting.parse(&sql).unwrap();
    debug_to_sink(&tree);
    assert!(!tree.debug_string(&sql).is_empty());
    drop(tree);

    let deeper = nesting.sql(nesting.depth + 1);
    let error = nesting.parse(&deeper).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Parse);
    let message = "Syntax error: input nests deeper than 128 levels";
    assert_eq!(error.message(), message);

    let unbalanced = sql + " )";
    check_syntax_error(&nesting.parse(&unbalanced).unwrap_err(), &unbalanced);
}

/// Resolves the nested `template`, then with a syntax error and with an unknown column in its
/// innermost level.
fn check_analysis(template: &str, levels: usize) {
    eprintln!("resolve {template} at {levels} levels");
    let sql = nest(template, levels);
    let tree = parse(&sql).unwrap();
    check_tree(&analyze_parsed(&tree, &sql, &catalog(), &AnalyzeOptions::default()).unwrap());
    check_tree(&analyze(&sql, &catalog()).unwrap());

    let (opening, rest) = template.split_once('»').unwrap();
    let closing = rest.find('«').map_or("", |start| &rest[start..]);
    let with_innermost = |sql: &str| nest(&format!("{opening}»{sql}{closing}"), levels);
    let sql = with_innermost(",");
    check_syntax_error(&parse(&sql).unwrap_err(), &sql);
    check_missing_column(&with_innermost("missing_column"));
}

fn check_tree(analysis: &Analysis) {
    assert!(resolved::validate::validate(analysis.statement()).is_empty());
    let copy = analysis.clone().into_statement();
    assert_eq!(copy.debug_string(), analysis.statement().debug_string());
    debug_to_sink(analysis);
}

fn check_syntax_error(error: &Error, sql: &str) {
    assert_eq!(error.kind(), ErrorKind::Parse);
    assert!(!error.message().contains("input nests deeper than"));
    assert!(!error.caret_string(sql).is_empty());
}

fn check_missing_column(sql: &str) {
    let error = analyze(sql, &catalog()).unwrap_err();
    check_error(
        &error,
        AnalysisKind::NameNotFound,
        "Unrecognized name: missing_column",
    );
    assert!(!error.caret_string(sql).is_empty());
}

fn check_error(error: &Error, kind: AnalysisKind, message: &str) {
    assert_eq!(error.kind(), ErrorKind::Analysis(kind));
    assert!(error.message().contains(message), "{error}");
}
