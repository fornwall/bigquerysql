//! Prints the smallest thread stack, in KiB, on which each phase handles each nesting of
//! `tests/support/nestings.rs` at its full depth, or at the most levels of it that resolve.
//!
//! ```sh
//! cargo run --example stack_probe -- [NESTING [PHASE]]
//! ```
//!
//! The numbers include the start of a thread, and hold for one compiler, target and profile. Add
//! `--config profile.dev.package.bigquerysql.opt-level=0` for those of an unoptimized build.

use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash as _};
use std::mem::forget;
use std::process::{Command, exit};

use bigquerysql::{
    AnalyzeOptions, Column, SimpleCatalog, SimpleTable, Type, analyze, analyze_parsed,
    catalog::SimplePropertyGraph, parse, resolved,
};

#[path = "../tests/support/nestings.rs"]
mod nestings;
#[path = "../tests/support/sink.rs"]
mod sink;
use nestings::{Nesting, nesting, nestings};
use sink::Sink;

const PHASES: [&str; 15] = [
    "parse",
    "parse_error",
    "drop",
    "clone",
    "compare",
    "hash",
    "debug",
    "render",
    "resolve",
    "drop_resolved",
    "clone_resolved",
    "compare_resolved",
    "debug_resolved",
    "render_resolved",
    "validate",
];
const ROOMY_STACK: usize = 256 * 1024 * 1024;
const UNRESOLVABLE: i32 = 2;

type Phase = Box<dyn FnOnce() + Send>;

/// The work of `phase` alone: what it needs is made here, and what it keeps is never dropped.
fn prepare(phase: &str, nesting: Nesting) -> Phase {
    if let Some(phase) = prepare_resolved(phase, nesting) {
        return phase;
    }
    let sql = nesting.sql(nesting.depth);
    let tree = nesting.parse(&sql).unwrap();
    let copy = tree.clone();
    match phase {
        "parse" => Box::new(move || forget(nesting.parse(&sql))),
        "parse_error" => Box::new(move || drop(nesting.parse(&(sql + " )")).unwrap_err())),
        "drop" => Box::new(move || drop(tree)),
        "clone" => Box::new(move || forget((tree.clone(), tree))),
        "compare" => Box::new(move || forget((tree == copy, tree, copy))),
        "hash" => Box::new(move || forget((tree.hash(&mut DefaultHasher::new()), tree))),
        "debug" => Box::new(move || forget((write!(Sink(0), "{tree:?}"), tree))),
        "render" => Box::new(move || forget((tree.debug_string(&sql), tree))),
        _ => panic!("{phase} is not one of {PHASES:?}"),
    }
}

fn prepare_resolved(phase: &str, nesting: Nesting) -> Option<Phase> {
    if phase != "resolve" && phase != "validate" && !phase.ends_with("_resolved") {
        return None;
    }
    let catalog = SimpleCatalog::new()
        .with_property_graph(SimplePropertyGraph::new(["g"]))
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
    let resolved = (1..=nesting.depth).rev().find_map(|levels| {
        let sql = nesting.sql(levels);
        Some((analyze(&sql, &catalog).ok()?, sql))
    });
    let Some((tree, sql)) = resolved else {
        exit(UNRESOLVABLE);
    };
    let copy = tree.clone();
    Some(match phase {
        "resolve" => {
            let parsed = parse(&sql).unwrap();
            let options = AnalyzeOptions::default();
            Box::new(move || {
                forget((analyze_parsed(&parsed, &sql, &catalog, &options), parsed));
            })
        }
        "drop_resolved" => Box::new(move || drop(tree)),
        "clone_resolved" => Box::new(move || forget((tree.clone(), tree))),
        "compare_resolved" => Box::new(move || forget((tree == copy, tree, copy))),
        "debug_resolved" => Box::new(move || forget((write!(Sink(0), "{tree:?}"), tree))),
        "render_resolved" => Box::new(move || {
            forget((tree.statement().write_debug_string(&mut Sink(0)), tree));
        }),
        "validate" => Box::new(move || {
            forget((resolved::validate::validate(tree.statement()), tree));
        }),
        _ => panic!("{phase} is not one of {PHASES:?}"),
    })
}

fn on_a_stack<T: Send + 'static>(bytes: usize, body: impl FnOnce() -> T + Send + 'static) -> T {
    let thread = std::thread::Builder::new().stack_size(bytes);
    thread.spawn(body).unwrap().join().unwrap()
}

/// Whether `phase` survives on a stack of `bytes`, tried in a process of its own because an
/// overflow aborts it. `None` if no level of the nesting resolves.
fn survives(nesting: &str, phase: &str, bytes: usize) -> Option<bool> {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--child", nesting, phase, &bytes.to_string()])
        .output()
        .unwrap();
    match output.status.code() {
        Some(0) => Some(true),
        Some(UNRESOLVABLE) => None,
        None => Some(false),
        Some(_) => panic!(
            "{nesting} {phase}: {}",
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

fn smallest_stack(nesting: &str, phase: &str) -> Option<usize> {
    assert!(survives(nesting, phase, ROOMY_STACK)?);
    let (mut overflows, mut enough) = (0, ROOMY_STACK);
    while enough - overflows > 4096 {
        let middle = overflows.midpoint(enough);
        if survives(nesting, phase, middle)? {
            enough = middle;
        } else {
            overflows = middle;
        }
    }
    Some(enough)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["--child", name, phase, bytes] = args[..] {
        let (nesting, phase) = (nesting(name), phase.to_string());
        let body = on_a_stack(ROOMY_STACK, move || prepare(&phase, nesting));
        return on_a_stack(bytes.parse().unwrap(), body);
    }
    for nesting in
        nestings().filter(|nesting| args.first().is_none_or(|name| *name == nesting.name))
    {
        for phase in PHASES
            .iter()
            .filter(|phase| args.get(1).is_none_or(|only| only == *phase))
        {
            match smallest_stack(nesting.name, phase) {
                Some(bytes) => println!("{}\t{phase}\t{}", nesting.name, bytes / 1024),
                None => println!("{}\t{phase}\tresolves at no depth", nesting.name),
            }
        }
    }
}
