#![forbid(unsafe_code)]

//! Prints calls of every builtin function, one statement per line, to compare the signatures of
//! bigquerysql with BigQuery's:
//!
//! - `sweep_functions listing` calls each function with up to four arguments that no signature
//!   takes, so that the errors list the signatures.
//! - `sweep_functions <arity>` calls each function with every combination of argument types. With
//!   more than two arguments, all but the last are a combination that bigquerysql allows.
//!
//! Give the output to `analyze_lines` and to `scripts/bq_oracle.py batch`, and compare the two
//! with `scripts/diff_signatures.py`. Sort with `LC_ALL=C`: other locales can merge distinct calls.

use bigquerysql::resolved::{BuiltinFunction, FunctionKind};
use bigquerysql::{SimpleCatalog, analyze};

const ARGUMENTS: &[&str] = &[
    "1",
    "1.0",
    "NUMERIC '1'",
    "BIGNUMERIC '1'",
    "TRUE",
    "'a'",
    "b'a'",
    "DATE '2020-01-01'",
    "DATETIME '2020-01-01 00:00:00'",
    "TIME '00:00:00'",
    "TIMESTAMP '2020-01-01 00:00:00'",
    "INTERVAL 1 DAY",
    "JSON '1'",
    "[1]",
    "[1.0]",
    "['a']",
    "[b'a']",
    "[DATE '2020-01-01']",
    "[INTERVAL 1 DAY]",
    "[JSON '1']",
    "[STRUCT(1 AS x)]",
    "STRUCT(1 AS x)",
    "STRUCT(1.0 AS x)",
    "RANGE<DATE> '[2020-01-01, 2020-01-02)'",
    "ST_GEOGPOINT(0, 0)",
    "NULL",
    "DAY",
    "CAST('1-0' AS INTERVAL)",
    "CAST(NULL AS JSON)",
    "CAST(NULL AS ARRAY<INTERVAL>)",
    "CAST(NULL AS ARRAY<JSON>)",
    "CAST(NULL AS ARRAY<STRUCT<x INT64>>)",
    "CAST(NULL AS GEOGRAPHY)",
];

const NO_SIGNATURE_TAKES: &str = "STRUCT(1 AS x, 'a' AS y)";

/// The statements that call the function `name`, one of `function`'s.
fn calls(
    function: BuiltinFunction,
    name: &str,
    arguments: &[&str],
    windows: &[&str],
) -> Vec<String> {
    let call = format!("SELECT {}({})", name.to_uppercase(), arguments.join(", "));
    let from = "FROM UNNEST([1, 2]) AS u";
    match (function, function.kind()) {
        (BuiltinFunction::PercentileCont | BuiltinFunction::PercentileDisc, _)
        | (_, FunctionKind::Analytic) => windows
            .iter()
            .map(|window| format!("{call} OVER {window} {from}"))
            .collect(),
        (_, FunctionKind::Aggregate) => vec![format!("{call} {from}")],
        (_, FunctionKind::Scalar) => vec![call],
    }
}

fn main() {
    let usage = "usage: sweep_functions listing|<arity>";
    let what = std::env::args().nth(1).expect(usage);
    let functions = BuiltinFunction::ALL.iter();
    let mut functions: Vec<_> = functions
        .filter(|function| !function.is_internal() && function.is_resolvable())
        .flat_map(|function| {
            let names = std::iter::once(function.name()).chain(function.aliases().iter().copied());
            names.map(|name| (name, *function))
        })
        .collect();
    functions.sort_by_key(|(name, _)| *name);

    let catalog = SimpleCatalog::new();
    for (name, function) in functions {
        if what == "listing" {
            for arity in 1..=4 {
                for call in calls(function, name, &[NO_SIGNATURE_TAKES].repeat(arity), &["()"]) {
                    println!("{call}");
                }
            }
            continue;
        }
        let arity: usize = what.parse().expect(usage);
        // Some analytic functions need an ORDER BY; the percentile functions allow none.
        let calls = |arguments: &[&str]| calls(function, name, arguments, &["()", "(ORDER BY u)"]);
        let mut combinations = vec![Vec::new()];
        for length in 1..=arity {
            if length > 2 {
                combinations.retain(|arguments| {
                    let mut calls = calls(arguments).into_iter();
                    calls.any(|call| analyze(&call, &catalog).is_ok())
                });
            }
            combinations = combinations
                .iter()
                .flat_map(|first| ARGUMENTS.iter().map(|last| [&first[..], &[*last]].concat()))
                .collect();
        }
        for call in combinations.iter().flat_map(|arguments| calls(arguments)) {
            println!("{call}");
        }
    }
}
