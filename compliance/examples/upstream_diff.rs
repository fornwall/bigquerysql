#![forbid(unsafe_code)]

//! Compares our parse trees or resolved trees with googlesql-frontend's.

use std::collections::BTreeMap;
use std::io::Read;
use std::process::ExitCode;

use bigquerysql_compliance::harness::report::diff_block;
use bigquerysql_compliance::parser::corpus::Root;
use bigquerysql_compliance::parser::outcome::parse_as_googlesql_frontend;
use bigquerysql_compliance::reference::catalog::sample_catalog;
use bigquerysql_compliance::reference::dump::upstream_error;
use bigquerysql_compliance::reference::googlesql_frontend::{Client, compare, resolved_tree};

const USAGE: &str = "\
usage: upstream_diff [--expression|--script|--type|--multiple|--resolve] [--show]
                     (--cases <file>|- | <sql>)";

fn read(path: Option<String>) -> String {
    let path = path.expect(USAGE);
    if path == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .expect("read stdin");
        return text;
    }
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
}

fn main() -> ExitCode {
    let mut root = Root::Statement;
    let (mut resolve, mut show) = (false, false);
    let mut cases = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--expression" => root = Root::Expression,
            "--script" => root = Root::Script,
            "--type" => root = Root::Type,
            "--multiple" => root = Root::Multiple,
            "--resolve" => resolve = true,
            "--show" => show = true,
            "--cases" => cases = read(args.next()),
            option if option.starts_with("--") => panic!("{USAGE}"),
            sql => cases = sql.replace('\n', " "),
        }
    }
    let cases: Vec<_> = cases
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert!(!cases.is_empty(), "{USAGE}");

    let catalog = sample_catalog();
    let mut client = Client::spawn();
    let mut counts = BTreeMap::<_, usize>::new();
    for sql in &cases {
        let (ours, theirs) = if resolve {
            (resolved_tree(sql, &catalog), client.analyze(sql))
        } else {
            (
                parse_as_googlesql_frontend(sql, root),
                client.parse(sql, root),
            )
        };
        let comparison = compare(&ours, &theirs);
        *counts.entry(comparison).or_default() += 1;
        if show || !comparison.starts_with("SAME") {
            let ours = ours.unwrap_or_else(|error| upstream_error(&error));
            println!("=== {comparison}: {sql}");
            println!("{}", diff_block(ours.trim_end(), theirs.text()));
        }
    }
    println!("(- ours, + GoogleSQL's) {counts:?}");
    if counts
        .keys()
        .all(|comparison| comparison.starts_with("SAME"))
    {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
