use std::collections::hash_map::DefaultHasher;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::process::{Command, Output};

use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{
    Analysis, AnalyzeOptions, AnalyzedType, Column, Error, ParsedIn, SimpleCatalog, SimpleTable,
    Type, analyze, analyze_parsed, analyze_type, catalog::SimplePropertyGraph, resolved,
};

#[path = "../tests/support/nestings.rs"]
mod nestings;
use nestings::{NESTINGS, ParseRoot, Parsed};
#[path = "../tests/support/sink.rs"]
mod sink;
use sink::Sink;

const USAGE: &str = "\
stack_probe measures frontend phases in isolated child processes.

    cargo run -p bigquerysql --example stack_probe -- --build-label dev-opt1
    cargo run -p bigquerysql --example stack_probe -- --shape graph_exists_block --phase parse
    stack_probe --shape concat --depth 126 --stack 2097152 --build-label dev-opt0
    stack_probe --stack 2097152 --strict --allow-unavailable --build-label dev-opt0
    stack_probe --list

Output is tab-separated. --depth pins an input boundary across builds; otherwise
the pinned parser boundaries and known graph/hint analysis boundaries are
verified. Other parser/analyzer boundaries are discovered separately. Iterative chains use
fixed input sizes. --stack tests one requested thread size; otherwise the probe
bisects the smallest successful request in 4 KiB steps. Reported numbers include
thread startup, not just frontend frames, and are platform/compiler samples.
--strict requires --stack and exits 1 if any selected phase does not survive.
Unavailable phases also fail unless --allow-unavailable is explicitly supplied;
this never permits SQL refusals or setup rejections at a supplied --depth.
Without --strict, outcome rows are informational, including bisection overflows.

Setup and unrelated destruction run on a separate 256 MiB thread. parse and
resolve retain their outputs; drop, clone, comparison, formatting and validation
are separate phases. analyze includes parsing, resolution and ordinary cleanup.
parse_error adds an unmatched closing parenthesis after a complete input, testing
late parse failure and cleanup. Inputs rejected during setup are reported as such.

--build-label must identify the actual Cargo profile and optimization settings;
these cannot be recovered reliably from a running binary. The workspace dev
profile optimizes bigquerysql at level 1. Override it explicitly to measure
unoptimized consumers. rustc metadata describes the compiler on PATH at run time;
retain the build command alongside results when using a different compiler.
";

const PHASES: &[&str] = &[
    "parse",
    "drop_ast",
    "clone_ast",
    "eq_ast",
    "hash_ast",
    "debug_ast",
    "dump_ast",
    "parse_error",
    "diagnostic",
    "resolve",
    "analyze",
    "analyze_error",
    "drop_resolved",
    "clone_resolved",
    "eq_resolved",
    "debug_resolved",
    "dump_resolved",
    "validate",
];
const ROOMY_STACK: usize = 256 * 1024 * 1024;
const GRANULARITY: usize = 4096;
const SQL_REJECTION: i32 = 70;
const PANIC: i32 = 71;
const SETUP_FAILURE: i32 = 72;
const SETUP_REJECTION: i32 = 73;
const MEASURING: &str = "stack_probe: measuring";

type Body = Box<dyn FnOnce() -> Result<(), Error> + Send>;

struct Shape {
    name: &'static str,
    root: ParseRoot,
    nest: fn(usize) -> String,
    fixed_size: Option<usize>,
    parser_depth: Option<usize>,
}

fn repeated(inner: &str, prefix: &str, suffix: &str, depth: usize) -> String {
    format!(
        "{prefix}{inner}{suffix}",
        prefix = prefix.repeat(depth),
        suffix = suffix.repeat(depth)
    )
}

fn shapes() -> Vec<Shape> {
    let mut shapes: Vec<_> = NESTINGS
        .iter()
        .map(|nesting| {
            assert!(!nesting.guard.is_empty());
            Shape {
                name: nesting.name,
                root: nesting.root,
                nest: nesting.nest,
                fixed_size: None,
                parser_depth: Some(nesting.depth),
            }
        })
        .collect();
    type Builder = (&'static str, fn(usize) -> String);
    let expressions: &[Builder] = &[
        ("concat", |d| repeated("'a'", "CONCAT('x', 'y', ", ")", d)),
        ("array", |d| repeated("1", "[", "][OFFSET(0)]", d)),
        ("cast", |d| repeated("1", "CAST(", " AS INT64)", d)),
        ("not", |d| format!("{}TRUE", "NOT ".repeat(d))),
        ("case", |d| {
            repeated("1", "CASE WHEN TRUE THEN ", " ELSE 0 END", d)
        }),
        ("if", |d| repeated("1", "IF(TRUE, ", ", 0)", d)),
        ("coalesce", |d| repeated("1", "COALESCE(", ", 0)", d)),
        ("struct", |d| repeated("1", "STRUCT(", " AS f).f", d)),
        ("scalar_subquery", |d| repeated("1", "(SELECT ", ")", d)),
        ("mixed_expr", |d| {
            repeated("1", "IF(TRUE, (SELECT CAST(", " AS INT64)), 0)", d)
        }),
        ("mixed_graph", |d| {
            repeated("true", "(SELECT EXISTS { MATCH (a WHERE ", ") })", d)
        }),
    ];
    shapes.extend(expressions.iter().map(|&(name, nest)| Shape {
        name,
        root: ParseRoot::Expression,
        nest,
        fixed_size: None,
        parser_depth: None,
    }));
    shapes.extend([
        Shape {
            name: "struct_type",
            root: ParseRoot::Type,
            nest: |d| repeated("INT64", "STRUCT<f ", ">", d),
            fixed_size: None,
            parser_depth: None,
        },
        Shape {
            name: "subquery",
            root: ParseRoot::Statement,
            nest: |d| repeated("SELECT 1 AS x", "SELECT x FROM (", ")", d),
            fixed_size: None,
            parser_depth: None,
        },
        Shape {
            name: "join",
            root: ParseRoot::Statement,
            nest: |d| {
                let mut sql = String::from("t AS t0");
                for i in 0..d {
                    sql = format!("({sql} JOIN t AS t{} USING (x))", i + 1);
                }
                format!("SELECT 1 FROM {sql}")
            },
            fixed_size: None,
            parser_depth: None,
        },
        Shape {
            name: "union",
            root: ParseRoot::Statement,
            nest: |d| repeated("SELECT 1 AS x", "((", ") UNION ALL (SELECT 1 AS x))", d),
            fixed_size: None,
            parser_depth: None,
        },
        Shape {
            name: "add_chain",
            root: ParseRoot::Expression,
            nest: |d| format!("1{}", " + 1".repeat(d)),
            fixed_size: Some(4096),
            parser_depth: None,
        },
        Shape {
            name: "field_chain",
            root: ParseRoot::Expression,
            nest: |d| format!("x{}", ".f".repeat(d)),
            fixed_size: Some(4096),
            parser_depth: None,
        },
    ]);
    shapes
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("x", Type::Int64),
                Column::new("label", Type::String),
            ],
        ))
}

fn analysis_sql(shape: &Shape, sql: &str) -> Option<String> {
    match shape.root {
        ParseRoot::Statement | ParseRoot::Type => Some(sql.to_owned()),
        ParseRoot::Expression => Some(format!("SELECT {sql}")),
        ParseRoot::Script => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Resolved {
    Statement(Box<Analysis>),
    Type(Box<AnalyzedType>),
}

fn resolve_tree(tree: &Parsed, sql: &str) -> Result<Resolved, Error> {
    match tree {
        Parsed::Statement(tree) => analyze_parsed(
            ParsedIn::new(tree, sql),
            &catalog(),
            &AnalyzeOptions::default(),
        )
        .map(|analysis| Resolved::Statement(Box::new(analysis))),
        Parsed::Type(tree) => analyze_type(ParsedIn::new(tree, sql), &catalog())
            .map(|ty| Resolved::Type(Box::new(ty))),
        Parsed::Expression(_) | Parsed::Script(_) => unreachable!(),
    }
}

fn debug_to_sink(value: &impl std::fmt::Debug) {
    let mut sink = Sink(0);
    write!(sink, "{value:?}").unwrap();
    std::hint::black_box(sink.0);
}

fn phase_body(phase: &str, shape: &Shape, depth: usize) -> Result<Body, Error> {
    let root = shape.root;
    let sql = (shape.nest)(depth);
    if phase == "parse" {
        return Ok(Box::new(move || {
            std::mem::forget(root.parse(&sql)?);
            Ok(())
        }));
    }
    if phase == "parse_error" {
        return Ok(Box::new(move || {
            let error = root
                .parse(&format!("{sql} )"))
                .expect_err("trailing ')' is invalid");
            assert!(matches!(error, Error::Parse { .. }), "{error}");
            std::hint::black_box(error.to_string());
            Ok(())
        }));
    }
    if phase == "diagnostic" {
        let error = root
            .parse(&format!("{sql} )"))
            .expect_err("trailing ')' is invalid");
        return Ok(Box::new(move || {
            std::hint::black_box(error.bigquery_string());
            Ok(())
        }));
    }
    if phase == "analyze_error" {
        assert_eq!(root, ParseRoot::Expression);
        return Ok(Box::new(move || {
            let error = analyze(&format!("SELECT {sql}, missing_column"), &catalog())
                .expect_err("the second column is undefined");
            assert!(
                error
                    .to_string()
                    .contains("Unrecognized name: missing_column"),
                "{error}"
            );
            Ok(())
        }));
    }
    if phase.ends_with("_ast") {
        let tree = root.parse(&sql)?;
        if phase == "drop_ast" {
            return Ok(Box::new(move || {
                drop(tree);
                Ok(())
            }));
        }
        let tree = Box::leak(Box::new(tree));
        return Ok(match phase {
            "clone_ast" => Box::new(move || {
                std::mem::forget(tree.clone());
                Ok(())
            }),
            "eq_ast" => {
                let other = Box::leak(Box::new(tree.clone()));
                Box::new(move || {
                    assert_eq!(tree, other);
                    Ok(())
                })
            }
            "hash_ast" => Box::new(move || {
                let mut hash = DefaultHasher::new();
                tree.hash(&mut hash);
                std::hint::black_box(hash.finish());
                Ok(())
            }),
            "debug_ast" => Box::new(move || {
                debug_to_sink(tree);
                Ok(())
            }),
            "dump_ast" => Box::new(move || {
                let dump = match tree {
                    Parsed::Statement(node) => node.debug_string(&sql),
                    Parsed::Expression(node) => node.debug_string(&sql),
                    Parsed::Script(node) => node.debug_string(&sql),
                    Parsed::Type(node) => node.debug_string(&sql),
                };
                std::hint::black_box(dump);
                Ok(())
            }),
            _ => unreachable!(),
        });
    }
    let sql = analysis_sql(shape, &sql).expect("scripts are parser-only shapes");
    let root = if root == ParseRoot::Expression {
        ParseRoot::Statement
    } else {
        root
    };
    if phase == "analyze" {
        return Ok(Box::new(move || {
            if root == ParseRoot::Statement {
                analyze(&sql, &catalog()).map(drop)
            } else {
                let tree = root.parse(&sql)?;
                resolve_tree(&tree, &sql).map(drop)
            }
        }));
    }
    let tree = Box::leak(Box::new(root.parse(&sql)?));
    if phase == "resolve" {
        return Ok(Box::new(move || {
            std::mem::forget(resolve_tree(tree, &sql)?);
            Ok(())
        }));
    }
    let analysis = resolve_tree(tree, &sql)?;
    if phase == "drop_resolved" {
        return Ok(Box::new(move || {
            drop(analysis);
            Ok(())
        }));
    }
    let analysis: &'static Resolved = Box::leak(Box::new(analysis));
    Ok(match phase {
        "clone_resolved" => Box::new(move || {
            std::mem::forget(analysis.clone());
            Ok(())
        }),
        "eq_resolved" => {
            let other = Box::leak(Box::new(analysis.clone()));
            Box::new(move || {
                assert_eq!(analysis, other);
                Ok(())
            })
        }
        "debug_resolved" => Box::new(move || {
            debug_to_sink(analysis);
            Ok(())
        }),
        "dump_resolved" => Box::new(move || {
            match analysis {
                Resolved::Statement(analysis) => {
                    let mut sink = Sink(0);
                    analysis.statement().write_debug_string(&mut sink).unwrap();
                    std::hint::black_box(sink.0);
                }
                Resolved::Type(analysis) => {
                    std::hint::black_box(analysis.ty.type_name());
                }
            }
            Ok(())
        }),
        "validate" => Box::new(move || {
            match analysis {
                Resolved::Statement(analysis) => {
                    assert!(resolved::validate::validate(analysis.statement()).is_empty());
                }
                Resolved::Type(analysis) => {
                    assert!(analysis.type_parameters.is_compatible_with(&analysis.ty));
                }
            }
            Ok(())
        }),
        _ => unreachable!(),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Probe {
    Survived,
    Rejected(String),
    Overflow,
    Panic(String),
    SetupFailure(String),
    SetupRejected(String),
    Crash(String),
}

fn classify(output: Output) -> Probe {
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    match output.status.code() {
        Some(0) => Probe::Survived,
        Some(SQL_REJECTION) => Probe::Rejected(stderr),
        Some(PANIC) => Probe::Panic(stderr),
        Some(SETUP_FAILURE) => Probe::SetupFailure(stderr),
        Some(SETUP_REJECTION) => Probe::SetupRejected(stderr),
        _ if stderr.contains(MEASURING) && stderr.contains("has overflowed its stack") => {
            Probe::Overflow
        }
        _ => Probe::Crash(format!("{}: {stderr}", output.status)),
    }
}

fn probe(me: &Path, phase: &str, shape: &str, depth: usize, stack: usize) -> Probe {
    let output = Command::new(me)
        .args([
            "--child",
            phase,
            shape,
            &depth.to_string(),
            &stack.to_string(),
        ])
        .output()
        .expect("probe child starts");
    classify(output)
}

fn boundary(me: &Path, phase: &str, shape: &Shape) -> Option<usize> {
    let pinned = phase == "parse"
        || phase == "analyze"
            && (shape.name.starts_with("resolved_graph_") || shape.name == "function_hint");
    if pinned && let Some(depth) = shape.parser_depth {
        assert_eq!(
            probe(me, phase, shape.name, depth, ROOMY_STACK),
            Probe::Survived,
            "{}: the baseline {phase} boundary must remain accepted",
            shape.name
        );
        if phase == "parse" {
            assert!(
                matches!(probe(me, phase, shape.name, depth + 1, ROOMY_STACK),
            Probe::Rejected(error) if error.contains("input nests deeper than 128 levels")),
                "the next depth must reach the logical guard"
            );
        }
        return Some(depth);
    }
    if phase == "parse"
        && let Some(size) = shape.fixed_size
    {
        return Some(size);
    }
    let accepts = |depth| match probe(me, phase, shape.name, depth, ROOMY_STACK) {
        Probe::Survived => true,
        Probe::Rejected(_) => false,
        other => panic!(
            "boundary probe failed: {} {phase} {depth}: {other:?}",
            shape.name
        ),
    };
    if !accepts(1) {
        return None;
    }
    let mut lo = 1;
    let mut hi = 2;
    while accepts(hi) {
        lo = hi;
        hi *= 2;
        assert!(
            hi <= 4096,
            "{} needs a fixed size, not depth bisection",
            shape.name
        );
    }
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if accepts(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(lo)
}

fn smallest_stack(
    me: &Path,
    phase: &str,
    shape: &str,
    depth: usize,
) -> Result<usize, (usize, Probe)> {
    let mut hi = ROOMY_STACK;
    let mut lo = 0;
    match probe(me, phase, shape, depth, hi) {
        Probe::Survived => (),
        other => return Err((hi, other)),
    }
    while hi - lo > GRANULARITY {
        let mid = lo + (hi - lo) / 2;
        match probe(me, phase, shape, depth, mid) {
            Probe::Survived => hi = mid,
            Probe::Overflow => lo = mid,
            other => return Err((mid, other)),
        }
    }
    Ok(hi)
}

fn run_child(args: &[String]) -> i32 {
    let phase = args[1].clone();
    let shape = shapes()
        .into_iter()
        .find(|shape| shape.name == args[2])
        .expect("known shape");
    let depth = args[3].parse().expect("numeric depth");
    let stack = args[4].parse().expect("numeric stack size");
    let setup = std::thread::Builder::new()
        .stack_size(ROOMY_STACK)
        .spawn(move || phase_body(&phase, &shape, depth));
    let body = match setup {
        Ok(thread) => match thread.join() {
            Ok(Ok(body)) => body,
            Ok(Err(error)) => {
                eprintln!("setup rejected {:?}: {error}", error.kind());
                return SETUP_REJECTION;
            }
            Err(_) => return SETUP_FAILURE,
        },
        Err(error) => {
            eprintln!("setup thread: {error}");
            return SETUP_FAILURE;
        }
    };
    eprintln!("{MEASURING}");
    match std::thread::Builder::new().stack_size(stack).spawn(body) {
        Ok(thread) => match thread.join() {
            Ok(Ok(())) => 0,
            Ok(Err(error)) => {
                eprintln!("rejected {:?}: {error}", error.kind());
                SQL_REJECTION
            }
            Err(_) => PANIC,
        },
        Err(error) => {
            eprintln!("measured thread: {error}");
            SETUP_FAILURE
        }
    }
}

fn outcome(probe: &Probe) -> (&'static str, &str) {
    match probe {
        Probe::Survived => ("survived", ""),
        Probe::Rejected(error) => ("rejected", error),
        Probe::Overflow => ("stack_overflow", ""),
        Probe::Panic(error) => ("panic", error),
        Probe::SetupFailure(error) => ("setup_failure", error),
        Probe::SetupRejected(error) => ("setup_rejected", error),
        Probe::Crash(error) => ("crash", error),
    }
}

fn uses_parser_boundary(phase: &str) -> bool {
    phase.ends_with("_ast") || phase.starts_with("parse") || phase == "diagnostic"
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{USAGE}");
        return;
    }
    if args.first().is_some_and(|arg| arg == "--child") {
        std::process::exit(run_child(&args));
    }
    let value = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .map(|i| args.get(i + 1).expect("flag needs a value").as_str())
    };
    let only_shape = value("--shape");
    let only_phase = value("--phase");
    let fixed_depth: Option<usize> = value("--depth").map(|v| v.parse().expect("numeric depth"));
    let fixed_stack: Option<usize> =
        value("--stack").map(|v| v.parse().expect("numeric stack size"));
    let strict = args.iter().any(|arg| arg == "--strict");
    let allow_unavailable = args.iter().any(|arg| arg == "--allow-unavailable");
    assert!(
        !strict || fixed_stack.is_some(),
        "--strict requires --stack"
    );
    assert!(
        !allow_unavailable || strict,
        "--allow-unavailable requires --strict"
    );
    let build_label = value("--build-label").unwrap_or("unrecorded");
    assert!(
        only_phase.is_none_or(|p| PHASES.contains(&p)),
        "unknown phase"
    );
    let shapes = shapes();
    assert!(
        only_shape.is_none_or(|name| shapes.iter().any(|s| s.name == name)),
        "unknown shape"
    );
    if args.iter().any(|arg| arg == "--list") {
        for shape in shapes {
            println!("{}\t{:?}\t{:?}", shape.name, shape.root, shape.fixed_size);
        }
        return;
    }
    println!(
        "# build_label={build_label} arch={} os={} debug_assertions={}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        cfg!(debug_assertions)
    );
    if let Ok(output) = Command::new("rustc").arg("-vV").output() {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            println!("# runtime_rustc {line}");
        }
    }
    println!("shape\tphase\tdepth\trequested_stack\toutcome\tdetail");
    let me = std::env::current_exe().expect("probe executable has a path");
    let mut failed = false;
    for shape in shapes {
        if only_shape.is_some_and(|name| name != shape.name) {
            continue;
        }
        let parser_depth = fixed_depth.or_else(|| boundary(&me, "parse", &shape));
        let needs_resolution = only_phase.is_none_or(|phase| !uses_parser_boundary(phase));
        let resolver_depth = if needs_resolution && analysis_sql(&shape, "").is_some() {
            fixed_depth.or_else(|| boundary(&me, "analyze", &shape))
        } else {
            None
        };
        for &phase in PHASES {
            if only_phase.is_some_and(|only| only != phase) {
                continue;
            }
            let unavailable = if phase == "analyze_error" && shape.root != ParseRoot::Expression {
                Some("analyze_error requires an expression shape")
            } else {
                None
            };
            let depth = if uses_parser_boundary(phase) {
                parser_depth
            } else {
                resolver_depth
            };
            if let Some(reason) =
                unavailable.or_else(|| depth.is_none().then_some("no accepted input at depth 1"))
            {
                println!("{}\t{phase}\t-\t-\tunavailable\t{reason}", shape.name);
                failed |= !allow_unavailable;
                continue;
            }
            let depth = depth.expect("an available phase has an input depth");
            let (stack, result) = if let Some(stack) = fixed_stack {
                (stack, probe(&me, phase, shape.name, depth, stack))
            } else {
                match smallest_stack(&me, phase, shape.name, depth) {
                    Ok(stack) => (stack, Probe::Survived),
                    Err(result) => result,
                }
            };
            failed |= result != Probe::Survived;
            let (outcome, detail) = outcome(&result);
            println!(
                "{}\t{phase}\t{depth}\t{stack}\t{outcome}\t{}",
                shape.name,
                detail.replace(['\n', '\t', '\r'], " ")
            );
        }
    }
    if strict && failed {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn output(status: i32, stderr: &str) -> Output {
        use std::os::unix::process::ExitStatusExt as _;
        Output {
            status: std::process::ExitStatus::from_raw(status),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_abnormal_exit_is_only_an_overflow_with_a_measured_thread_diagnostic() {
        assert_eq!(
            classify(output(
                6,
                "stack_probe: measuring\nthread '<unnamed>' has overflowed its stack"
            )),
            Probe::Overflow
        );
        assert!(matches!(
            classify(output(6, "thread '<unnamed>' has overflowed its stack")),
            Probe::Crash(_)
        ));
        assert!(matches!(classify(output(11, MEASURING)), Probe::Crash(_)));
        assert!(matches!(
            classify(output(101 << 8, "panic")),
            Probe::Crash(_)
        ));
        assert!(matches!(
            classify(output(PANIC << 8, "panic")),
            Probe::Panic(_)
        ));
        assert!(matches!(
            classify(output(SQL_REJECTION << 8, "refused")),
            Probe::Rejected(_)
        ));
        assert!(matches!(
            classify(output(SETUP_FAILURE << 8, "spawn failed")),
            Probe::SetupFailure(_)
        ));
        assert!(matches!(
            classify(output(SETUP_REJECTION << 8, "invalid input")),
            Probe::SetupRejected(_)
        ));
    }
}
