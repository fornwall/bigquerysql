//! Times each workload, for `scripts/linux-benchmark-ab.py`: its parse, or for the analyzer's
//! workloads the analysis of the parsed statement.
//!
//! usage: time [--only WORKLOAD] [--secs SECONDS]

#[path = "analyze_workloads.rs"]
mod analyze_workloads;
#[path = "parse_workloads.rs"]
mod parse_workloads;

use bigquerysql::{AnalyzeOptions, parse, parse_script};
use std::hint::black_box;
use std::time::Instant;

const SAMPLES: usize = 9;

/// The median nanoseconds `run` takes, from samples that take `seconds` together.
fn median(seconds: f64, mut run: impl FnMut()) -> f64 {
    let started = Instant::now();
    run();
    let once = started.elapsed().as_secs_f64().max(1e-9);
    let batch = (0.001 / once).clamp(1.0, 1e6) as u32;
    let mut samples = [0.0; SAMPLES];
    for sample in &mut samples {
        let started = Instant::now();
        let mut runs = 0;
        while runs == 0 || started.elapsed().as_secs_f64() < seconds / SAMPLES as f64 {
            for _ in 0..batch {
                run();
            }
            runs += batch;
        }
        *sample = started.elapsed().as_nanos() as f64 / f64::from(runs);
    }
    samples.sort_unstable_by(f64::total_cmp);
    samples[SAMPLES / 2]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name| {
        let at = args.iter().position(|arg| arg == name)?;
        args.get(at + 1)
    };
    let only = flag("--only");
    let seconds = flag("--secs").map_or(1.0, |secs| secs.parse().expect("a number of seconds"));
    let time = |name: &str, sql: &str, run: &mut dyn FnMut()| {
        if only.is_none_or(|only| only == name) {
            let ns = median(seconds, run);
            let (bytes, statements) = (sql.len(), sql.matches(';').count().max(1));
            let per_byte = ns / bytes as f64;
            println!("{name:<28} {bytes:>9} {statements:>8} {ns:>12.0} {per_byte:>10.3}");
        }
    };

    println!("workload                         bytes    stmts    median ns    ns/byte");
    for w in parse_workloads::statements() {
        time(w.name, &w.sql, &mut || _ = black_box(parse(&w.sql)));
    }
    for w in parse_workloads::scripts() {
        time(w.name, &w.sql, &mut || _ = black_box(parse_script(&w.sql)));
    }
    let catalog = analyze_workloads::fixtures();
    let options = AnalyzeOptions::default();
    for w in analyze_workloads::runnable(&catalog) {
        let statement = w.parse();
        time(w.name, &w.sql, &mut || {
            _ = black_box(w.resolve(&statement, &catalog, &options));
        });
    }
}
