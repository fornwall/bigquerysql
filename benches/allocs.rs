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
    ("select_small", 31),
    ("select_typical", 97),
    ("corpus_analytic", 99),
    ("analytic_large", 1_437),
    ("analytic_qualify", 1_446),
    ("ddl_heavy", 2_202),
    ("nested_paren_30", 41),
    ("nested_query_126", 889),
    ("graph_exists_42", 394),
    ("in_list_10k", 10_027),
    ("spine_join_1k", 16_022),
    ("spine_add_100k", 300_005),
    ("script_1k", 23_011),
];

const ANALYZE_ALLOC_PINS: &[(&str, u64)] = &[
    ("select_1", 23),
    ("select_1_from_t", 42),
    ("star_50", 95),
    ("star_200", 255),
    ("star_200_array", 255),
    ("star_200_struct", 455),
    ("star_modifiers_200", 687),
    ("dot_star_modifiers_200", 884),
    ("project_200_cols", 455),
    ("where_200_refs", 477),
    ("where_200_refs_w4000", 4_275),
    ("join_2", 85),
    ("join_8", 216),
    // Counts one less in some runs.
    ("join_32", 729),
    ("union_2", 63),
    ("union_32", 618),
    ("calls_100", 433),
    ("calls_100_col", 661),
    ("array_calls_100", 1_033),
    ("nested_30", 53),
    ("nested_126", 151),
    ("concat_126", 410),
    ("scalar_subquery_63", 1_387),
    ("group_by_w50", 295),
    ("group_aliases_800", 4_119),
    ("group_ordinals_800", 4_919),
    ("group_exprs_800", 6_510),
    ("order_by_w200", 265),
    ("window_w50_paths", 131),
    ("window_w50_computed", 439),
    ("subquery_nest_10", 471),
    ("correlated_last_refs_w4000", 4_937),
    ("pipe_300_call_tvf", 1_346),
    ("pipe_300_call_overloaded_tvf", 1_603),
    ("err_unresolved_name", 21),
    ("err_no_matching_signature", 60),
];

const VALIDATE_ALLOC_PINS: &[(&str, u64)] = &[("script_1k", 5), ("script_blocks_200", 7)];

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
        validations.push((w.name, allocations(|| validate(&script, &w.sql), true)));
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
