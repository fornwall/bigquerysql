#![allow(dead_code)]

use std::time::{Duration, Instant};

pub(crate) const DEFAULT_SECS: f64 = 1.0;

const BATCHES: usize = 9;

const MAX_BATCH: usize = 1 << 20;

const TARGET_BATCH_SECS: f64 = 1e-3;

pub(crate) fn flag(args: &[String], name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).cloned()
}

pub(crate) fn measure(secs: f64, run: impl FnMut()) -> f64 {
    measure_samples::<BATCHES>(secs / BATCHES as f64, run)
}

pub(crate) fn measure_samples<const SAMPLES: usize>(secs: f64, mut run: impl FnMut()) -> f64 {
    const {
        assert!(
            SAMPLES > 0,
            "a median needs at least one sample, and an empty sample array indexes out of bounds"
        );
    }
    let t0 = Instant::now();
    run();
    let one = t0.elapsed().as_secs_f64().max(1e-9);
    let batch = ((TARGET_BATCH_SECS / one) as usize).clamp(1, MAX_BATCH);

    let per_sample = Duration::from_secs_f64(secs);
    let mut times = [0.0f64; SAMPLES];
    for slot in &mut times {
        let deadline = Instant::now() + per_sample;
        let mut reps = 0usize;
        let t0 = Instant::now();
        loop {
            for _ in 0..batch {
                run();
            }
            reps += batch;
            if Instant::now() >= deadline {
                break;
            }
        }
        *slot = t0.elapsed().as_secs_f64() / reps as f64;
    }
    times.sort_unstable_by(f64::total_cmp);
    times[SAMPLES / 2] * 1e9
}
