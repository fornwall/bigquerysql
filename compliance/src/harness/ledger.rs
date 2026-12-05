use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verified {
    Accepts,
    Rejects(String),
}

#[derive(Debug)]
pub struct Row {
    pub key: String,
    pub verdict: String,
    pub evidence: String,
}

pub fn read_rows(path: &Path) -> Vec<Row> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => panic!("cannot read {}: {e}", path.display()),
    };
    let mut out = Vec::new();
    let mut keys = BTreeSet::new();
    for line in contents.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let (Some(key), Some(verdict), Some(evidence)) =
            (fields.next(), fields.next(), fields.next())
        else {
            panic!(
                "malformed line in {} (want <key>\\t<answer>\\t<evidence>):\n  {line}",
                path.display(),
            )
        };
        assert!(
            fields.next().is_none(),
            "malformed line in {} (want exactly <key>\\t<answer>\\t<evidence>):\n  {line}",
            path.display(),
        );
        assert!(
            keys.insert(key),
            "duplicate key in {}: {key}",
            path.display(),
        );
        out.push(Row {
            key: key.to_owned(),
            verdict: verdict.to_string(),
            evidence: evidence.to_string(),
        });
    }
    out
}

pub fn verdicts(path: &Path) -> BTreeMap<String, Verified> {
    let mut out = BTreeMap::new();
    for row in read_rows(path) {
        let verified = match row.verdict.as_str() {
            "ACCEPTS" => Verified::Accepts,
            "UNCONFIRMED" => continue,
            line if line.starts_with("ERROR: ") => Verified::Rejects(line.to_string()),
            other => panic!(
                "unknown verdict in {}: {other:?}\n  \
                 want ACCEPTS, UNCONFIRMED, or a line starting `ERROR: `",
                path.display(),
            ),
        };
        out.insert(row.key, verified);
    }
    out
}

#[cfg(test)]
fn fixture(contents: &str) -> tempfile::NamedTempFile {
    let file = tempfile::NamedTempFile::new().expect("create the fixture");
    std::fs::write(file.path(), contents).expect("write the fixture");
    file
}

#[test]
fn a_ledger_row_keeps_its_three_columns_and_skips_the_header() {
    let file = fixture(
        "# a header\n\nk1\tACCEPTS\treply one\nk2\tERROR: Syntax error: x [at 1:1]\treply\\ntwo\n\
         k3\tUNCONFIRMED\tbilling\n",
    );

    let rows = read_rows(file.path());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].key, "k1");
    assert_eq!(rows[1].evidence, "reply\\ntwo");

    let map = verdicts(file.path());
    assert_eq!(map.get("k1"), Some(&Verified::Accepts));
    assert_eq!(
        map.get("k2"),
        Some(&Verified::Rejects(
            "ERROR: Syntax error: x [at 1:1]".to_string()
        )),
    );
    assert_eq!(map.get("k3"), None);

    let directory = tempfile::tempdir().expect("create the fixture directory");
    assert!(read_rows(&directory.path().join("no_such_ledger")).is_empty());
}

#[test]
#[should_panic(expected = "duplicate key")]
fn a_ledger_rejects_a_duplicate_key_instead_of_silently_taking_the_last_verdict() {
    let file = fixture("k\tACCEPTS\tone\nk\tERROR: nope\ttwo\n");
    read_rows(file.path());
}

#[test]
#[should_panic(expected = "want exactly <key>\\t<answer>\\t<evidence>")]
fn a_ledger_rejects_a_fourth_field_instead_of_ignoring_it() {
    let file = fixture("k\tACCEPTS\tevidence\textra\n");
    read_rows(file.path());
}
