#[path = "../support/well_formed.rs"]
mod well_formed;

#[path = "../support/analysis.rs"]
mod analysis;
use analysis::{assert_cases, tree, tree_with};

#[path = "../support/cases.rs"]
mod cases;

mod support;
use support::catalog;

mod element;
mod extended_operator;
mod measure;
mod measure_declaration;
mod operator;
mod pattern;
mod shaping;
mod subquery;
mod tvf;

#[test]
fn case_files_have_their_recorded_outcomes() {
    cases::assert_case_files("tests/graph", |topic| {
        let catalog = match topic {
            "element" => element::catalog(),
            "measure" => measure::catalog(),
            "measure_declaration" => measure_declaration::catalog(),
            "shaping" => shaping::catalog(),
            "tvf" => tvf::catalog(),
            _ => catalog(),
        };
        move |sql: &str| analysis::tree(&catalog, sql)
    });
}
