use crate::harness::report::{
    detail_limit, fail_by_reason, golden_detail, group_counts, group_total, keys, percent,
    ranked_counts, some_of,
};
use crate::parser::Run;
use crate::parser::expectations::Override;
use crate::parser::outcome::{Reach, Reason};

pub fn spec_difference(committed: &str, derived: &str) -> String {
    const FLAG: &str = "enabledLanguageFeatures=";
    let names = |line: &str| -> Option<std::collections::BTreeSet<String>> {
        Some(
            line.split_once(FLAG)?
                .1
                .split(',')
                .map(str::to_string)
                .collect(),
        )
    };
    let (Some(was), Some(now)) = (names(committed), names(derived)) else {
        return format!("    committed: {committed}\n    derived:   {derived}\n");
    };
    let mut out = String::new();
    for gone in was.difference(&now) {
        out.push_str(&format!(
            "    - {gone}   (in the committed header, not derived now)\n"
        ));
    }
    for added in now.difference(&was) {
        out.push_str(&format!(
            "    + {added}   (derived now, not in the committed header)\n"
        ));
    }
    if out.is_empty() {
        return format!("    committed: {committed}\n    derived:   {derived}\n");
    }
    out
}

#[test]
fn a_changed_feature_set_is_reported_feature_by_feature() {
    let committed = crate::parser::expectations::googlesql_frontend_request();
    assert!(
        committed.contains(",+PIPES,"),
        "the test requires PIPES in the request: {committed}",
    );
    let difference = spec_difference(&committed, &committed.replace(",+PIPES,", ",+PIPED,"));
    assert!(
        difference.contains("- +PIPES ") && difference.contains("+ +PIPED "),
        "expected a feature-level diff of enabledLanguageFeatures; got:\n{difference}",
    );
}

fn self_judged(
    report: &mut String,
    cases: &std::collections::BTreeMap<String, String>,
    marker: &str,
    why: &str,
) {
    if cases.is_empty() {
        return;
    }
    report.push_str(&format!(
        "  {} locally generated tree(s) ({marker} in \
         compliance/data/parser/bigquery_overrides.txt).\n  \
         {why}\n",
        cases.len(),
    ));
    let mut buckets: std::collections::BTreeMap<&str, usize> = Default::default();
    for bucket in cases.values() {
        *buckets.entry(bucket.as_str()).or_insert(0) += 1;
    }
    let ranked = ranked_counts(&buckets);
    for (bucket, count) in ranked {
        report.push_str(&format!("    {count:>5}  {bucket}\n"));
    }
}

pub fn summary(run: &Run, dir: &std::path::Path) -> String {
    let total = run.total();
    let passing = run.counts().passing;
    let override_total: usize = run.override_buckets.values().sum();
    let groups = group_counts(&run.breakdown, Reason::reach);
    let failing = |reach: Reach| group_total(&groups, &reach);
    let reachable = passing + failing(Reach::Port);

    let mut report = format!(
        "\nUpstream parser corpus ({} runnable variants from {}{}):\n",
        run.cases.len(),
        dir.display(),
        if run.unreadable_cases == 0 {
            String::new()
        } else {
            format!(", plus {} unreadable", run.unreadable_cases)
        },
    );
    report.push_str(&format!(
        "  PASS {passing:>5}  ({:.1}% of {reachable} reachable cases)\n  \
         Verified matches: {} trees, {} errors{}.\n",
        percent(passing, reachable),
        run.tree_pass,
        run.error_pass,
        if run.unaskable.is_empty() {
            String::new()
        } else {
            format!(
                "; {} locally generated trees checked only for BigQuery acceptance\n  \
                 because googlesql-frontend cannot represent their configuration",
                run.unaskable.len(),
            )
        },
    ));
    report.push_str(&format!(
        "  {:.1}% of all {total} corpus cases; {} {}.\n",
        percent(passing, total),
        total - reachable,
        if failing(Reach::Harness) == 0 {
            "out of reach"
        } else {
            "blocked on the harness or out of reach"
        },
    ));
    fail_by_reason(
        &mut report,
        &groups,
        Reason::label,
        "out of reach (invalid UTF-8 or no recorded expectation)",
    );
    if !run.unreachable.is_empty() {
        report.push_str(
            "  Out-of-reach counts pinned by OUT_OF_REACH in compliance/src/parser/mod.rs:\n",
        );
        let rows: Vec<(&String, &(usize, &'static str))> = run.unreachable.iter().collect();
        some_of(&mut report, &rows, |out, (key, (cases, why))| {
            out.push_str(&format!("    {cases:>5}  {key} — {why}\n"));
        });
    }
    self_judged(
        &mut report,
        &run.tree_unasked,
        crate::parser::expectations::TREE_UNASKED,
        "FAIL: BigQuery accepts the input, but no reference tree has been recorded.\n  \
         Record trees with googlesql-frontend on PATH:\n  \
         PARSER_GOLDEN_TREE_SQL=<path> cargo run -p bigquerysql-compliance\n  \
         python3 compliance/scripts/ask_googlesql_frontend.py <path> --merge\n  \
         cargo run -p bigquerysql-compliance -- --update\n  \
         By override reason:",
    );
    self_judged(
        &mut report,
        &run.unaskable,
        crate::parser::expectations::UNASKABLE,
        "PASS on BigQuery acceptance only: LanguageOptionsProto cannot represent the\n  \
         corpus's macro expansion mode, so googlesql-frontend cannot verify the tree.\n  \
         By override reason:",
    );
    report.push_str(&format!(
        "  {override_total} cases require overrides (OVERRIDE_CENSUS in \
         compliance/src/parser/mod.rs);\n  \
         {} have local expectations in compliance/data/parser/bigquery_overrides.txt. By reason:\n",
        run.overrides
            .values()
            .filter(|e| e.is_committed_row())
            .count(),
    ));
    let ranked = ranked_counts(&run.override_buckets);
    for (bucket, count) in ranked {
        report.push_str(&format!("    {count:>5}  {bucket}\n"));
    }
    if !run.self_contradicting.is_empty() {
        report.push_str(&format!(
            "    ({} unexpectedly match upstream; see override validation below)\n",
            run.self_contradicting.len(),
        ));
    }

    if let Ok(filter) = std::env::var("PARSER_GOLDEN_BY_FILE") {
        let mut per_file: std::collections::BTreeMap<&str, usize> = Default::default();
        for case in run.cases_with_reason(&filter) {
            *per_file.entry(case.file.as_str()).or_insert(0) += 1;
        }
        let ranked = ranked_counts(&per_file);
        report.push_str(&format!("\n  PARSER_GOLDEN_BY_FILE={filter:?}, by file:\n"));
        for (file, count) in ranked {
            report.push_str(&format!("    {count:>5}  {file}\n"));
        }
    }
    if let Ok(filter) = std::env::var("PARSER_GOLDEN_BY_BUCKET") {
        let limit = detail_limit("PARSER_GOLDEN_BY_BUCKET_LIMIT");
        let mut by_bucket: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
        for (key, entry) in &run.overrides {
            if entry.why.contains(&filter) {
                by_bucket
                    .entry(entry.why.as_str())
                    .or_default()
                    .push(key.as_str());
            }
        }
        report.push_str(&format!(
            "\n  PARSER_GOLDEN_BY_BUCKET={filter:?}: cases grouped by applicability::needs_override:\n",
        ));
        for (bucket, keys) in &by_bucket {
            report.push_str(&format!("    {:>5}  {bucket}\n", keys.len()));
            for key in keys.iter().take(limit) {
                report.push_str(&format!("           {key}\n"));
            }
            if keys.len() > limit {
                report.push_str(&format!(
                    "           … and {} more (PARSER_GOLDEN_BY_BUCKET_LIMIT=0 for all).\n",
                    keys.len() - limit,
                ));
            }
        }
        if by_bucket.is_empty() {
            report.push_str("    (no override reason matches)\n");
        }
    }
    golden_detail(&mut report, "PARSER_GOLDEN_DETAIL", move |filter| {
        run.cases_with_reason(filter)
            .map(|case| (case.key(), &run.evaluations[&case.key()]))
            .collect()
    });
    report
}

pub fn drift(run: &Run) -> Option<String> {
    let committed_overrides = crate::parser::expectations::read_overrides();
    let mut changed: Vec<(&String, &Override, &Override)> = Vec::new();
    let mut appeared: Vec<&String> = Vec::new();
    for (key, observed) in run.overrides.iter().filter(|(_, e)| e.is_committed_row()) {
        match committed_overrides.get(key) {
            Some(want) if want.output != observed.output => changed.push((key, want, observed)),
            Some(_) => {}
            None => appeared.push(key),
        }
    }
    let vanished: Vec<&String> = committed_overrides
        .keys()
        .filter(|k| run.overrides.get(*k).is_none_or(|e| !e.is_committed_row()))
        .collect();

    if run.self_contradicting.is_empty()
        && changed.is_empty()
        && appeared.is_empty()
        && vanished.is_empty()
    {
        return None;
    }

    let mut message = String::new();
    if !run.self_contradicting.is_empty() {
        message.push_str(&format!(
            "\n{} overridden case(s) unexpectedly match upstream exactly. Review:\n  \
             - the BigQuery verdict in LanguageFeature;\n  \
             - whether the frontend follows BigQuery's configuration;\n  \
             - whether needs_override is too broad for this input.\n",
            run.self_contradicting.len(),
        ));
        some_of(&mut message, &run.self_contradicting, |out, (key, why)| {
            out.push_str(&format!("\n  {key}\n    overridden because: {why}\n"));
        });
    }
    if !changed.is_empty() {
        message.push_str(&format!(
            "\n{} BigQuery override(s) no longer match the committed expectation:\n",
            changed.len(),
        ));
        some_of(&mut message, &changed, |out, (key, want, got)| {
            out.push_str(&format!("\n  {key}\n"));
            out.push_str(&format!("    overridden because: {}\n", got.why));
            out.push_str(&format!("    expected: {}\n", want.output));
            out.push_str(&format!("    actual:   {}\n", got.output));
        });
    }
    if !appeared.is_empty() {
        message.push_str(&format!(
            "\n{} new local expectation(s) have no committed override row:\n",
            appeared.len(),
        ));
        keys(&mut message, &appeared, '+');
    }
    if !vanished.is_empty() {
        message.push_str(&format!(
            "\n{} local override row(s) are no longer needed: upstream applies again, or\n\
             evidence is now recorded in bigquery_verified.txt or upstream_trees.txt:\n",
            vanished.len(),
        ));
        keys(&mut message, &vanished, '-');
    }
    message.push_str(&format!(
        "\nIf this is the intended change, regenerate the committed files:\n  {}\n",
        crate::UPDATE_COMMAND,
    ));
    Some(message)
}
