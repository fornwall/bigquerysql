#[path = "harness.rs"]
mod harness;

#[path = "analyze_workloads.rs"]
mod analyze_workloads;

use std::hint::black_box;
use std::time::{Duration, Instant};

use analyze_workloads::{Expect, Workload, fixtures};
use bigquerysql::{AnalyzeOptions, SimpleCatalog, catalog::Table as _};
use harness::{DEFAULT_SECS, flag, measure};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let only = flag(&args, "--only");
    let secs = flag(&args, "--secs")
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_SECS);

    if let Some(n) = flag(&args, "--join-scale") {
        let n = n
            .parse()
            .unwrap_or_else(|_| panic!("--join-scale needs a positive integer, got {n:?}"));
        return join_scale(n, secs);
    }

    if let Some(n) = flag(&args, "--catalog-scale") {
        let n = n
            .parse()
            .unwrap_or_else(|_| panic!("--catalog-scale needs a positive integer, got {n:?}"));
        return catalog_scale(n, secs);
    }

    if let Some(n) = flag(&args, "--templated-scale") {
        let n = n.parse().unwrap_or_else(|_| {
            panic!("--templated-scale needs an integer greater than 1, got {n:?}")
        });
        return templated_scale(n, secs);
    }

    if let Some(n) = flag(&args, "--with-scale") {
        let n = n
            .parse()
            .unwrap_or_else(|_| panic!("--with-scale needs a positive integer, got {n:?}"));
        return with_scale(n, secs);
    }

    if let Some(n) = flag(&args, "--set-operation-scale") {
        let n = n.parse().unwrap_or_else(|_| {
            panic!("--set-operation-scale needs a positive integer, got {n:?}")
        });
        return set_operation_scale(n, secs);
    }

    if let Some(n) = flag(&args, "--pipe-list-scale") {
        let n = n
            .parse()
            .unwrap_or_else(|_| panic!("--pipe-list-scale needs a positive integer, got {n:?}"));
        return pipe_list_scale(n, secs);
    }

    if let Some(name) = flag(&args, "--profile") {
        return profile(&name, secs);
    }
    let catalog = fixtures();
    if args.iter().any(|a| a == "--check") {
        return check(&catalog);
    }
    if args.iter().any(|a| a == "--resolve-only") {
        return resolve_only(&catalog, only.as_deref(), secs);
    }

    embedder_costs(secs);

    let options = AnalyzeOptions::default();
    let runnable = analyze_workloads::runnable(&catalog);
    println!(
        "{:<26} {:>7} {:>11} {:>11} {:>9}",
        "workload", "bytes", "parse us", "analyze us", "ratio"
    );
    println!("{}", "-".repeat(69));
    for w in &runnable {
        if only.as_deref().is_some_and(|o| o != w.name) {
            continue;
        }
        let parse = measure(secs, || {
            black_box(bigquerysql::parse(&w.sql).is_ok());
        });
        let stmt = w.parse();
        let analyze = measure(secs, || {
            black_box(w.resolve(&stmt, &catalog, &options).is_ok());
        });
        println!(
            "{:<26} {:>7} {:>11.3} {:>11.3} {:>8.1}x",
            w.name,
            w.sql.len(),
            parse / 1e3,
            analyze / 1e3,
            analyze / parse,
        );
    }
    println!(
        "\nBoth time columns exclude the other: `parse` is lex+parse, `analyze` is\n\
         resolution over an already-parsed tree. The last two rows are analysis\n\
         *errors* on purpose — see analyze_workloads.rs's `Expect::Rejects`."
    );
}

fn resolve_only(catalog: &SimpleCatalog, only: Option<&str>, secs: f64) {
    let options = AnalyzeOptions::default();
    println!("workload bytes stmts median_ns ns_per_byte");
    for workload in analyze_workloads::runnable(catalog) {
        if only.is_some_and(|name| name != workload.name) {
            continue;
        }
        let parsed = workload.parse();
        let ns = measure(secs, || {
            black_box(workload.resolve(&parsed, catalog, &options).is_ok());
        });
        println!(
            "{} {} 1 {ns:.0} {:.3}",
            workload.name,
            workload.sql.len(),
            ns / workload.sql.len() as f64,
        );
    }
}

fn join_scale(n: usize, secs: f64) {
    assert!(n > 0, "--join-scale must be greater than zero");
    let sql = analyze_workloads::alias_joins(n);
    scale_row(&fixtures(), "join_scale", sql, Expect::Resolves, secs);
}

fn catalog_scale(n: usize, secs: f64) {
    assert!(n > 0, "--catalog-scale must be greater than zero");
    let catalog = analyze_workloads::numbered_table_catalog(n);
    let sql = analyze_workloads::numbered_table_from(n);
    scale_row(&catalog, "catalog_scale", sql, Expect::Resolves, secs);
}

fn templated_scale(n: usize, secs: f64) {
    assert!(n > 1, "--templated-scale must be greater than one");
    let sql = analyze_workloads::templated_distinct_structs(n);
    scale_row(&fixtures(), "templated_scale", sql, Expect::Resolves, secs);
}

fn with_scale(n: usize, secs: f64) {
    assert!(n > 0, "--with-scale must be greater than zero");
    let catalog = fixtures();
    for (name, sql) in [
        ("with_width", analyze_workloads::with_width(n)),
        (
            "from_subquery_width",
            analyze_workloads::from_subquery_width(n),
        ),
        ("with_chain", analyze_workloads::with_chain(n)),
    ] {
        scale_row(&catalog, name, sql, Expect::Resolves, secs);
    }
}

/// Matching columns by name should stay linear: compare a run at `n` with one at `10 * n`.
fn set_operation_scale(n: usize, secs: f64) {
    assert!(n > 0, "--set-operation-scale must be greater than zero");
    let catalog = fixtures();
    for (name, operator) in [
        ("union_all_width", "UNION ALL"),
        ("union_by_name_width", "UNION ALL BY NAME"),
        ("full_union_by_name_width", "FULL UNION ALL BY NAME"),
        ("union_corresponding_width", "UNION ALL CORRESPONDING"),
    ] {
        let sql = analyze_workloads::reversed_set_operation(operator, n);
        scale_row(&catalog, name, sql, Expect::Resolves, secs);
    }
}

/// Pipe column lists should stay linear: compare a run at `n` with one at `10 * n`.
fn pipe_list_scale(n: usize, secs: f64) {
    assert!(n > 1, "--pipe-list-scale must be greater than one");
    let catalog = fixtures();
    for (name, operator) in [
        ("pipe_drop_width", "DROP"),
        ("pipe_rename_width", "RENAME"),
        ("pipe_set_width", "SET"),
    ] {
        let sql = analyze_workloads::pipe_column_list(operator, n);
        scale_row(&catalog, name, sql, Expect::Resolves, secs);
    }
}

fn scale_row(catalog: &SimpleCatalog, name: &'static str, sql: String, expect: Expect, secs: f64) {
    let options = AnalyzeOptions::default();
    let w = Workload { name, sql, expect };
    let stmt = w.parse();
    match (expect, w.resolve(&stmt, catalog, &options)) {
        (Expect::Resolves, Err(e)) => panic!("{name} must resolve: {e}"),
        (Expect::Rejects, Ok(_)) => panic!("{name} must not resolve"),
        (Expect::Resolves, Ok(_)) | (Expect::Rejects, Err(_)) => {}
    }
    let analyze = measure(secs, || {
        black_box(w.resolve(&stmt, catalog, &options).is_ok());
    });
    println!(
        "{:<26} {:>7} {:>11} {:>11} {:>9} {:>9}",
        name,
        w.sql.len(),
        1,
        analyze.round() as u64,
        0,
        0,
    );
}

fn embedder_costs(secs: f64) {
    let build_catalog = measure(secs / 4.0, || {
        black_box(fixtures());
    });
    let catalog = fixtures();
    let columns: usize = catalog.tables().map(|t| t.columns().len()).sum();
    println!(
        "one-time embedder costs (not charged to any workload below):\n  \
         {:<26} {:>11.3} us  ({} tables, {columns} columns)\n",
        "fixture catalog",
        build_catalog / 1e3,
        catalog.tables().count(),
    );
}

fn check(catalog: &SimpleCatalog) {
    let options = AnalyzeOptions::default();
    let mut bad = 0;
    for w in analyze_workloads::all() {
        let stmt = w.parse();
        let outcome = match (w.expect, w.resolve(&stmt, catalog, &options)) {
            (Expect::Resolves, Ok(_)) => "ok".to_string(),
            (Expect::Resolves, Err(e)) => {
                bad += 1;
                format!("REGRESSED: {e}")
            }
            (Expect::Rejects, Err(e)) => format!("rejects, as expected: {e}"),
            (Expect::Rejects, Ok(_)) => {
                bad += 1;
                "RESOLVES: marked Expect::Rejects and no longer errors".to_string()
            }
        };
        println!("{:<26} {outcome}", w.name);
    }
    if bad > 0 {
        std::process::exit(1);
    }
}

fn profile(name: &str, secs: f64) {
    let catalog = fixtures();
    let options = AnalyzeOptions::default();
    let w: Workload = analyze_workloads::runnable(&catalog)
        .into_iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no runnable analyze workload named {name}"));
    let stmt = w.parse();
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    let mut reps = 0u64;
    while Instant::now() < deadline {
        for _ in 0..64 {
            black_box(w.resolve(&stmt, &catalog, &options).is_ok());
        }
        reps += 64;
    }
    eprintln!("{name}: {reps} reps over {secs}s");
}
