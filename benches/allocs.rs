//! Pins how often each workload allocates; `cargo test` runs it. A count under its pin passes.

#[path = "analyze_workloads.rs"]
mod analyze_workloads;
#[path = "parse_workloads.rs"]
mod parse_workloads;

use bigquerysql::{AnalyzeOptions, parse, parse_script, service::script::validate};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

struct Counting;

// SAFETY: every call goes to `System` as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds the contract of `dealloc`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        // SAFETY: the caller upholds the contract of `realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The allocations and reallocations of a successful or failing `run`.
fn allocations<T>(run: impl FnOnce() -> bigquerysql::Result<T>, succeeds: bool) -> u64 {
    let before = ALLOCATIONS.load(Relaxed);
    let result = run();
    let count = ALLOCATIONS.load(Relaxed) - before;
    assert_eq!(result.is_ok(), succeeds, "{:?}", result.err());
    count
}

const PARSE_ALLOC_PINS: &[(&str, u64)] = &[
    ("select_small", 24),
    ("select_typical", 82),
    ("corpus_analytic", 91),
    ("analytic_large", 1_260),
    ("analytic_qualify", 1_268),
    ("ddl_heavy", 1_923),
    ("nested_paren_30", 38),
    ("nested_query_126", 761),
    ("graph_exists_42", 394),
    ("in_list_10k", 25),
    ("spine_join_1k", 14_019),
    ("spine_add_100k", 200_004),
    ("script_1k", 18_011),
];

const ANALYZE_ALLOC_PINS: &[(&str, u64)] = &[
    ("select_1", 19),
    ("select_1_from_t", 33),
    ("star_50", 87),
    ("star_200", 241),
    ("star_200_array", 241),
    ("star_200_struct", 441),
    ("star_modifiers_200", 620),
    ("dot_star_modifiers_200", 822),
    ("project_200_cols", 243),
    ("where_200_refs", 453),
    ("where_200_refs_w4000", 4_253),
    ("join_2", 68),
    ("join_8", 180),
    // Counts one less in some runs.
    ("join_32", 605),
    ("union_2", 50),
    ("union_32", 481),
    ("calls_100", 329),
    ("calls_100_col", 545),
    ("array_calls_100", 629),
    ("nested_30", 48),
    ("nested_126", 146),
    ("concat_126", 399),
    ("scalar_subquery_63", 1_098),
    ("group_by_w50", 226),
    ("group_aliases_800", 3_296),
    ("group_ordinals_800", 4_094),
    ("group_exprs_800", 5_685),
    ("order_by_w200", 246),
    ("window_w50_paths", 110),
    ("window_w50_computed", 418),
    ("subquery_nest_10", 349),
    ("correlated_last_refs_w4000", 4_692),
    ("pipe_300_call_tvf", 1_317),
    ("err_unresolved_name", 25),
    ("err_no_matching_signature", 63),
];

const VALIDATE_ALLOC_PINS: &[(&str, u64)] = &[("script_1k", 0), ("script_blocks_200", 2)];

/// Prints each count beside its pin and returns whether all are within them.
fn within_pins(what: &str, pins: &[(&str, u64)], counts: &[(&str, u64)]) -> bool {
    let names = |rows: &[(&str, u64)]| rows.iter().map(|row| row.0.to_string()).collect::<Vec<_>>();
    assert_eq!(
        names(counts),
        names(pins),
        "each workload to {what} has a pin"
    );
    for ((name, count), (_, pin)) in counts.iter().zip(pins) {
        let note = if count > pin { "  too many" } else { "" };
        println!("{what:<9} {name:<28} {count:>7} of {pin:>7}{note}");
    }
    counts.iter().zip(pins).all(|(count, pin)| count.1 <= pin.1)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--list") {
        // cargo-nextest asks for the tests first.
        if !args.iter().any(|arg| arg == "--ignored") {
            println!("allocs: test");
        }
        return;
    }

    let statements = parse_workloads::statements();
    let scripts = parse_workloads::scripts();
    let mut parses = Vec::new();
    for w in &statements {
        parses.push((w.name, allocations(|| parse(&w.sql), true)));
    }
    parses.push((
        scripts[0].name,
        allocations(|| parse_script(&scripts[0].sql), true),
    ));

    let mut validations = Vec::new();
    for w in &scripts {
        let script = parse_script(&w.sql).unwrap();
        validations.push((w.name, allocations(|| validate(&script, &w.sql, &[]), true)));
    }

    let catalog = analyze_workloads::fixtures();
    let options = AnalyzeOptions::default();
    let mut analyses = Vec::new();
    for w in analyze_workloads::runnable(&catalog) {
        let statement = w.parse();
        let succeeds = !w.name.starts_with("err_");
        let count = allocations(|| w.resolve(&statement, &catalog, &options), succeeds);
        analyses.push((w.name, count));
    }

    let within = [
        within_pins("parse", PARSE_ALLOC_PINS, &parses),
        within_pins("analyze", ANALYZE_ALLOC_PINS, &analyses),
        within_pins("validate", VALIDATE_ALLOC_PINS, &validations),
    ];
    assert_eq!(within, [true; 3], "a workload allocates more than its pin");
}
