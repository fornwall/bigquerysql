//! Reading the tab-separated evidence files under `data/`.

use std::collections::BTreeSet;
use std::path::Path;

/// A row of an evidence file: the case key, BigQuery's answer and where it is from.
#[derive(Debug)]
pub struct Row {
    pub key: String,
    pub verdict: String,
    pub evidence: String,
}

/// The rows of an evidence file, without blank lines and `#` comments. Panics on a malformed line
/// or a repeated key: scripts write these files, so either means a hand edit.
pub fn read_rows(path: &Path) -> Vec<Row> {
    let contents = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let mut keys = BTreeSet::new();
    let rows = contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    rows.map(|line| {
        let fields: Vec<&str> = line.split('\t').collect();
        let [key, verdict, evidence] = fields[..] else {
            panic!("want three fields in {}: {line}", path.display())
        };
        assert!(keys.insert(key), "twice in {}: {key}", path.display());
        Row {
            key: key.to_owned(),
            verdict: verdict.to_owned(),
            evidence: evidence.to_owned(),
        }
    })
    .collect()
}
