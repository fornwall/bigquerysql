#![forbid(unsafe_code)]

//! Compares our parse trees or resolved trees with googlesql-frontend's.

use std::collections::BTreeMap;
use std::io::Read;
use std::process::ExitCode;

use bigquerysql_compliance::corpus::format::{Expected, escape_one_line, unescape_one_line};
use bigquerysql_compliance::harness::report::diff_block;
use bigquerysql_compliance::parser::corpus::{Root, without_unread_content};
use bigquerysql_compliance::parser::outcome::parse_as_googlesql_frontend;
use bigquerysql_compliance::reference::catalog::sample_catalog;
use bigquerysql_compliance::reference::dump::upstream_error;
use bigquerysql_compliance::reference::googlesql_frontend::{
    Client, compare, parse_request, resolved_tree,
};

const USAGE: &str = "\
usage: upstream_diff [--expression|--script|--type|--multiple|--resolve] [--show]
                     (--cases <file>|- | <sql>)
       upstream_diff --answer <PARSER_GOLDEN_TREE_SQL export>
       upstream_diff --print-request";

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
            "--print-request" => {
                println!("{}", parse_request());
                return ExitCode::SUCCESS;
            }
            "--answer" => {
                answer(&read(args.next()));
                return ExitCode::SUCCESS;
            }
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
                client.parse(sql, root).map_tree(without_unread_content),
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

/// Answers each `<key>\t<root>\t<sql>` line with `<key>\t<tree or error>\t<root>`, for
/// `scripts/ask_googlesql_frontend.py`.
fn answer(export: &str) {
    let mut client = Client::spawn();
    for line in export.lines() {
        let [key, root, sql] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("no `<key>\\t<root>\\t<sql>`: {line}");
        };
        let parsed_as = Root::ALL.into_iter().find(|known| known.name() == root);
        let theirs = client.parse(&unescape_one_line(sql), parsed_as.expect(root));
        println!("{key}\t{}\t{root}", escape_one_line(theirs.text()));
        if let Expected::Error(error) = theirs {
            eprintln!("{key}: {error}");
        }
    }
}
