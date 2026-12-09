#![forbid(unsafe_code)]

//! Runs the parser and analyzer tiers and prints a scoreboard.

use std::process::ExitCode;

use bigquerysql_compliance::harness::{report, status};
use bigquerysql_compliance::{analyzer, corpus, parser};

mod cli;

fn main() -> ExitCode {
    run().unwrap_or_else(|why| {
        eprintln!("error: {why}");
        ExitCode::FAILURE
    })
}

fn run() -> Result<ExitCode, String> {
    let cli::Options { update, help } = cli::parse(std::env::args_os().skip(1))?;
    if help {
        println!("{}", cli::HELP);
        return Ok(ExitCode::SUCCESS);
    }

    let parser_committed = status::read_committed(parser::TIER)?;
    let analyzer_committed = status::read_committed(analyzer::TIER)?;
    let parser_pinned = &parser_committed.rows;
    let analyzer_pinned = &analyzer_committed.rows;

    let parser_dir = corpus::testdata_dir(parser::TESTDATA)?;
    let analyzer_dir = corpus::testdata_dir(analyzer::TESTDATA)?;
    let parser_run = parser::Run::scan(&parser_dir);
    let analyzer_run = analyzer::Run::scan(&analyzer_dir);
    let parser_view = status::measured_view(parser_pinned, &parser_run.rows);
    let analyzer_view = status::measured_view(analyzer_pinned, &analyzer_run.rows);

    for (tier, view) in [("Parser", &parser_view), ("Analyzer", &analyzer_view)] {
        println!("{}", report::headline(tier, &status::counts(view)));
    }

    if let Ok(path) = std::env::var("PARSER_GOLDEN_VERIFY_SQL") {
        parser::expectations::write_verify_sql(&parser_run, &path);
    }
    if let Ok(path) = std::env::var("PARSER_GOLDEN_TREE_SQL") {
        parser::expectations::write_tree_sql(&parser_run, &path);
    }
    if std::env::var_os("PARSER_GOLDEN_PRUNE_VERIFIED").is_some() {
        println!("{}", parser::evidence::prune_unused_verified(&parser_run));
    }
    println!("{}", parser::report::summary(&parser_run, &parser_dir));

    if let Ok(path) = std::env::var("ANALYZER_GOLDEN_VERIFY_SQL") {
        analyzer::expectations::write_verify_sql(&analyzer_run, &path);
    }
    println!(
        "{}",
        analyzer::report::summary(&analyzer_run, &analyzer_dir)
    );

    let parser_diff = status::diff(parser_pinned, &parser_run.rows, status::Scope::Whole);
    let analyzer_diff = status::diff(analyzer_pinned, &analyzer_run.rows, status::Scope::Whole);

    if update {
        for (tier, rewritten, diff) in [
            (parser::TIER, &parser_view, &parser_diff),
            (analyzer::TIER, &analyzer_view, &analyzer_diff),
        ] {
            status::write(tier, rewritten)
                .map_err(|e| format!("could not write {}: {e}", tier.path().display()))?;
            println!(
                "\n{} rewritten\n{}",
                tier.path().display(),
                diff.regeneration_summary(tier),
            );
        }
        println!(
            "\n{}",
            parser::expectations::write_overrides(&parser_run.overrides)
        );
        return Ok(ExitCode::SUCCESS);
    }

    // A row-level report says more than the first differing line, so each
    // file's bytes are compared only once its rows agree. Either way the run
    // fails whenever `--update` would change a file.
    let failures = [
        parser_diff
            .failure(parser::TIER)
            .or_else(|| status::unwritten(parser::TIER, &parser_committed.text, &parser_view)),
        parser::report::drift(&parser_run)
            .or_else(|| parser::expectations::overrides_unwritten(&parser_run.overrides)),
        parser::evidence::failure(&parser_run),
        analyzer_diff.failure(analyzer::TIER).or_else(|| {
            status::unwritten(analyzer::TIER, &analyzer_committed.text, &analyzer_view)
        }),
        analyzer::evidence::failure(&analyzer_run),
    ];
    let mut exit = ExitCode::SUCCESS;
    for failure in failures.into_iter().flatten() {
        println!("\n{failure}");
        exit = ExitCode::FAILURE;
    }
    Ok(exit)
}
