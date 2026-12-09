#![forbid(unsafe_code)]

use bigquerysql as fe;
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql_compliance::corpus::format::{escape_one_line, unescape_one_line};
use bigquerysql_compliance::harness::report::diff_block;
use bigquerysql_compliance::reference::googlesql_frontend::{
    self, Client, ParseRoot, feature_enum_names,
};
use fe::dialect::ErrorExt as _;
use std::io::Read;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

    let flag = |args: &mut Vec<String>, name: &str| {
        args.iter()
            .position(|a| a == name)
            .map(|p| args.remove(p))
            .is_some()
    };
    let opt = |args: &mut Vec<String>, name: &str| -> Option<String> {
        let pos = args.iter().position(|a| a.starts_with(name))?;
        let a = args.remove(pos);
        Some(a[name.len()..].to_string())
    };

    let start_symbol = if flag(&mut args, "--expression") {
        ParseRoot::Expression
    } else if flag(&mut args, "--script") {
        ParseRoot::Script
    } else if flag(&mut args, "--type") {
        ParseRoot::Type
    } else if flag(&mut args, "--multiple") {
        ParseRoot::Multiple
    } else {
        ParseRoot::Statement
    };
    let show = flag(&mut args, "--show");
    let print_features = flag(&mut args, "--print-features");
    let print_request = flag(&mut args, "--print-request");
    let answer_export = opt(&mut args, "--answer=");
    let features = opt(&mut args, "--features=")
        .unwrap_or_else(bigquerysql_compliance::feature::upstream_feature_spec);
    let cases_from = opt(&mut args, "--cases=").or_else(|| {
        let pos = args.iter().position(|a| a == "--cases")?;
        args.remove(pos);
        (pos < args.len()).then(|| args.remove(pos))
    });

    if print_features {
        println!("{features}");
        return;
    }
    if print_request {
        println!(
            "{}",
            googlesql_frontend::parse_request_description(&features)
        );
        return;
    }
    if let Some(path) = answer_export {
        answer(&path, &feature_enum_names(&features));
        return;
    }

    let cases = match cases_from {
        Some(path) => read_cases(&path),
        None if args.is_empty() => {
            eprintln!("usage: upstream_diff [--expression|--script|--type|--multiple] [--show]");
            eprintln!("                     [--features=<spec>] [--cases <file>|-] [<sql>]");
            eprintln!(
                "       upstream_diff [--features=<spec>] --answer=<PARSER_GOLDEN_TREE_SQL export>"
            );
            std::process::exit(2);
        }
        None => vec![args.join(" ")],
    };

    let enabled = feature_enum_names(&features);
    let mut client = Client::spawn();
    let mut counts: Vec<(Verdict, usize)> = Vec::new();
    let mut bad = 0usize;

    for sql in &cases {
        let ours = our_dump(sql, start_symbol);
        let theirs = their_dump(&mut client, sql, &enabled, start_symbol);
        let verdict = classify(&ours, &theirs);

        if let Some(slot) = counts.iter_mut().find(|(v, _)| *v == verdict) {
            slot.1 += 1;
        } else {
            counts.push((verdict, 1));
        }
        if verdict != Verdict::Match {
            bad += 1;
        }

        if verdict != Verdict::Match || show {
            println!("=== {} — {}", one_line(sql), verdict.label());
            print!("{}", diff_block(&ours.text, &theirs.text));
            println!("  (- ours, + googlesql)\n");
        }
    }

    if cases.len() > 1 || bad > 0 {
        println!(
            "-- {} case(s), {} feature(s) enabled --",
            cases.len(),
            features.matches('+').count()
        );
        for (verdict, n) in &counts {
            println!("{:>5}  {}", n, verdict.label());
        }
    }
    if bad > 0 {
        std::process::exit(1);
    }
}

struct Answer {
    text: String,
    kind: Kind,
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Tree,
    Rejected,
    Unsupported,
}

#[derive(PartialEq, Clone, Copy)]
enum Verdict {
    Match,
    TreeDiffers,
    ErrorDiffers,
    Unsupported,
    UnsupportedButRejected,
    SpuriousAccept,
    SpuriousReject,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Verdict::Match => "MATCH",
            Verdict::TreeDiffers => "DIFF (tree shape)",
            Verdict::ErrorDiffers => "DIFF (error message)",
            Verdict::Unsupported => "UNSUPPORTED (upstream parses it)",
            Verdict::UnsupportedButRejected => {
                "UNSUPPORTED, BUT UPSTREAM REJECTS IT (should be a Parse error)"
            }
            Verdict::SpuriousAccept => "SPURIOUS ACCEPT (upstream rejects it)",
            Verdict::SpuriousReject => "SPURIOUS REJECT (upstream parses it)",
        }
    }
}

fn classify(ours: &Answer, theirs: &Answer) -> Verdict {
    match (ours.kind, theirs.kind) {
        (Kind::Tree, Kind::Tree) if ours.text == theirs.text => Verdict::Match,
        (Kind::Tree, Kind::Tree) => Verdict::TreeDiffers,
        (Kind::Rejected, Kind::Rejected) if ours.text == theirs.text => Verdict::Match,
        (Kind::Rejected, Kind::Rejected) => Verdict::ErrorDiffers,
        (Kind::Unsupported, Kind::Tree) => Verdict::Unsupported,
        (Kind::Unsupported, Kind::Rejected) => Verdict::UnsupportedButRejected,
        (Kind::Tree, Kind::Rejected) => Verdict::SpuriousAccept,
        (Kind::Rejected, Kind::Tree) => Verdict::SpuriousReject,
        (_, Kind::Unsupported) => unreachable!("upstream has no Unsupported"),
    }
}

fn our_dump(sql: &str, start_symbol: ParseRoot) -> Answer {
    let dumped = match start_symbol {
        ParseRoot::Expression => {
            fe::parse_expression(sql).map(|e| e.debug_string_without_snippets(sql))
        }
        ParseRoot::Script => fe::parse_script(sql).map(|s| s.debug_string_without_snippets(sql)),
        ParseRoot::Type => fe::parse_type(sql).map(|t| t.debug_string_without_snippets(sql)),
        ParseRoot::Multiple => every_statement(sql),
        ParseRoot::Statement => fe::parse(sql).map(|s| s.debug_string_without_snippets(sql)),
    };
    match dumped {
        Ok(dump) => Answer {
            text: dump.trim_end().to_string(),
            kind: Kind::Tree,
        },
        Err(e) => Answer {
            text: e.upstream_string(),
            kind: match e.kind() {
                bigquerysql::ErrorKind::Unsupported => Kind::Unsupported,
                _ => Kind::Rejected,
            },
        },
    }
}

fn every_statement(sql: &str) -> Result<String, bigquerysql::Error> {
    let mut dumps: Vec<String> = Vec::new();
    for statement in fe::parse_script_statements(sql) {
        dumps.push(statement?.debug_string_without_snippets(sql));
    }
    Ok(dumps
        .iter()
        .map(|dump| dump.trim_end_matches('\n'))
        .collect::<Vec<&str>>()
        .join(googlesql_frontend::MULTIPLE_STATEMENT_SEPARATOR))
}

fn their_dump(
    client: &mut Client,
    sql: &str,
    features: &[String],
    start_symbol: ParseRoot,
) -> Answer {
    match client.parse(sql, start_symbol, features) {
        googlesql_frontend::Answer::Dump(text) => Answer {
            text,
            kind: Kind::Tree,
        },
        googlesql_frontend::Answer::Rejected(text) => Answer {
            text,
            kind: Kind::Rejected,
        },
    }
}

/// Answers each `<key>\t<root>\t<escaped sql>` row of a `PARSER_GOLDEN_TREE_SQL` export
/// with `<key>\t<root>\tTREE|REFUSED\t<escaped dump or error>`, for
/// `scripts/ask_googlesql_frontend.py` to write into the tree ledger.
fn answer(path: &str, features: &[String]) {
    const ROOTS: [ParseRoot; 5] = [
        ParseRoot::Statement,
        ParseRoot::Script,
        ParseRoot::Expression,
        ParseRoot::Type,
        ParseRoot::Multiple,
    ];
    let export = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("cannot read {path}: {e}");
        std::process::exit(2);
    });
    let mut client = Client::spawn();
    for row in export
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        let [key, root_name, sql] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("an export row is `<key>\\t<root>\\t<sql>`, and this is not: {row}");
        };
        let root = ROOTS
            .into_iter()
            .find(|root| root.name() == root_name)
            .unwrap_or_else(|| panic!("`{root_name}` names no googlesql-frontend parse root"));
        let (verdict, text) = match client.parse(&unescape_one_line(sql), root, features) {
            googlesql_frontend::Answer::Dump(dump) => ("TREE", dump),
            googlesql_frontend::Answer::Rejected(error) => ("REFUSED", error),
        };
        println!("{key}\t{root_name}\t{verdict}\t{}", escape_one_line(&text));
    }
}

fn read_cases(path: &str) -> Vec<String> {
    let text = if path == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).expect("read stdin");
        s
    } else {
        std::fs::read_to_string(path).unwrap_or_else(|e| {
            eprintln!("cannot read {path}: {e}");
            std::process::exit(2);
        })
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn one_line(sql: &str) -> String {
    let flat = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 72 {
        format!("{}…", flat.chars().take(71).collect::<String>())
    } else {
        flat
    }
}
