//! Reading the tab-separated evidence files under `data/`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// What BigQuery did with a case, as an evidence file records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verified {
    Accepts,
    Rejects(String),
}

/// A row of a BigQuery evidence file: the case key, the verdict and the reply
/// it was read from.
#[derive(Debug)]
pub struct Row {
    pub key: String,
    pub verdict: String,
    pub evidence: String,
}

/// The rows of a tab-separated evidence file, each exactly three fields with a
/// unique first field, the case key. Blank lines and `#` comments are skipped,
/// and a missing file has no rows. Panics on a malformed line or a repeated
/// key: scripts write these files, so either means a hand edit.
pub fn read_fields(path: &Path) -> Vec<[String; 3]> {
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
        let fields: Vec<&str> = line.split('\t').collect();
        let [key, second, third] = fields[..] else {
            panic!(
                "malformed line in {} (want exactly three tab-separated fields):\n  {line}",
                path.display(),
            )
        };
        assert!(
            keys.insert(key),
            "duplicate key in {}: {key}",
            path.display(),
        );
        out.push([key.to_owned(), second.to_owned(), third.to_owned()]);
    }
    out
}

/// The rows of a BigQuery evidence file, as [`read_fields`] reads them.
pub fn read_rows(path: &Path) -> Vec<Row> {
    read_fields(path)
        .into_iter()
        .map(|[key, verdict, evidence]| Row {
            key,
            verdict,
            evidence,
        })
        .collect()
}

/// The settled verdicts of a BigQuery evidence file by case key. An
/// `UNCONFIRMED` row records a question asked and not settled, so it has none.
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

#[test]
fn a_file_has_rows_of_three_fields_with_unique_keys() {
    let file = |contents: &str| {
        let file = tempfile::NamedTempFile::new().expect("create a file");
        std::fs::write(file.path(), contents).expect("write the file");
        file
    };
    let rows = file(
        "# a header\n\nk1\tACCEPTS\treply one\nk2\tERROR: Syntax error: x [at 1:1]\treply\\ntwo\n\
         k3\tUNCONFIRMED\tbilling\n",
    );
    let [first, second, third] = &read_rows(rows.path())[..] else {
        panic!("not three rows");
    };
    assert_eq!((&*first.key, &*second.evidence), ("k1", "reply\\ntwo"));
    let error = Verified::Rejects("ERROR: Syntax error: x [at 1:1]".to_owned());
    let settled = [("k1", Verified::Accepts), ("k2", error)];
    let settled = settled.map(|(key, verdict)| (key.to_owned(), verdict));
    assert_eq!(verdicts(rows.path()), BTreeMap::from(settled));
    assert_eq!(third.verdict, "UNCONFIRMED");
    assert!(read_rows(Path::new("no such file")).is_empty());

    for (contents, message) in [
        ("k\tACCEPTS\tone\nk\tERROR: nope\ttwo\n", "duplicate key"),
        ("k\tACCEPTS\n", "want exactly three tab-separated fields"),
        (
            "k\tACCEPTS\tevidence\textra\n",
            "want exactly three tab-separated fields",
        ),
    ] {
        let file = file(contents);
        let panic = std::panic::catch_unwind(|| read_fields(file.path())).expect_err(contents);
        let panic = panic.downcast_ref::<String>().expect("a message");
        assert!(panic.contains(message), "{panic}");
    }
}
