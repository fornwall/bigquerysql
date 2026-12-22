//! Finds GoogleSQL's test corpora.

use std::path::{Path, PathBuf};

pub mod format;

/// `GOOGLESQL_DIR`, or where `scripts/fetch-googlesql.sh` checks out the commit in googlesql.pin.
pub fn checkout_root() -> PathBuf {
    let dir = |variable| {
        let dir = std::env::var_os(variable).filter(|dir| !dir.is_empty());
        dir.map(PathBuf::from)
    };
    let pin = include_str!("../../../googlesql.pin");
    let commit = pin.lines().find_map(|line| line.strip_prefix("commit "));
    let commit = commit.expect("googlesql.pin has a commit").trim();
    dir("GOOGLESQL_DIR").unwrap_or_else(|| {
        dir("XDG_CACHE_HOME")
            .unwrap_or_else(|| dir("HOME").unwrap_or_default().join(".cache"))
            .join(format!("googlesql-src/googlesql-{commit}"))
    })
}

/// The directory `relative` of the checkout.
pub fn testdata_dir(relative: &str) -> Result<PathBuf, String> {
    let dir = checkout_root().join(relative);
    if dir.is_dir() {
        return Ok(dir);
    }
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent();
    let repository = repository.expect("compliance/ has a parent").display();
    Err(format!(
        "{} is missing. Run {repository}/scripts/fetch-googlesql.sh, or set GOOGLESQL_DIR to a \
         complete checkout of the commit in {repository}/googlesql.pin.",
        dir.display(),
    ))
}

/// The files of the corpus that GoogleSQL's reference implementation executes.
pub fn corpus_files() -> Result<Vec<PathBuf>, String> {
    format::test_files(&testdata_dir("googlesql/compliance/testdata")?)
}
