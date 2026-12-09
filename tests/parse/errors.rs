use crate::nestings::{NESTINGS, ParseRoot};
use crate::stack_budget::on_the_parser_stack_budget;
use crate::support::{
    assert_parse_errors, assert_parses, assert_rejects, assert_too_deep, parses_clones_and_dumps,
    renders_and_drops_on_a_small_stack,
};
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::ast::{
    Expr, QueryBody, QueryPrimary, SelectColumn, Spine, Statement, StatementKind, TableExpr,
};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{Error, ErrorKind, parse};

#[test]
fn every_statement_head_the_parser_refuses() {
    assert_parse_errors(&[
        (
            "SELECT 1 +",
            "Syntax error: Unexpected end of statement at [1:11]",
        ),
        (
            "sdfds",
            "Syntax error: Unexpected identifier \"sdfds\" at [1:1]",
        ),
        (
            "slect 1 as d",
            "Syntax error: Unexpected identifier \"slect\" at [1:1]",
        ),
        (
            "'abc'",
            "Syntax error: Unexpected string literal 'abc' at [1:1]",
        ),
        (
            "b'abc'",
            "Syntax error: Unexpected bytes literal b'abc' at [1:1]",
        ),
        (
            "5",
            "Syntax error: Unexpected integer literal \"5\" at [1:1]",
        ),
        (
            "1 + 2",
            "Syntax error: Unexpected integer literal \"1\" at [1:1]",
        ),
        (";", "Syntax error: Unexpected \";\" at [1:1]"),
        (
            "model keyvalue;",
            "Syntax error: Unexpected keyword MODEL at [1:1]",
        ),
        (
            "window w1 as () select * from T",
            "Syntax error: Unexpected keyword WINDOW at [1:1]",
        ),
        (
            "LATERAL (SELECT * FROM t2)",
            "Syntax error: Unexpected keyword LATERAL at [1:1]",
        ),
        (
            "not_WITH a as (select 1) select * from a",
            "Syntax error: Unexpected identifier \"not_WITH\" at [1:1]",
        ),
        (
            "DECLARE x INT64",
            "Syntax error: Unexpected keyword DECLARE at [1:1]",
        ),
        (
            "WHILE true DO SELECT 1; END WHILE",
            "Syntax error: Unexpected keyword WHILE at [1:1]",
        ),
        (
            "RAISE USING MESSAGE = 'x'",
            "Syntax error: Unexpected keyword RAISE at [1:1]",
        ),
        (
            "IF x THEN SELECT 1; END IF",
            "Syntax error: Unexpected keyword IF at [1:1]",
        ),
        (
            "LOOP SELECT 1; END LOOP",
            "Syntax error: Unexpected keyword LOOP at [1:1]",
        ),
        (
            "REPEAT SELECT 1; UNTIL TRUE END REPEAT",
            "Syntax error: Unexpected keyword REPEAT at [1:1]",
        ),
        (
            "FOR x IN (SELECT 1) DO SELECT 1; END FOR",
            "Syntax error: Unexpected keyword FOR at [1:1]",
        ),
        (
            "CASE WHEN x THEN SELECT 1; END CASE",
            "Syntax error: Unexpected keyword CASE at [1:1]",
        ),
        ("BREAK", "Syntax error: Unexpected keyword BREAK at [1:1]"),
        ("LEAVE", "Syntax error: Unexpected keyword LEAVE at [1:1]"),
        (
            "CONTINUE",
            "Syntax error: Unexpected keyword CONTINUE at [1:1]",
        ),
        (
            "ITERATE",
            "Syntax error: Unexpected keyword ITERATE at [1:1]",
        ),
        ("RETURN", "Syntax error: Unexpected keyword RETURN at [1:1]"),
        (
            "BEGIN END",
            "Syntax error: Expected end of input but got keyword END at [1:7]",
        ),
        ("l1: BEGIN END", "Syntax error: Unexpected \"l1\" at [1:1]"),
    ]);
}

#[test]
fn every_statement_head_the_parser_accepts() {
    assert_parses(&[
        "SELECT 1",
        "(SELECT 1)",
        "FROM t",
        "WITH q AS (SELECT 1) SELECT * FROM q",
        "CREATE TABLE t (a INT64)",
        "drop table t",
        "SET TRANSACTION READ ONLY",
        "ASSERT TRUE",
        "CALL p()",
        "EXECUTE IMMEDIATE 'select 1'",
        "BEGIN TRANSACTION",
        "COMMIT",
        "ROLLBACK",
    ]);
}

#[test]
fn an_unported_construct_is_unsupported_wherever_it_nests() {
    assert_rejects(
        ParseRoot::Statement,
        ErrorKind::Unsupported,
        &[
            "SELECT COUNT() WITHIN (RANGE FROM 1 TO 2) FROM t",
            "CREATE TABLE t AS select COUNT() WITHIN (RANGE FROM 1 TO 2)",
            "create model m as select COUNT() WITHIN (RANGE FROM 1 TO 2)",
            "select 1 from (select COUNT() WITHIN (RANGE FROM 1 TO 2))",
            "select 1 from a JOIN (select COUNT() WITHIN (RANGE FROM 1 TO 2)) ON true",
            "SELECT * FROM t1\n|> JOIN (select COUNT() WITHIN (RANGE FROM 1 TO 2))",
        ],
    );
    assert_rejects(
        ParseRoot::Expression,
        ErrorKind::Unsupported,
        &["COUNT() WITHIN (RANGE FROM 1 TO 2)"],
    );
    assert_rejects(
        ParseRoot::Script,
        ErrorKind::Unsupported,
        &[
            "CREATE PROCEDURE p() BEGIN SELECT 1; END;\nSELECT COUNT() WITHIN (RANGE FROM 1 TO 2) FROM t;",
        ],
    );
}

const CHARGE_SITES: &[(&str, &str)] = &[
    (
        "column.rs::parse_column_schema_inner",
        "column::parse_column_schema_inner",
    ),
    (
        "dml.rs::parse_nested_dml_statement",
        "dml::parse_nested_dml_statement",
    ),
    (
        "entity.rs::parse_alter_sub_entity_action",
        "entity::parse_alter_sub_entity_action",
    ),
    (
        "stmt.rs::parse_explain_statement",
        "stmt::parse_explain_statement",
    ),
    (
        "expr/braced.rs::parse_braced_constructor_field_after_omitted_comma",
        "braced::parse_braced_constructor_field_after_omitted_comma",
    ),
    ("expr/mod.rs::parse_expr_entering", "expr::parse_expr"),
    (
        "from.rs::parse_parenthesized_join",
        "from::parse_parenthesized_join",
    ),
    (
        "graph/subquery.rs::parse_braced_graph_subquery",
        "graph::subquery::parse_braced_graph_subquery",
    ),
    (
        "graph/subquery.rs::parse_exists_graph_subquery#1",
        "graph::subquery::parse_exists_graph_subquery (bare pattern)",
    ),
    (
        "graph/subquery.rs::parse_exists_graph_subquery#2",
        "graph::subquery::parse_exists_graph_subquery (linear operator list)",
    ),
    (
        "graph/subquery.rs::parse_exists_graph_subquery#3",
        "graph::subquery::parse_exists_graph_subquery (operation block)",
    ),
    (
        "graph/label.rs::parse_graph_label_primary#1",
        "graph::parse_graph_label_primary",
    ),
    (
        "graph/label.rs::parse_graph_label_primary#2",
        "graph::parse_graph_label_expr (parenthesized)",
    ),
    (
        "graph/path.rs::parse_graph_path_pattern",
        "graph::parse_graph_path_pattern_expr / parse_graph_parenthesized_path_pattern",
    ),
    (
        "graph/path.rs::parse_graph_parenthesized_path_pattern",
        "graph::parse_graph_path_pattern_expr / parse_graph_parenthesized_path_pattern",
    ),
    (
        "join.rs::transform_join_chain",
        "join::require_nesting_room (consecutive ON)",
    ),
    (
        "match_recognize.rs::parse_match_recognize_clause",
        "match_recognize::parse_row_pattern_expr",
    ),
    (
        "match_recognize.rs::parse_row_pattern_primary",
        "match_recognize::parse_row_pattern_expr",
    ),
    ("pipe.rs::parse_subpipeline", "pipe::parse_subpipeline"),
    (
        "query.rs::parse_query",
        "query::parse_query (expression subquery)",
    ),
    (
        "script.rs::parse_statement_list",
        "script::parse_statement_list (procedure body)",
    ),
    ("tvf.rs::parse_tvf", "tvf::parse_tvf (table primary)"),
    ("tvf.rs::parse_required_tvf", "tvf::parse_tvf (pipe CALL)"),
    ("ty.rs::parse_type_accepting_collate", "ty::parse_type"),
];

fn collect_parser_sources(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("src/parser directories are readable") {
        let path = entry.expect("directory entries are readable").path();
        if path.is_dir() {
            collect_parser_sources(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

fn declared_function(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let after = match trimmed.strip_prefix("fn ") {
        Some(after) => after,
        None => trimmed.strip_prefix("pub")?.split_once(" fn ")?.1,
    };
    let end = after
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(after.len());
    matches!(after.as_bytes().get(end), Some(b'(' | b'<')).then(|| &after[..end])
}

fn scanned_charge_sites() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/parser");
    let mut files = Vec::new();
    collect_parser_sources(&root, &mut files);
    files.sort();
    let mut sites = Vec::new();
    for path in &files {
        let source = std::fs::read_to_string(path).expect("parser sources are UTF-8");
        let relative = path
            .strip_prefix(&root)
            .expect("every scanned file is under src/parser")
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let mut enclosing = String::from("<file scope>");
        let mut in_file: Vec<String> = Vec::new();
        for line in source.lines() {
            if let Some(name) = declared_function(line) {
                enclosing = name.to_string();
            }
            for needle in [".recurse(", ".require_nesting_room("] {
                let mut rest = line;
                while let Some(offset) = rest.find(needle) {
                    in_file.push(enclosing.clone());
                    rest = &rest[offset + needle.len()..];
                }
            }
        }
        for (index, name) in in_file.iter().enumerate() {
            let total = in_file.iter().filter(|other| *other == name).count();
            let ordinal = in_file[..index].iter().filter(|o| *o == name).count() + 1;
            if total == 1 {
                sites.push(format!("{relative}::{name}"));
            } else {
                sites.push(format!("{relative}::{name}#{ordinal}"));
            }
        }
    }
    sites
}

const WHY_A_CHARGE_SITE_OWES_A_TEMPLATE: &str = "every place the parser charges the recursion guard owes a NESTINGS template that drives \
     it: the template is the only evidence that the site's production is bounded and that the \
     bound is inside the stack budget. An unguarded recursive production aborts the process with \
     SIGABRT, so no assertion survives to report it. Add the `Nesting` row first, and watch \
     `the_deepest_input_the_guard_admits_fits_the_stack_budget` measure it";

#[test]
fn every_charge_site_is_claimed_by_a_template_that_drives_it() {
    let scanned = scanned_charge_sites();
    assert!(
        scanned.len() > 20,
        "the scan found only {} charge sites in src/parser, so its own pattern has stopped \
         matching the source it reads rather than the source having lost its recursion \
         guards: it looks for `.recurse(` and `.require_nesting_room(` method calls, and attributes \
         each to the `fn` item above it",
        scanned.len(),
    );
    let mut duplicated: Vec<&String> = Vec::new();
    for (index, site) in scanned.iter().enumerate() {
        if scanned[..index].contains(site) {
            duplicated.push(site);
        }
    }
    assert!(
        duplicated.is_empty(),
        "a charge site's key must name exactly one call, or a row here claims two sites and \
         covers one: {duplicated:?}. The key is `<path under src/parser>::<enclosing fn>`, \
         with `#n` in source order when one function charges more than once",
    );

    let claimed: Vec<&str> = CHARGE_SITES.iter().map(|(site, _)| *site).collect();
    let unclaimed: Vec<&String> = scanned
        .iter()
        .filter(|site| !claimed.contains(&site.as_str()))
        .collect();
    assert!(
        unclaimed.is_empty(),
        "these charge sites are in src/parser and named by nothing in CHARGE_SITES: \
         {unclaimed:?}.\n{WHY_A_CHARGE_SITE_OWES_A_TEMPLATE}",
    );
    let vanished: Vec<&&str> = claimed
        .iter()
        .filter(|site| !scanned.iter().any(|found| found == **site))
        .collect();
    assert!(
        vanished.is_empty(),
        "CHARGE_SITES names these, and src/parser no longer charges the guard there: \
         {vanished:?}. Either the site moved to another function — rename the key — or the \
         production stopped recursing, in which case drop the row and ask whether its \
         template still reaches the guard at all",
    );

    for (site, guard) in CHARGE_SITES {
        assert!(
            NESTINGS.iter().any(|nesting| nesting.guard == *guard),
            "{site} is claimed by {guard:?}, which is not a `guard` in NESTINGS.\n\
             {WHY_A_CHARGE_SITE_OWES_A_TEMPLATE}",
        );
    }
}

const EXISTS_SUBQUERY_BODIES: [&str; 3] =
    ["GqlGraphPatternQuery", "GqlLinearOpsQuery", "GqlQuery ["];

const EXISTS_SUBQUERY_BRANCHES: &[(&str, [usize; 3])] = &[
    (
        "graph::subquery::parse_exists_graph_subquery (bare pattern)",
        [1, 0, 1],
    ),
    (
        "graph::subquery::parse_exists_graph_subquery (linear operator list)",
        [0, 1, 1],
    ),
    (
        "graph::subquery::parse_exists_graph_subquery (operation block)",
        [0, 0, 2],
    ),
];

#[test]
fn the_three_exists_subquery_templates_take_three_different_branches() {
    for (guard, want) in EXISTS_SUBQUERY_BRANCHES {
        let nesting = NESTINGS
            .iter()
            .find(|nesting| nesting.guard == *guard)
            .unwrap_or_else(|| panic!("{guard} left NESTINGS"));
        let sql = (nesting.nest)(1);
        let dump = parse(&sql)
            .unwrap_or_else(|err| panic!("{guard}: `{sql}` stopped parsing: {err}"))
            .debug_string(&sql);
        let found: Vec<usize> = EXISTS_SUBQUERY_BODIES
            .iter()
            .map(|body| dump.matches(body).count())
            .collect();
        assert_eq!(
            found.as_slice(),
            want.as_slice(),
            "{guard} builds {found:?} of {EXISTS_SUBQUERY_BODIES:?} and is recorded as \
             building {want:?}, so it no longer takes the branch it is named for. These three \
             templates are the only evidence CHARGE_SITES has that each of \
             parse_exists_graph_subquery's three charges is reached at all, and both depth \
             tests stay green when one is degraded to an earlier exit: {sql}\n{dump}",
        );
    }
}

const GUARD_DEPTH: usize = 128;
const PAST_THE_GUARD: usize = 200;

#[test]
fn every_guarded_production_reaches_the_guard_within_the_stack_budget() {
    on_the_parser_stack_budget(|| {
        for nesting in NESTINGS {
            assert!(!nesting.name.is_empty());
            let deep = (nesting.nest)(PAST_THE_GUARD);
            let err = nesting.root.parse(&deep).map(drop).expect_err(&format!(
                "{} accepted {PAST_THE_GUARD} levels",
                nesting.guard
            ));
            assert!(
                err.to_string()
                    .contains("input nests deeper than 128 levels"),
                "{} did not reach the depth guard at {PAST_THE_GUARD} levels: {err}.\n\
                 Two guards stand behind every template and only MAX_RECURSION_DEPTH, the \
                 deterministic one, may ever answer. RECURSION_BUDGET is a byte count \
                 underneath it, so that an unmeasured production refuses instead of \
                 aborting; a byte refusal *here* means acceptance has become a function of \
                 the build profile, taken at opt-level 1 and refused at opt-level 0",
                nesting.guard
            );
            let shallow = (nesting.nest)(5);
            if let Err(err) = nesting.root.parse(&shallow).map(drop) {
                assert_eq!(
                    err.kind(),
                    ErrorKind::Unsupported,
                    "{}'s template is not the construct it claims — 5 levels of it \
                     is a syntax error, so the depth assertion above proves nothing: \
                     {shallow}\n{err}",
                    nesting.guard
                );
            }
        }
    });
}

fn is_too_deep(result: &Result<(), Error>) -> bool {
    matches!(result, Err(err) if err.to_string().contains("input nests deeper than"))
}

#[test]
fn the_deepest_input_the_guard_admits_fits_the_stack_budget() {
    on_the_parser_stack_budget(|| {
        for nesting in NESTINGS {
            let mut admitted = 0;
            for n in 1..=GUARD_DEPTH {
                if is_too_deep(&nesting.root.parse(&(nesting.nest)(n)).map(drop)) {
                    break;
                }
                admitted = n;
            }
            assert_eq!(
                admitted, nesting.depth,
                "{} changed its baseline nesting boundary",
                nesting.name,
            );
        }
    });
}

#[test]
fn deeply_nested_input_errors_instead_of_overflowing_the_stack() {
    on_the_parser_stack_budget(|| {
        for n in [PAST_THE_GUARD, 20_000] {
            for sql in [
                format!("SELECT {}1{}", "(".repeat(n), ")".repeat(n)),
                format!("SELECT * FROM {}SELECT 1{}", "(".repeat(n), ")".repeat(n)),
                format!("SELECT * FROM {}t{}", "(".repeat(n), ")".repeat(n)),
                format!("SELECT {}{{}}{}", "{a: 1 b ".repeat(n), "}".repeat(n)),
            ] {
                assert_too_deep(&[&sql]);
            }
        }

        assert_parses(&[
            "SELECT ((((((1 + 2))))))",
            "UPDATE t SET (UPDATE t SET (UPDATE t SET x=1))",
            "SELECT {a:{a:{a:{a:{a:1}}}}}",
            "SELECT {a: 1 b {c: 2 d {e: 3}}}",
            "SELECT 1 |> FORK (|> FORK (|> FORK (|> FORK ())))",
        ]);
    });
}

#[test]
fn nesting_real_bigquery_accepts_is_not_refused_as_too_deep() {
    on_the_parser_stack_budget(|| {
        let mut cases = Vec::new();
        for n in [60usize, 100] {
            cases.push(format!("SELECT {}1{}", "(".repeat(n), ")".repeat(n)));
            cases.push(format!(
                "SELECT * FROM {}SELECT 1{}",
                "(".repeat(n),
                ")".repeat(n)
            ));
            cases.push(format!(
                "select 1 from t{}{}",
                " join t".repeat(n),
                " on c".repeat(n)
            ));
        }
        cases.push(format!("SELECT {}1{}", "1 + (".repeat(60), ")".repeat(60)));
        for sql in cases {
            let parsed = parse(&sql);
            assert!(
                parsed.is_ok(),
                "refused nesting that BigQuery accepts: {parsed:?}\n\
                 Dry runs against bigquerytest-503519 on 2026-07-31 accept every one of \
                 these, and 500 and 1000 parentheses besides, which this crate still \
                 refuses. googlesql_frontend ships no nesting-depth message at all, so \
                 MAX_RECURSION_DEPTH is a stack budget and never a fidelity claim. Raising \
                 it is priced: at 32_064 bytes a charge at opt-level 0, the 200 written \
                 levels BigQuery accepts would be 600 charges of the dearest production, \
                 19_238_400 bytes reserved on every thread that drives a Database"
            );
        }
    });
}

#[test]
fn a_deep_left_spine_parses_and_drops_without_overflowing_the_stack() {
    for sql in deep_spines(200_000) {
        parse(&sql).expect("a deep spine parses");
    }
}

#[test]
fn a_deep_left_spine_clones_and_compares_without_overflowing_the_stack() {
    for sql in deep_spines(50_000) {
        let stmt = parse(&sql).expect("a deep spine parses");
        let copy = stmt.clone();
        assert!(stmt == copy, "a clone of a deep spine differs from it");
    }
}

#[test]
fn a_deep_left_spine_dumps_without_overflowing_the_stack() {
    for sql in deep_spines(2_000) {
        parses_clones_and_dumps(&sql, 2_000);
    }
}

fn deep_spines(n: usize) -> Vec<String> {
    vec![
        format!("SELECT 1{}", "+1".repeat(n)),
        format!("SELECT 1{}", "<<1".repeat(n)),
        format!("SELECT (1){}", "[0]".repeat(n)),
        format!("SELECT 1{}", "::INT64".repeat(n)),
        format!("SELECT (x){}", ".f".repeat(n)),
        format!("SELECT (x){}", ".(f)".repeat(n)),
        format!("SELECT x{}", "{}".repeat(n)),
        format!("SELECT (x){}", ".f()".repeat(n)),
        format!("SELECT x{}", " IS LABELED a".repeat(n)),
        format!("SELECT x{}", " IS UNKNOWN".repeat(n)),
        format!("SELECT 1 FROM t{}", ", t".repeat(n)),
    ]
}

#[test]
fn a_deep_left_spine_renders_with_debug_without_overflowing_the_stack() {
    let plain: Vec<_> = deep_spines(10_000)
        .iter()
        .map(|sql| parse(sql).expect("a deep spine parses"))
        .collect();
    let pretty: Vec<_> = deep_spines(300)
        .iter()
        .map(|sql| parse(sql).expect("a deep spine parses"))
        .collect();

    renders_and_drops_on_a_small_stack(plain, 10_000 * 20, false);
    renders_and_drops_on_a_small_stack(pretty, 300 * 20, true);
}

#[test]
fn debug_renders_a_spine_exactly_as_the_derive_does() {
    let stmt = parse("select 1+2+3").expect("parses");
    let expr = first_select_expr(&stmt);
    assert_debug(
        expr,
        r#"Binary { op: Add, left: Binary { op: Add, left: IntLiteral { text: "1", span: Span { start: 7, end: 8 } }, right: IntLiteral { text: "2", span: Span { start: 9, end: 10 } }, span: Span { start: 7, end: 10 } }, right: IntLiteral { text: "3", span: Span { start: 11, end: 12 } }, span: Span { start: 7, end: 12 } }"#,
    );
    assert_debug_pretty(
        expr,
        r#"
Binary {
    op: Add,
    left: Binary {
        op: Add,
        left: IntLiteral {
            text: "1",
            span: Span {
                start: 7,
                end: 8,
            },
        },
        right: IntLiteral {
            text: "2",
            span: Span {
                start: 9,
                end: 10,
            },
        },
        span: Span {
            start: 7,
            end: 10,
        },
    },
    right: IntLiteral {
        text: "3",
        span: Span {
            start: 11,
            end: 12,
        },
    },
    span: Span {
        start: 7,
        end: 12,
    },
}
"#,
    );

    let stmt = parse("select (x).f[0].g").expect("parses");
    let expr = first_select_expr(&stmt);
    assert_debug(
        expr,
        r#"DotIdentifier { expr: ArrayElement { array: DotIdentifier { expr: Parenthesized { inner: Path(PathExpression { names: [Identifier { name: "x", span: Span { start: 8, end: 9 } }], span: Span { start: 8, end: 9 } }), span: Span { start: 7, end: 10 } }, name: Identifier { name: "f", span: Span { start: 11, end: 12 } }, span: Span { start: 7, end: 12 } }, position: IntLiteral { text: "0", span: Span { start: 13, end: 14 } }, bracket_loc: Span { start: 12, end: 13 }, span: Span { start: 7, end: 15 } }, name: Identifier { name: "g", span: Span { start: 16, end: 17 } }, span: Span { start: 7, end: 17 } }"#,
    );

    let stmt = parse("select (x).f(1).g()").expect("parses");
    let expr = first_select_expr(&stmt);
    assert_debug(
        expr,
        r#"FunctionCall { name: PathExpression { names: [Identifier { name: "g", span: Span { start: 16, end: 17 } }], span: Span { start: 16, end: 17 } }, chained_base: Some(FunctionCall { name: PathExpression { names: [Identifier { name: "f", span: Span { start: 11, end: 12 } }], span: Span { start: 11, end: 12 } }, chained_base: Some(Parenthesized { inner: Path(PathExpression { names: [Identifier { name: "x", span: Span { start: 8, end: 9 } }], span: Span { start: 8, end: 9 } }), span: Span { start: 7, end: 10 } }), args: [IntLiteral { text: "1", span: Span { start: 13, end: 14 } }], distinct: false, modifiers: None, hint: None, span: Span { start: 7, end: 15 } }), args: [], distinct: false, modifiers: None, hint: None, span: Span { start: 7, end: 19 } }"#,
    );

    let stmt = parse("select 1 from a, b, c").expect("parses");
    let table = first_from_table(&stmt);
    assert_debug(
        table,
        r#"Join(Join { join_type: Comma, natural: false, join_hint: None, left: Join(Join { join_type: Comma, natural: false, join_hint: None, left: Path(TablePathExpression { base: Path(PathExpression { names: [Identifier { name: "a", span: Span { start: 14, end: 15 } }], span: Span { start: 14, end: 15 } }), hint: None, alias: None, with_offset: None, for_system_time: None, pivot: None, postfix: [], span: Span { start: 14, end: 15 } }), hint: None, right: Path(TablePathExpression { base: Path(PathExpression { names: [Identifier { name: "b", span: Span { start: 17, end: 18 } }], span: Span { start: 17, end: 18 } }), hint: None, alias: None, with_offset: None, for_system_time: None, pivot: None, postfix: [], span: Span { start: 17, end: 18 } }), op_loc: Span { start: 15, end: 16 }, condition: None, span: Span { start: 14, end: 18 } }), hint: None, right: Path(TablePathExpression { base: Path(PathExpression { names: [Identifier { name: "c", span: Span { start: 20, end: 21 } }], span: Span { start: 20, end: 21 } }), hint: None, alias: None, with_offset: None, for_system_time: None, pivot: None, postfix: [], span: Span { start: 20, end: 21 } }), op_loc: Span { start: 18, end: 19 }, condition: None, span: Span { start: 14, end: 21 } })"#,
    );
    assert_debug_pretty_head(
        table,
        r#"
Join(
    Join {
        join_type: Comma,
        natural: false,
        join_hint: None,
        left: Join(
            Join {
                join_type: Comma,
                natural: false,
                join_hint: None,
                left: Path(
                    TablePathExpression {
                        base: Path(
                            PathExpression {
                                names: [
"#,
    );

    for sql in spine_shapes() {
        let stmt = parse(&sql).expect("parses");
        assert_eq!(format!("{stmt:?}"), format!("{stmt:1?}"), "{sql}");
        assert_eq!(format!("{stmt:#?}"), format!("{stmt:#1?}"), "{sql}");
    }

    let stmt = parse("select 1 from a, b, c, d").expect("parses");
    let TableExpr::Join(join) = first_from_table(&stmt) else {
        panic!("a join")
    };
    let link: &Spine<TableExpr> = &join.left;
    assert_eq!(format!("{link:?}"), format!("{link:1?}"));
    assert_eq!(format!("{link:#?}"), format!("{link:#1?}"));
}

fn spine_shapes() -> Vec<String> {
    [
        "select 1+2+3",
        "select 1+2*3-4/5",
        "select 1<<2<<3>>4",
        "select (1)[0][1][2]",
        "select (x).f.g.h",
        "select (x).f[0].g.h[1+2]",
        "select a.(b).(c).(d)",
        "select a[1].(b).(c)[d].e",
        "update t set a.(b.c)[0].d = 1 where true",
        "select a{}{}{}",
        "select a{b:1}{c:2}{d:3}",
        "select a{b:1}.c[0]{d:2}.(e)",
        "select (x).f().g().h()",
        "select (x).f(1).g(distinct 2 order by 3) @{a=1}",
        "select (x).f().g[0].h(1){i:2}.(j)",
        "select f(1+2+3, 4+5)",
        "select a and b and c or d or e",
        "select a||b||c",
        "select 1+2 between 3+4 and 5+6",
        "select case when 1+1 then 2+2 else 3+3 end",
        "select (select 1+1+1)",
        "select cast(1+2 as int64)",
        "select x is null",
        "select 1 from a, b, c",
        "select 1 from a join b on a.x=b.x join c on true",
        "select 1 from a natural hash join b join c on x",
        "select 1 from a join b join c on x on y",
        "select 1 from a join b join c join d on x on y on z",
        "select 1 from (a join b on true) join c on false, d",
        "select 1 from a, b where a.c[0].d = 1+2",
        "update t set x = 1+1+1 where y.z[0] = 2",
        "create table t as select 1+2+3",
        "select 1 from a, b join c on 1+2+3 = (x).f.g, d",
        "select (select 1 from a, b, c)+1+1",
        "select 1 from a, (b join c on true), d",
        "select 1 from t where 1+1+1 = 2 group by 1 having (x)[0][1] = 3",
        "select f(1+1+1, (x).a.b, 2)",
        "select ((1+1+1))[0][0]",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .chain(deep_spines(3))
    .chain(deep_spines(7))
    .collect()
}

#[test]
fn debug_renders_a_spine_in_the_radix_the_caller_asked_for() {
    let stmt = parse("select 1+2+3").expect("parses");
    let expr = first_select_expr(&stmt);
    let expected = r#"Binary { op: Add, left: Binary { op: Add, left: IntLiteral { text: "1", span: Span { start: 7, end: 8 } }, right: IntLiteral { text: "2", span: Span { start: 9, end: a } }, span: Span { start: 7, end: a } }, right: IntLiteral { text: "3", span: Span { start: b, end: c } }, span: Span { start: 7, end: c } }"#;
    assert_eq!(format!("{expr:x?}"), expected, "the iterative walk");
    assert_eq!(format!("{expr:1x?}"), expected, "the derive itself");

    for sql in spine_shapes() {
        let stmt = parse(&sql).expect("parses");
        assert_eq!(format!("{stmt:x?}"), format!("{stmt:1x?}"), "{sql}");
        assert_eq!(format!("{stmt:X?}"), format!("{stmt:1X?}"), "{sql}");
    }

    let stmt = parse("select 1 from a, b, c, d").expect("parses");
    let TableExpr::Join(join) = first_from_table(&stmt) else {
        panic!("a join")
    };
    let link: &Spine<TableExpr> = &join.left;
    assert_eq!(format!("{link:x?}"), format!("{link:1x?}"));
    assert_eq!(format!("{link:X?}"), format!("{link:1X?}"));
}

#[test]
fn a_literal_nul_in_the_sql_is_not_mistaken_for_the_hole_marker() {
    let nul = "\u{0}";
    for sql in [
        format!("select 1+1+'{nul}'"),
        format!("select 1+1+b'{nul}'"),
        format!("select 1+1+'{nul}{nul}{nul}'"),
        format!("select '{nul}'+1+1"),
        format!("select (x).`f{nul}`.g"),
        format!("select 1 from `t{nul}`, u, v"),
        "select 1+1+'\\u0000'".to_string(),
        "select 1+1+'\\x00'".to_string(),
    ] {
        let stmt = parse(&sql).unwrap_or_else(|e| panic!("`{sql:?}`: {e}"));
        assert_eq!(format!("{stmt:?}"), format!("{stmt:1?}"), "{sql:?}");
        assert_eq!(format!("{stmt:#?}"), format!("{stmt:#1?}"), "{sql:?}");
        assert!(
            !format!("{stmt:?}").contains('\0'),
            "a raw NUL reached the rendering for {sql:?}"
        );
    }
}

fn first_from_table(stmt: &Statement) -> &TableExpr {
    let StatementKind::Query(query) = &stmt.kind else {
        panic!("a query statement")
    };
    let QueryBody::Primary(QueryPrimary::Select(select)) = &query.query.body else {
        panic!("a select")
    };
    &select.from.as_ref().expect("a FROM clause").table
}

fn first_select_expr(stmt: &Statement) -> &Expr {
    let StatementKind::Query(query) = &stmt.kind else {
        panic!("a query statement")
    };
    let QueryBody::Primary(QueryPrimary::Select(select)) = &query.query.body else {
        panic!("a select")
    };
    match &select.select_list[0] {
        SelectColumn::Expr { expr, .. } => expr,
        other => panic!("an expression column, not {other:?}"),
    }
}

fn assert_debug(node: &impl std::fmt::Debug, expected: &str) {
    assert_eq!(format!("{node:?}"), expected, "the iterative walk");
    assert_eq!(format!("{node:1?}"), expected, "the derive itself");
}

fn assert_debug_pretty(node: &impl std::fmt::Debug, expected: &str) {
    let expected = expected.trim_matches('\n');
    assert_eq!(format!("{node:#?}"), expected, "the iterative walk");
    assert_eq!(format!("{node:#1?}"), expected, "the derive itself");
}

pub(crate) fn assert_debug_pretty_head(node: &impl std::fmt::Debug, expected: &str) {
    let expected = expected.trim_matches('\n');
    let lines = expected.lines().count();
    for rendered in [format!("{node:#?}"), format!("{node:#1?}")] {
        let head: Vec<_> = rendered.lines().take(lines).collect();
        assert_eq!(head.join("\n"), expected);
    }
}

#[test]
fn cloning_and_comparing_reproduce_the_tree_field_for_field() {
    let inputs = [
        "select 1+2+3",
        "select 1<<2<<3",
        "select (x)[0].f[1]",
        "select (1+2)+3",
        "select (x).f(1).g()",
        "select a{b:1}{c:2}",
        "update t set a.(b.c)[0].d = 1 where true",
        "select a and b and c, d or e, f || g || h",
        "select case x when 1 then 2 else 3 end, case when a then b end",
        "select x between 1 and 2, y not in (1, 2), z is not null",
        "select cast(a as int64), safe_cast(b as string), extract(day from d)",
        "select [1, 2], (1, 2), struct(1 as a), interval 3 day",
        "select count(distinct x), sum(y) over (partition by z order by w)",
        "select @p, ?, @@sysvar, b'ab', 'x' 'y', date '2020-01-01'",
        "select exists(select 1), (select 1)",
        "select 1 from a, b join c on true, d",
        "select 1 from a join (b join c using (x)) on true",
        "select 1 from (select 1) s, unnest_placeholder t",
    ];
    for sql in inputs {
        let stmt = parse(sql).unwrap_or_else(|e| panic!("`{sql}`: {e}"));
        let copy = stmt.clone();
        assert_eq!(
            format!("{stmt:?}"),
            format!("{copy:?}"),
            "clone differs from the original for `{sql}`"
        );
        assert!(stmt == copy, "`==` rejects a clone of `{sql}`");
    }
    for (i, a) in inputs.iter().enumerate() {
        for b in &inputs[i + 1..] {
            assert!(
                parse(a).unwrap() != parse(b).unwrap(),
                "`{a}` and `{b}` compare equal"
            );
        }
    }
}

#[test]
fn a_shortened_bytes_literal_cut_inside_a_character_renders_the_cut_as_a_replacement() {
    let sql = format!("SELECT 1 b'{}'", "é".repeat(26));
    let err = bigquerysql::parse(&sql).unwrap_err();
    let message = format!(
        "Syntax error: Expected end of input but got bytes literal b'{}\u{fffd}...'",
        "é".repeat(23)
    );
    assert_eq!(err.message(), message);
    assert_eq!(err.to_string(), format!("{message} at [1:10]"));
    assert_eq!(err.upstream_string(), format!("ERROR: {message} [at 1:10]"));
    assert_eq!(
        err.caret_string(&sql),
        format!("{message} [at 1:10]\n{sql}\n         ^")
    );
}
