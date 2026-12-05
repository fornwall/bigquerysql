#[path = "harness.rs"]
mod harness;

#[path = "workloads.rs"]
mod workloads;

#[path = "analyze_workloads.rs"]
mod analyze_workloads;

use std::alloc::{GlobalAlloc, Layout, System};
use std::backtrace::Backtrace;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use harness::flag;
use workloads::Workload;

const PARSE_TABLE: &str = "PARSE_ALLOC_PINS";

const ANALYZE_TABLE: &str = "ANALYZE_ALLOC_PINS";

const VALIDATE_TABLE: &str = "VALIDATE_ALLOC_PINS";

const ARENA_SAMPLE_SECS: f64 = 0.06;

const ARENA_SAMPLES: usize = 5;

static ON: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static REALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
static HIST: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];

static SAMPLE_EVERY: AtomicU64 = AtomicU64::new(0);
static SEQ: AtomicU64 = AtomicU64::new(0);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static SITES: Mutex<Vec<Backtrace>> = Mutex::new(Vec::new());

const ARENA_BYTES: usize = 256 << 20;
static ARENA_ON: AtomicBool = AtomicBool::new(false);
static ARENA_BASE: AtomicUsize = AtomicUsize::new(0);
static ARENA_NEXT: AtomicUsize = AtomicUsize::new(0);
static ARENA_SPILLED: AtomicBool = AtomicBool::new(false);

fn arena_reset() {
    ARENA_NEXT.store(ARENA_BASE.load(Relaxed), Relaxed);
}

fn in_arena(ptr: *mut u8) -> bool {
    let base = ARENA_BASE.load(Relaxed);
    base != 0 && (ptr as usize) >= base && (ptr as usize) < base + ARENA_BYTES
}

fn arena_alloc(layout: Layout) -> Option<*mut u8> {
    let base = ARENA_BASE.load(Relaxed);
    if base == 0 {
        return None;
    }
    let cur = ARENA_NEXT.load(Relaxed);
    let aligned = cur.next_multiple_of(layout.align().max(1));
    let end = aligned.checked_add(layout.size())?;
    if end > base + ARENA_BYTES {
        ARENA_SPILLED.store(true, Relaxed);
        return None;
    }
    ARENA_NEXT.store(end, Relaxed);
    Some(aligned as *mut u8)
}

struct Counting;

impl Counting {
    fn record(size: usize, is_realloc: bool) {
        if !ON.load(Relaxed) || CAPTURING.load(Relaxed) {
            return;
        }
        let every = SAMPLE_EVERY.load(Relaxed);
        if every != 0 && SEQ.fetch_add(1, Relaxed).is_multiple_of(every) {
            CAPTURING.store(true, Relaxed);
            let bt = Backtrace::force_capture();
            if let Ok(mut sites) = SITES.lock() {
                sites.push(bt);
            }
            CAPTURING.store(false, Relaxed);
        }
        if is_realloc {
            REALLOCS.fetch_add(1, Relaxed);
        } else {
            ALLOCS.fetch_add(1, Relaxed);
        }
        BYTES.fetch_add(size as u64, Relaxed);
        HIST[(usize::BITS - 1 - size.max(1).leading_zeros()) as usize].fetch_add(1, Relaxed);
        let live = LIVE.fetch_add(size as u64, Relaxed) + size as u64;
        PEAK.fetch_max(live, Relaxed);
    }

    fn release(size: usize) {
        if ON.load(Relaxed) {
            LIVE.fetch_sub(size as u64, Relaxed);
        }
    }
}

// SAFETY: System handles ordinary allocations. The arena is enabled only during
// this benchmark's single-threaded parse measurements, which drop each parse
// result before resetting it. Its bump cursor produces aligned, disjoint regions;
// individual arena deallocations are deferred until the whole arena is released.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Counting::record(layout.size(), false);
        if ARENA_ON.load(Relaxed)
            && let Some(p) = arena_alloc(layout)
        {
            return p;
        }
        // SAFETY: The GlobalAlloc caller supplies a valid, nonzero allocation layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        Counting::release(layout.size());
        if in_arena(ptr) {
            return;
        }
        // SAFETY: Non-arena allocations come from System. The caller supplies a
        // live allocation and its original layout and relinquishes ownership.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        Counting::release(layout.size());
        Counting::record(new_size, true);
        if in_arena(ptr) {
            let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else {
                return std::ptr::null_mut();
            };
            let Some(fresh) = arena_alloc(new_layout) else {
                return std::ptr::null_mut();
            };
            // SAFETY: The caller's live allocation has layout.size() bytes, and
            // fresh is a disjoint arena region with new_size bytes. The copy is
            // bounded by both regions; the arena is not reset during reallocation.
            unsafe { std::ptr::copy_nonoverlapping(ptr, fresh, layout.size().min(new_size)) };
            return fresh;
        }
        // SAFETY: Non-arena allocations come from System. The caller supplies the
        // live allocation's original layout and a valid, nonzero new size.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

#[derive(Default, Clone, Copy)]
struct Counts {
    allocs: u64,
    reallocs: u64,
    bytes: u64,
    peak: u64,
    live_after: u64,
}

fn count<T>(f: impl FnOnce() -> T) -> (Counts, T) {
    ALLOCS.store(0, Relaxed);
    REALLOCS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    LIVE.store(0, Relaxed);
    PEAK.store(0, Relaxed);
    ON.store(true, Relaxed);
    let out = f();
    let c = Counts {
        allocs: ALLOCS.load(Relaxed),
        reallocs: REALLOCS.load(Relaxed),
        bytes: BYTES.load(Relaxed),
        peak: PEAK.load(Relaxed),
        live_after: LIVE.load(Relaxed),
    };
    ON.store(false, Relaxed);
    (c, out)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("allocs: test");
        }
        return;
    }

    let only = flag(&args, "--only");
    let hist_for = flag(&args, "--hist");
    let under_cargo_bench = args.iter().any(|a| a == "--bench");
    if args.iter().any(|a| a == "--analyze") {
        return assert_pins(&[ANALYZE_TABLE], analyze_table(only.as_deref()));
    }
    let runnable = workloads::runnable();
    if (!under_cargo_bench && args.iter().any(|a| a == "--exact")) || args.is_empty() {
        let mut failures = parse_table(&runnable, only.as_deref());
        failures.extend(analyze_table(only.as_deref()));
        failures.extend(validate_table(only.as_deref()));
        return assert_pins(&[PARSE_TABLE, ANALYZE_TABLE, VALIDATE_TABLE], failures);
    }

    if let Some(name) = flag(&args, "--sites") {
        let every = flag(&args, "--every")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        return sites(&runnable, &name, every);
    }
    if args.iter().any(|a| a == "--arena") {
        return arena_ablation(&runnable, only.as_deref());
    }

    let mut failures = parse_table(&runnable, only.as_deref());
    if let Some(name) = hist_for {
        histogram(&runnable, &name);
    }
    failures.extend(analyze_table(only.as_deref()));
    failures.extend(validate_table(only.as_deref()));
    assert_pins(&[PARSE_TABLE, ANALYZE_TABLE, VALIDATE_TABLE], failures);
}

fn parse_table(runnable: &[Workload], only: Option<&str>) -> Vec<String> {
    println!(
        "{:<17} {:>8} {:>9} {:>9} {:>11} {:>11} {:>9} {:>9} {:>8}",
        "workload",
        "bytes",
        "allocs",
        "reallocs",
        "req bytes",
        "peak live",
        "tree KiB",
        "alloc/KiB",
        "pin"
    );
    println!("{}", "-".repeat(102));
    let mut measured: Vec<(&str, u64)> = Vec::new();
    for w in runnable {
        if only.is_some_and(|o| o != w.name) {
            continue;
        }
        let c = count_workload(w);
        let total = c.allocs + c.reallocs;
        measured.push((w.name, total));
        println!(
            "{:<17} {:>8} {:>9} {:>9} {:>11} {:>11} {:>9.1} {:>9.1} {:>8}",
            w.name,
            w.sql.len(),
            c.allocs,
            c.reallocs,
            c.bytes,
            c.peak,
            c.live_after as f64 / 1024.0,
            c.allocs as f64 / (w.sql.len() as f64 / 1024.0),
            pin_column(PARSE_ALLOC_PINS, w.name, total),
        );
    }
    check_pins(PARSE_TABLE, PARSE_ALLOC_PINS, &measured, only.is_none())
}

fn count_workload(w: &Workload) -> Counts {
    let (c, tree) = count(|| w.run());
    drop(tree);
    c
}

fn histogram(runnable: &[Workload], name: &str) {
    let w = runnable
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no runnable workload named {name}"));
    for h in &HIST {
        h.store(0, Relaxed);
    }
    let c = count_workload(w);
    println!(
        "\nallocation size classes for {name} ({} allocs):",
        c.allocs
    );
    for (k, h) in HIST.iter().enumerate() {
        let n = h.load(Relaxed);
        if n == 0 {
            continue;
        }
        println!(
            "  {:>10} .. {:<10} {:>9}  {:>5.1}%",
            1u64 << k,
            (1u64 << (k + 1)) - 1,
            n,
            n as f64 * 100.0 / (c.allocs + c.reallocs) as f64,
        );
    }
}

fn sites(runnable: &[Workload], name: &str, every: u64) {
    let w = runnable
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no runnable workload named {name}"));
    let (probe, _) = count(|| w.run());
    let total = probe.allocs + probe.reallocs;
    let every = if every > 0 {
        every
    } else {
        (total / 2000).max(1)
    };

    SITES.lock().unwrap().clear();
    SEQ.store(0, Relaxed);
    SAMPLE_EVERY.store(every, Relaxed);
    let (c, tree) = count(|| w.run());
    SAMPLE_EVERY.store(0, Relaxed);
    drop(tree);

    let captured = std::mem::take(&mut *SITES.lock().unwrap());
    if std::env::var_os("ALLOC_SITES_RAW").is_some() {
        for bt in captured.iter().take(3) {
            println!("--- raw backtrace ---\n{bt}");
        }
    }
    let mut by_site: HashMap<String, u64> = HashMap::new();
    let mut by_path: HashMap<String, u64> = HashMap::new();
    for bt in &captured {
        let frames = crate_frames(&format!("{bt}"));
        if frames.is_empty() {
            *by_site.entry("<unsymbolized>".into()).or_default() += 1;
            continue;
        }
        *by_site.entry(frames[0].clone()).or_default() += 1;
        *by_path
            .entry(
                frames
                    .iter()
                    .take(4)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" <- "),
            )
            .or_default() += 1;
    }

    let n = captured.len().max(1) as f64;
    println!(
        "\nallocation sites for {name}: {} allocs + {} reallocs, sampled 1 in {every} \
         ({} samples)\n(each sample stands for ~{:.0} allocations)",
        c.allocs,
        c.reallocs,
        captured.len(),
        total as f64 / n,
    );
    println!("\n-- innermost bigquerysql frame --");
    print_ranked(&by_site, n, total, 25);
    println!("\n-- four-frame paths --");
    print_ranked(&by_path, n, total, 15);
}

fn print_ranked(map: &HashMap<String, u64>, samples: f64, total: u64, limit: usize) {
    let mut rows: Vec<_> = map.iter().collect();
    rows.sort_by_key(|&(k, v)| (std::cmp::Reverse(*v), k.clone()));
    for (name, count) in rows.into_iter().take(limit) {
        println!(
            "{:>6.2}%  ~{:>9.0}  {name}",
            *count as f64 * 100.0 / samples,
            *count as f64 / samples * total as f64,
        );
    }
}

fn crate_frames(rendered: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut sym: Option<String> = None;
    for line in rendered.lines() {
        let line = line.trim();
        if let Some(loc) = line.strip_prefix("at ./src/") {
            if let Some(s) = sym.take() {
                let loc = loc.rsplit_once(':').map_or(loc, |(head, _col)| head);
                out.push(format!("{s} ({loc})"));
            }
            continue;
        }
        let Some((index, rest)) = line.split_once(": ") else {
            sym = None;
            continue;
        };
        if !index.chars().all(|c| c.is_ascii_digit()) {
            sym = None;
            continue;
        }
        let rest = rest.replace("bigquerysql::", "");
        let rest = rest.replace(['<', '>'], "");
        let rest = rest.split("::{closure").next().unwrap_or(&rest).to_string();
        sym = Some(rest);
    }
    out
}

fn arena_ablation(runnable: &[Workload], only: Option<&str>) {
    let layout = Layout::from_size_align(ARENA_BYTES, 64).unwrap();
    // SAFETY: layout has a nonzero size and a valid alignment; failure is checked below.
    let base = unsafe { System.alloc(layout) };
    assert!(!base.is_null(), "could not reserve the arena");
    ARENA_BASE.store(base as usize, Relaxed);

    println!(
        "{:<17} {:>12} {:>12} {:>9}",
        "workload", "system ns", "arena ns", "speedup"
    );
    println!("{}", "-".repeat(54));
    for w in runnable {
        if only.is_some_and(|o| o != w.name) {
            continue;
        }
        let system = time_parse(w, false);
        ARENA_SPILLED.store(false, Relaxed);
        let arena = time_parse(w, true);
        let note = if ARENA_SPILLED.load(Relaxed) {
            "  (arena overflowed — ignore)"
        } else {
            ""
        };
        println!(
            "{:<17} {system:>12.0} {arena:>12.0} {:>8.2}x{note}",
            w.name,
            system / arena,
        );
    }
    ARENA_BASE.store(0, Relaxed);
    // SAFETY: base is the live System allocation made above with this layout.
    // time_parse has dropped every parse result and disabled arena allocation.
    unsafe { System.dealloc(base, layout) };
}

fn time_parse(w: &Workload, arena: bool) -> f64 {
    ARENA_ON.store(arena, Relaxed);
    let ns = harness::measure_samples::<ARENA_SAMPLES>(ARENA_SAMPLE_SECS, || {
        arena_reset();
        drop(std::hint::black_box(w.run()));
    });
    ARENA_ON.store(false, Relaxed);
    ns
}

const PARSE_ALLOC_PINS: &[(&str, u64)] = &[
    ("select_small", 30),
    ("select_typical", 102),
    ("corpus_analytic", 98),
    ("analytic_large", 1_830),
    ("analytic_qualify", 1_840),
    ("ddl_heavy", 3_100),
    ("nested_paren_30", 40),
    ("nested_query_126", 888),
    ("graph_exists_42", 394),
    ("in_list_10k", 10_100),
    ("spine_join_1k", 16_100),
    ("script_1k", 22_100),
    ("spine_add_100k", 300_100),
];

const ANALYZE_ALLOC_PINS: &[(&str, u64)] = &[
    ("select_1", 34),
    ("select_1_from_t", 53),
    ("star_50", 355),
    ("star_200", 285),
    ("star_200_array", 1_285),
    ("star_200_struct", 1_285),
    ("star_modifiers_200", 1_386),
    ("dot_star_modifiers_200", 1_386),
    ("project_200_cols", 485),
    ("where_200_refs", 2_129),
    ("where_200_refs_w4000", 5_479),
    ("join_2", 115),
    ("join_8", 291),
    ("join_32", 956),
    ("union_2", 76),
    ("union_32", 777),
    ("calls_100", 686),
    ("calls_100_col", 1_486),
    ("array_calls_100", 1_886),
    ("nested_30", 125),
    ("nested_126", 164),
    ("concat_126", 424),
    ("scalar_subquery_63", 1468),
    ("group_by_w50", 814),
    ("group_aliases_800", 8_289),
    ("group_ordinals_800", 14_089),
    ("group_exprs_800", 18_989),
    ("order_by_w200", 1_285),
    ("window_w50_paths", 515),
    ("window_w50_computed", 1_544),
    ("subquery_nest_10", 516),
    ("correlated_last_refs_w4000", 5_087),
    ("pipe_300_call_tvf", 2_600),
    ("pipe_300_call_overloaded_tvf", 2_780),
    ("err_unresolved_name", 26),
    ("err_no_matching_signature", 60),
];

fn analyze_table(only: Option<&str>) -> Vec<String> {
    use bigquerysql::AnalyzeOptions;

    let catalog = analyze_workloads::fixtures();
    let options = AnalyzeOptions::default();
    let runnable = analyze_workloads::runnable(&catalog);

    println!(
        "\n{:<26} {:>7} {:>9} {:>9} {:>11} {:>11} {:>9} {:>8}",
        "analyze workload",
        "bytes",
        "allocs",
        "reallocs",
        "req bytes",
        "peak live",
        "tree KiB",
        "pin"
    );
    println!("{}", "-".repeat(97));
    let mut measured: Vec<(&str, u64)> = Vec::new();
    for w in &runnable {
        if only.is_some_and(|o| o != w.name) {
            continue;
        }
        let stmt = w.parse();
        let (c, tree) = count(|| w.resolve(&stmt, &catalog, &options));
        drop(tree);
        let total = c.allocs + c.reallocs;
        measured.push((w.name, total));
        println!(
            "{:<26} {:>7} {:>9} {:>9} {:>11} {:>11} {:>9.1} {:>8}",
            w.name,
            w.sql.len(),
            c.allocs,
            c.reallocs,
            c.bytes,
            c.peak,
            c.live_after as f64 / 1024.0,
            pin_column(ANALYZE_ALLOC_PINS, w.name, total),
        );
    }
    check_pins(ANALYZE_TABLE, ANALYZE_ALLOC_PINS, &measured, only.is_none())
}

const VALIDATE_ALLOC_PINS: &[(&str, u64)] = &[("script_1k", 8), ("script_blocks_200", 10)];

fn validate_table(only: Option<&str>) -> Vec<String> {
    use bigquerysql::{ParsedIn, parse_script, service::script::validate};

    println!(
        "\n{:<26} {:>7} {:>9} {:>9} {:>11} {:>11} {:>8}",
        "validate workload", "bytes", "allocs", "reallocs", "req bytes", "peak live", "pin"
    );
    println!("{}", "-".repeat(87));
    let mut measured: Vec<(&str, u64)> = Vec::new();
    for w in workloads::validated_scripts() {
        if only.is_some_and(|o| o != w.name) {
            continue;
        }
        let script = parse_script(&w.sql)
            .unwrap_or_else(|e| panic!("validate workload {} must parse: {e:?}", w.name));
        let (c, outcome) = count(|| validate(ParsedIn::new(&script, &w.sql)));
        if let Err(e) = outcome {
            panic!("validate workload {} must validate: {e:?}", w.name);
        }
        let total = c.allocs + c.reallocs;
        measured.push((w.name, total));
        println!(
            "{:<26} {:>7} {:>9} {:>9} {:>11} {:>11} {:>8}",
            w.name,
            w.sql.len(),
            c.allocs,
            c.reallocs,
            c.bytes,
            c.peak,
            pin_column(VALIDATE_ALLOC_PINS, w.name, total),
        );
    }
    check_pins(
        VALIDATE_TABLE,
        VALIDATE_ALLOC_PINS,
        &measured,
        only.is_none(),
    )
}

fn pin_of(pins: &[(&str, u64)], name: &str) -> Option<u64> {
    pins.iter().find(|(n, _)| *n == name).map(|&(_, pin)| pin)
}

fn pin_column(pins: &[(&str, u64)], name: &str, total: u64) -> String {
    match pin_of(pins, name) {
        Some(pin) if total > pin => format!("> {pin}!"),
        Some(pin) => format!("{pin}"),
        None => "none!".to_string(),
    }
}

fn check_pins(
    label: &str,
    pins: &[(&str, u64)],
    measured: &[(&str, u64)],
    all_workloads_ran: bool,
) -> Vec<String> {
    let mut failures = Vec::new();
    for &(name, total) in measured {
        match pin_of(pins, name) {
            Some(pin) if total > pin => failures.push(format!(
                "{name}: {total} allocations, pinned at {pin} in {label}"
            )),
            Some(_) => {}
            None => failures.push(format!(
                "{name}: runnable but absent from {label}, so unchecked"
            )),
        }
    }
    if all_workloads_ran {
        for (name, _) in pins {
            if !measured.iter().any(|(m, _)| m == name) {
                failures.push(format!(
                    "{name}: pinned in {label} but never measured — no runnable workload \
                     has that name, so the pin asserts nothing"
                ));
            }
        }
    }
    failures
}

fn assert_pins(tables: &[&str], failures: Vec<String>) {
    println!(
        "\n`pin` is the asserted ceiling on allocs + reallocs ({}).\n\
         Shrinking is free and needs no edit; growth fails this run.",
        tables.join(" and ")
    );
    assert!(
        failures.is_empty(),
        "allocation pins violated:\n  {}",
        failures.join("\n  ")
    );
}
