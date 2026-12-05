use crate::analyzer::Run;
use crate::analyzer::outcome::{Reach, Reason};
use crate::harness::report::{
    fail_by_reason, golden_detail, group_counts, group_total, percent, ranked_counts,
};

const RANKED_ROWS: usize = 15;

fn ranked(out: &mut String, heading: &str, counts: &std::collections::BTreeMap<String, usize>) {
    out.push_str(heading);
    let rows = ranked_counts(counts);
    for (name, count) in rows.iter().take(RANKED_ROWS) {
        out.push_str(&format!("    {count:>5}  {name}\n"));
    }
    if rows.len() > RANKED_ROWS {
        out.push_str(&format!("    … and {} more\n", rows.len() - RANKED_ROWS));
    }
}

pub fn summary(run: &Run, dir: &std::path::Path) -> String {
    let total = run.total();
    let passing = run.counts().passing;
    let override_total: usize = run.override_buckets.values().sum();
    let groups = group_counts(&run.breakdown, Reason::reach);
    let failing = |reach: Reach| group_total(&groups, &reach);
    let reachable = passing + failing(Reach::Port);

    debug_assert_eq!(
        run.tree_pass + run.error_pass + override_total,
        passing,
        "passing count must equal tree matches, error matches, and overrides",
    );

    let mut report = format!(
        "\nUpstream analyzer corpus ({} runnable variants from {} files, {}):\n",
        total,
        run.files,
        dir.display(),
    );
    report.push_str(&format!(
        "  PASS {passing:>5}  ({:.1}% of {reachable} reachable cases)\n  \
         Exact upstream matches: {} trees, {} errors; BigQuery overrides: {override_total}.\n",
        percent(passing, reachable),
        run.tree_pass,
        run.error_pass,
    ));
    report.push_str(&format!(
        "  {:.1}% of all {total} runnable variants; {} blocked on the harness or out of reach.\n",
        percent(passing, total),
        total - reachable,
    ));
    report.push_str(&format!(
        "  Overrides count as passing and reachable. Excluding them: {}/{} = {:.1}%.\n",
        passing - override_total,
        reachable - override_total,
        percent(passing - override_total, reachable - override_total),
    ));
    fail_by_reason(
        &mut report,
        &groups,
        Reason::label,
        "out of reach (the recording answers another question)",
    );
    if !run.override_buckets.is_empty() {
        report.push_str(&format!(
            "  {override_total} BigQuery overrides (`passing(override)` in \
             compliance/data/analyzer/cases.txt), by reason:\n",
        ));
        for (bucket, count) in ranked_counts(&run.override_buckets) {
            report.push_str(&format!("    {count:>5}  {bucket}\n"));
        }
    }
    if !run.comparisons_under_lacking_features.is_empty() {
        let named = ranked_counts(&run.comparisons_under_lacking_features);
        report.push_str(&format!(
            "  Of {} output mismatches, these cases enable features BigQuery lacks.\n  \
             Configuration differences alone do not establish the cause of a mismatch:\n",
            run.comparisons,
        ));
        for (name, count) in named {
            report.push_str(&format!("    {count:>5}  {name}\n"));
        }
    }
    if !run.syntax_verdicts.accepted_by_bigquery.is_empty() {
        report.push_str(&format!(
            "  {} upstream syntax errors are accepted by BigQuery dry runs. These cases still fail:\n  \
             dry runs establish acceptance but cannot supply the expected resolved tree.\n",
            run.syntax_verdicts.accepted_by_bigquery.len(),
        ));
        for key in &run.syntax_verdicts.accepted_by_bigquery {
            report.push_str(&format!("           {key}\n"));
        }
    }

    ranked(
        &mut report,
        "  Missing fixture objects (compliance/src/reference/catalog.rs), by object:\n",
        &run.catalog_gaps,
    );
    ranked(
        &mut report,
        "  Unresolved names counted as port failures: missing builtins or diagnostic mismatches.\n  \
         Excludes fixture gaps and cases attributed to disabled features:\n",
        &run.unlisted_catalog_names,
    );
    ranked(
        &mut report,
        "  `Table not found` for names absent from the sample catalog; these may be aliases,\n  \
         column paths, TVFs, or nested-catalog paths rather than missing fixture tables:\n",
        &run.not_table_names,
    );

    ranked(
        &mut report,
        "  Features missing from LanguageFeature, with no recorded BigQuery verdict:\n",
        &run.unmodelled_features,
    );

    ranked(
        &mut report,
        "  Unsupported behavior, by corpus file:\n",
        &run.unsupported_by_file,
    );

    if let Ok(filter) = std::env::var("ANALYZER_GOLDEN_BY_MESSAGE") {
        let mut per_msg: std::collections::BTreeMap<String, usize> = Default::default();
        for case in run.cases_with_reason(&filter) {
            let msg = run.evaluations[&case.key()].actual.clone();
            *per_msg.entry(msg).or_insert(0) += 1;
        }
        let rows = ranked_counts(&per_msg);
        report.push_str("\n  BY MESSAGE:\n");
        for (name, count) in rows.iter().take(120) {
            report.push_str(&format!("    {count:>5}  {name}\n"));
        }
    }
    if let Ok(filter) = std::env::var("ANALYZER_GOLDEN_BY_FILE") {
        let mut per_file: std::collections::BTreeMap<String, usize> = Default::default();
        for case in run.cases_with_reason(&filter) {
            *per_file.entry(case.file.clone()).or_insert(0) += 1;
        }
        ranked(
            &mut report,
            &format!("\n  ANALYZER_GOLDEN_BY_FILE={filter:?}, by file:\n"),
            &per_file,
        );
    }
    golden_detail(&mut report, "ANALYZER_GOLDEN_DETAIL", move |filter| {
        run.cases_with_reason(filter)
            .map(|case| (case.key(), &run.evaluations[&case.key()]))
            .collect()
    });
    report
}

#[test]
fn a_pass_rate_with_nothing_to_divide_by_is_zero_not_nan() {
    assert_eq!(percent(0, 0), 0.0);
    assert_eq!(percent(1644, 17169).round(), 10.0);
}

#[test]
fn a_ranked_worklist_is_most_first_and_truncated() {
    let counts: std::collections::BTreeMap<String, usize> = (0..RANKED_ROWS + 3)
        .map(|i| (format!("table{i}"), i))
        .collect();
    let mut out = String::new();
    ranked(&mut out, "head:\n", &counts);
    let rows: Vec<&str> = out.lines().skip(1).collect();
    assert!(
        rows[0].ends_with(&format!("table{}", RANKED_ROWS + 2)),
        "{out}"
    );
    assert_eq!(rows.last().copied(), Some("    … and 3 more"));
}
