#![forbid(unsafe_code)]

//! Runs the parser and analyzer tiers and prints a scoreboard.

use std::process::ExitCode;

use bigquerysql_compliance::harness::status::{self, Scope};
use bigquerysql_compliance::harness::{outcome::Evaluations, report};
use bigquerysql_compliance::{analyzer, corpus, parser};

const HELP: &str = "Usage: bigquerysql-compliance [--update]

Score the parser and analyzer against the GoogleSQL corpora. Normal runs are
offline.

  --update     Rewrite data/<tier>/cases.txt with this run's statuses and
               reasons, for review.
  -h, --help   Show this help.

Any status or reason change makes a normal run fail, including improvements,
as does a committed file that is not byte for byte what --update writes.
Fetch the corpora first with scripts/fetch-googlesql.sh.";

fn main() -> ExitCode {
    run().unwrap_or_else(|why| {
        eprintln!("error: {why}");
        ExitCode::FAILURE
    })
}

fn run() -> Result<ExitCode, String> {
    let mut update = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--update") => update = true,
            Some("-h" | "--help") => {
                println!("{HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            Some(arg) => return Err(format!("unexpected argument {arg:?}; use --help for usage")),
            None => return Err(format!("argument {arg:?} is not valid UTF-8")),
        }
    }
    let export = |variable: &str, write: &dyn Fn(&str)| {
        if let Ok(path) = std::env::var(variable) {
            write(&path);
        }
    };

    let parser_dir = corpus::testdata_dir(parser::TESTDATA)?;
    let analyzer_dir = corpus::testdata_dir(analyzer::TESTDATA)?;
    let parser_run = parser::score();
    let analyzer_run = analyzer::score();
    let tiers: [(_, _, &Evaluations, _); 2] = [
        (
            parser::TIER,
            parser_dir,
            &parser_run.evaluations,
            parser_run.rows(),
        ),
        (
            analyzer::TIER,
            analyzer_dir,
            &analyzer_run.evaluations,
            analyzer_run.rows(),
        ),
    ];

    let mut failures = Vec::new();
    let mut details = String::new();
    for (tier, dir, evaluations, measured) in tiers {
        let committed = status::read_committed(tier)?;
        let rows = status::regenerate(&committed.rows, &measured, Scope::Whole);
        println!("{}", report::headline(tier.name, &status::counts(&rows)));
        details += &report::summary(tier.name, &dir, evaluations);
        details += &report::detail(tier.name, evaluations);
        if update {
            let path = tier.path();
            status::write(tier, &rows)
                .map_err(|e| format!("could not write {}: {e}", path.display()))?;
            let changes = status::changes(&committed.rows, &rows);
            details += &format!("\n{} rewritten\n{changes}", path.display());
        } else {
            failures.extend(status::failure(tier, &committed, &rows));
        }
    }
    println!("{details}\n{}", analyzer::report::worklists(&analyzer_run));

    export("PARSER_GOLDEN_VERIFY_SQL", &|path| {
        parser::expectations::write_verify_sql(&parser_run, path);
    });
    export("PARSER_GOLDEN_TREE_SQL", &|path| {
        parser::expectations::write_tree_sql(&parser_run, path);
    });
    export("PARSER_GOLDEN_PRUNE_VERIFIED", &|_| {
        println!("{}", parser::evidence::prune_unused_verified(&parser_run));
    });
    export("PARSER_GOLDEN_BY_BUCKET", &|filter| {
        for (key, entry) in &parser_run.overrides {
            if entry.why.contains(filter) {
                println!("{}: {key}", entry.why);
            }
        }
    });
    export("ANALYZER_GOLDEN_VERIFY_SQL", &|path| {
        analyzer::expectations::write_verify_sql(&analyzer_run, path);
    });

    if update {
        parser::expectations::write_overrides(&parser_run)
            .map_err(|e| format!("could not write the parser overrides: {e}"))?;
        return Ok(ExitCode::SUCCESS);
    }
    failures.extend(parser::expectations::failure(&parser_run));
    failures.extend(parser::evidence::failure(&parser_run));
    failures.extend(analyzer::evidence::failure(&analyzer_run));
    for failure in &failures {
        println!("\n{failure}");
    }
    Ok(if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
