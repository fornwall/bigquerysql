use crate::nestings::{nest, nesting, nestings, parse_as};
use crate::stack_budget::on_the_parser_stack_budget;
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{Error, ErrorKind, parse};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Each function of `src/parser` that counts a nesting level, once per count, and a nesting that
/// reaches it.
const DEPTH_CHECKS: &str = "\
column.rs parse_column_schema_inner column_schema
dml.rs parse_nested_dml_statement nested_dml
entity.rs parse_alter_sub_entity_action alter_replica
expr/braced.rs parse_braced_constructor_field_after_omitted_comma braced_omitted
expr/mod.rs parse_expr_entering paren
from.rs parse_parenthesized_join parenthesized_join
graph/label.rs parse_graph_label_primary graph_label_not
graph/label.rs parse_graph_label_primary graph_label_paren
graph/path.rs parse_graph_parenthesized_path_pattern graph_path
graph/path.rs parse_graph_path_pattern graph_path
graph/subquery.rs parse_braced_graph_subquery graph_array
graph/subquery.rs parse_exists_graph_subquery graph_exists_block
graph/subquery.rs parse_exists_graph_subquery graph_exists_linear
graph/subquery.rs parse_exists_graph_subquery graph_exists_pattern
join.rs transform_join_chain consecutive_on
match_recognize.rs parse_match_recognize_clause row_pattern
match_recognize.rs parse_row_pattern_primary row_pattern
pipe.rs parse_subpipeline subpipeline
query.rs parse_query query_paren
script.rs parse_statement_list procedure
stmt.rs parse_explain_statement explain
tvf.rs parse_required_tvf pipe_tvf
tvf.rs parse_tvf tvf
ty.rs parse_type_accepting_collate cast_type
";

fn rust_files(directory: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(directory).expect("the directory exists");
    entries
        .map(|entry| entry.expect("a directory entry").path())
        .flat_map(|path| {
            if path.is_dir() {
                rust_files(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

fn function_name(line: &str) -> Option<&str> {
    let (before, after) = line.split_once("fn ")?;
    let declares = before.trim().is_empty() || before.trim_start().starts_with("pub");
    declares.then(|| after.split(['(', '<']).next().unwrap_or(after))
}

/// An unguarded recursive production aborts the process, so no other test could report it.
#[test]
fn every_depth_check_of_the_parser_has_a_nesting_that_reaches_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/parser");
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    for path in rust_files(&root) {
        let source = std::fs::read_to_string(&path).expect("sources are text");
        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
        let mut function = "";
        for line in source.lines() {
            function = function_name(line).unwrap_or(function);
            let checks =
                line.matches(".recurse(").count() + line.matches(".require_nesting_room(").count();
            if checks > 0 && function != "recurse" {
                *found.entry(format!("{file} {function}")).or_default() += checks;
            }
        }
    }
    let mut listed: BTreeMap<String, usize> = BTreeMap::new();
    for line in DEPTH_CHECKS.lines() {
        let (check, name) = line.rsplit_once(' ').unwrap();
        nesting(name);
        *listed.entry(check.to_string()).or_default() += 1;
    }
    assert_eq!(found, listed);
}

#[test]
fn each_exists_nesting_takes_a_branch_of_its_own() {
    for (name, expected) in [
        ("graph_exists_pattern", [1, 0, 1]),
        ("graph_exists_linear", [0, 1, 1]),
        ("graph_exists_block", [0, 0, 2]),
    ] {
        let sql = nesting(name).sql(1);
        let tree = parse(&sql).unwrap().debug_string(&sql);
        let bodies = ["GqlGraphPatternQuery", "GqlLinearOpsQuery", "GqlQuery ["];
        assert_eq!(bodies.map(|b| tree.matches(b).count()), expected, "{tree}");
    }
}

#[test]
fn each_nesting_is_accepted_up_to_its_depth_within_the_stack_budget() {
    on_the_parser_stack_budget(|| {
        for nesting in nestings() {
            for levels in 1..=nesting.depth {
                if let Err(error) = nesting.parse(&nesting.sql(levels)) {
                    panic!("{} at {levels} levels: {error}", nesting.name);
                }
            }
            for levels in [nesting.depth + 1, 200] {
                assert_too_deep(&nesting.parse(&nesting.sql(levels)).unwrap_err());
            }
        }
    });
}

fn assert_too_deep(error: &Error) {
    assert_eq!(error.kind(), ErrorKind::Parse);
    assert_eq!(
        error.message(),
        "Syntax error: input nests deeper than 128 levels"
    );
}

#[test]
fn deeply_nested_input_is_an_error_instead_of_overflowing_the_stack() {
    on_the_parser_stack_budget(|| {
        for levels in [200, 5_000, 20_000] {
            for (root, template) in [
                ("statement", "SELECT «(»1«)»"),
                ("statement", "SELECT * FROM «(»SELECT 1«)»"),
                ("statement", "SELECT * FROM «(»t«)»"),
                ("statement", "SELECT «{a: 1 b »{}«}»"),
                ("statement", "select 1 from t« join t»« on c»"),
                ("statement", "GRAPH g MATCH «(»-«)» RETURN *"),
                ("statement", "GRAPH g MATCH (a IS «!»L) RETURN *"),
                ("statement", "GRAPH g MATCH (a IS «(»L«)») RETURN *"),
                ("script", "«BEGIN »SELECT 1;« END;»"),
                ("script", "«IF TRUE THEN »SELECT 1;« END IF;»"),
                ("script", "«l: LOOP »SELECT 1;« END LOOP;»"),
            ] {
                assert_too_deep(&parse_as(root, &nest(template, levels)).unwrap_err());
            }
        }
    });
}

#[test]
fn joins_whose_conditions_all_follow_them_nest() {
    let sql = |joins| nest("select 1 from t« join t»« on c»", joins);
    for joins in [3, 20, 60, 100, 127] {
        parse(&sql(joins)).unwrap();
    }
    let sql = sql(128);
    let error = parse(&sql).unwrap_err();
    assert_too_deep(&error);
    assert_eq!(error.span().unwrap().start, sql.len());
}

/// BigQuery accepts all of these, and 500 and 1000 parentheses besides, which this crate does
/// not: the limit is a stack budget, not a rule of BigQuery's.
#[test]
fn nesting_that_bigquery_accepts_is_accepted_up_to_100_levels() {
    on_the_parser_stack_budget(|| {
        for (template, levels) in [
            ("SELECT «(»1«)»", 100),
            ("SELECT * FROM «(»SELECT 1«)»", 100),
            ("SELECT «1 + (»1«)»", 60),
        ] {
            parse(&nest(template, levels)).unwrap();
        }
    });
}
