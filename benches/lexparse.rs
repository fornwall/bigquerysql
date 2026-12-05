#[path = "harness.rs"]
mod harness;

#[path = "workloads.rs"]
mod workloads;

use std::hint::black_box;
use std::time::{Duration, Instant};

use harness::{DEFAULT_SECS, flag};
use workloads::Workload;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let only = flag(&args, "--only");
    let secs = flag(&args, "--secs")
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_SECS);

    if let Some(name) = flag(&args, "--profile") {
        return profile(&name, secs);
    }
    if args.iter().any(|a| a == "--check") {
        return check();
    }

    let runnable = workloads::runnable();
    if args.iter().any(|a| a == "--split") {
        return split(&runnable, secs, only.as_deref());
    }
    if args.iter().any(|a| a == "--scale") {
        return scale(secs);
    }
    if args.iter().any(|a| a == "--drop") {
        return drop_share(&runnable, secs, only.as_deref());
    }
    println!(
        "{:<17} {:>9} {:>8} {:>12} {:>10} {:>10}",
        "workload", "bytes", "stmts", "median ns", "MB/s", "ns/byte"
    );
    println!("{}", "-".repeat(70));
    for w in runnable {
        if only.as_deref().is_some_and(|o| o != w.name) {
            continue;
        }
        let ns = measure(&w, secs);
        let bytes = w.sql.len() as f64;
        println!(
            "{:<17} {:>9} {:>8} {:>12.0} {:>10.1} {:>10.3}",
            w.name,
            w.sql.len(),
            w.statements(),
            ns,
            bytes / ns * 1e3,
            ns / bytes,
        );
    }
}

fn check() {
    let mut bad = 0;
    for w in workloads::all() {
        let outcome = match w.try_run() {
            Ok(_) => "ok".to_string(),
            Err(e) => {
                bad += 1;
                format!("REGRESSED: {e}")
            }
        };
        println!("{:<17} {outcome}", w.name);
    }
    if bad > 0 {
        std::process::exit(1);
    }
}

fn scale(secs: f64) {
    println!(
        "{:<12} {:>9} {:>10} {:>12} {:>12}",
        "shape", "n", "bytes", "median ns", "ns/term"
    );
    println!("{}", "-".repeat(60));
    let mut last_family = "";
    for (family, n, w) in workloads::scaling() {
        if !last_family.is_empty() && family != last_family {
            println!();
        }
        last_family = family;
        let ns = measure(&w, secs);
        println!(
            "{family:<12} {n:>9} {:>10} {ns:>12.0} {:>12.2}",
            w.sql.len(),
            ns / n as f64,
        );
    }
}

fn drop_share(runnable: &[Workload], secs: f64, only: Option<&str>) {
    println!(
        "{:<17} {:>12} {:>12} {:>9}",
        "workload", "total ns", "drop ns", "drop %"
    );
    println!("{}", "-".repeat(54));
    for w in runnable {
        if only.is_some_and(|o| o != w.name) {
            continue;
        }
        let total = measure(w, secs);
        let mut accumulated = Duration::ZERO;
        let mut reps = 0u64;
        let deadline = Instant::now() + Duration::from_secs_f64(secs / 3.0);
        while Instant::now() < deadline {
            let tree = w.run();
            let t0 = Instant::now();
            drop(tree);
            accumulated += t0.elapsed();
            reps += 1;
        }
        let d = accumulated.as_secs_f64() / reps as f64 * 1e9;
        println!(
            "{:<17} {total:>12.0} {d:>12.0} {:>8.0}%",
            w.name,
            d / total * 100.0
        );
    }
    println!(
        "\nThe drop column carries ~40 ns of clock overhead; below a microsecond\n\
         of total, read it as an order of magnitude rather than a percentage."
    );
}

fn split(runnable: &[Workload], secs: f64, only: Option<&str>) {
    println!(
        "{:<17} {:>12} {:>12} {:>12} {:>8}",
        "workload", "lex+parse ns", "lex-only ns", "parse ns", "lex %"
    );
    println!("{}", "-".repeat(66));
    for w in runnable {
        if only.is_some_and(|o| o != w.name) {
            continue;
        }
        let lex_only = Workload {
            name: w.name,
            sql: format!(") {}", w.sql),
            root: w.root,
        };
        assert!(
            lex_only.try_run().is_err(),
            "the `)` prefix must make {} a parse error at the first token",
            w.name
        );
        let whole = measure(w, secs);
        let lex = measure_err(&lex_only, secs);
        println!(
            "{:<17} {whole:>12.0} {lex:>12.0} {:>12.0} {:>7.0}%",
            w.name,
            whole - lex,
            lex / whole * 100.0,
        );
    }
    println!(
        "\n`lex-only` also carries the `Vec<Token>` build and drop and one error\n\
         construction, so it is an upper bound on the lexer's own share."
    );
}

fn measure_err(w: &Workload, secs: f64) -> f64 {
    harness::measure(secs, || {
        black_box(w.try_run().is_err());
    })
}

fn measure(w: &Workload, secs: f64) -> f64 {
    harness::measure(secs, || {
        black_box(w.run());
    })
}

fn profile(name: &str, secs: f64) {
    let w = workloads::runnable()
        .into_iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no runnable workload named {name}"));
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    let mut reps = 0u64;
    while Instant::now() < deadline {
        for _ in 0..64 {
            black_box(w.run());
        }
        reps += 64;
    }
    eprintln!("{name}: {reps} reps over {secs}s");
}
