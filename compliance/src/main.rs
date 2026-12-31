#![forbid(unsafe_code)]

//! Runs the parser and analyzer tiers and prints a scoreboard.

use std::process::ExitCode;

use bigquerysql_compliance::harness::{outcome::rows, report, status};
use bigquerysql_compliance::{analyzer, parser};

const USAGE: &str = "Usage: bigquerysql-compliance [--update]

Scores the parser and analyzer against the GoogleSQL corpora that scripts/fetch-googlesql.sh fetches,
and fails if a status or reason in data/<tier>/cases.txt changes. --update rewrites these files.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("error: {why}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let update = match &args[..] {
        [] => false,
        [arg] if arg == "--update" => true,
        [arg] if arg == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => return Err(USAGE.to_owned()),
    };

    let parser_run = parser::score();
    let analyzer_run = analyzer::score();
    let mut failures = String::new();
    let mut details = String::new();
    for (tier, evaluations) in [
        (parser::TIER, &parser_run.evaluations),
        (analyzer::TIER, &analyzer_run.evaluations),
    ] {
        let rows = status::regenerate(&status::read(tier)?, &rows(evaluations), None);
        println!("{}", report::headline(tier.name, &status::counts(&rows)));
        details += &report::summary(tier.name, evaluations);
        details += &report::detail(tier.name, evaluations);
        match status::settle(tier, &rows, update) {
            Ok(changes) => details += &changes,
            Err(failure) => failures += &failure,
        }
    }
    println!("{details}");

    if let Ok(path) = std::env::var("PARSER_GOLDEN_VERIFY_SQL") {
        parser_run.write_unverified(&path);
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}
