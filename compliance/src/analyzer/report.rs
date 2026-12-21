use std::collections::BTreeMap;

use crate::analyzer::Run;
use crate::analyzer::outcome::missing_catalog_object;
use crate::harness::outcome::{Kind, Reason};
use crate::harness::report::{count_rows, ranked_counts};

const RANKED_ROWS: usize = 15;

/// What stands in the way of the failing cases, each with how many it blocks.
pub fn worklists(run: &Run) -> String {
    const HEADINGS: [&str; 5] = [
        "Missing fixture objects (compliance/src/reference/catalog.rs)",
        "Names not found that are no fixture gap: missing builtins or wrong errors",
        "`Table not found` for a name the sample catalog has no table of: an alias, a column path, \
         a TVF or a nested catalog",
        "Features missing from compliance/src/features.txt",
        "Unsupported behavior, by corpus file",
    ];
    let mut lists: [BTreeMap<String, usize>; HEADINGS.len()] = Default::default();
    let mut add = |list: usize, item: String| *lists[list].entry(item).or_default() += 1;
    for case in &run.cases {
        let evaluation = &run.evaluations[&case.key()];
        let Some(reason) = evaluation
            .reason
            .filter(|reason| reason.kind() != Kind::Override)
        else {
            continue;
        };
        for feature in &case.config.features.unlisted {
            add(3, feature.clone());
        }
        if reason.label().starts_with("catalog fixture") {
            add(0, evaluation.actual.clone());
        } else if reason == Reason::Unsupported {
            add(4, case.file.clone());
        } else if reason.kind() == Kind::Library
            && let Some(missing) = missing_catalog_object(&evaluation.actual)
            && !missing.is_the_fixtures()
        {
            let is_table = missing.reason == Reason::CatalogGap;
            add(if is_table { 2 } else { 1 }, missing.worklist_key());
        }
    }
    let mut out = String::new();
    for (heading, counts) in HEADINGS.iter().zip(&lists) {
        out.push_str(&format!("  {heading}:\n"));
        count_rows(
            &mut out,
            ranked_counts(counts).into_iter().take(RANKED_ROWS),
        );
        if counts.len() > RANKED_ROWS {
            out.push_str(&format!("    … and {} more\n", counts.len() - RANKED_ROWS));
        }
    }
    out
}
