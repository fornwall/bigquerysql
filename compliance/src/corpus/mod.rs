use std::path::PathBuf;

pub mod format;

const PIN: &str = "googlesql.pin";

pub const CORPUS: &str = "googlesql/compliance/testdata";

fn ancestors_find(suffix: &str) -> Option<PathBuf> {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|dir| dir.join(suffix))
        .find(|p| p.exists())
}

fn override_dir() -> Option<PathBuf> {
    std::env::var_os("GOOGLESQL_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

fn pin_field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next()? == key)
            .then(|| words.next())?
            .map(str::to_owned)
    })
}

fn pinned_commit() -> Option<String> {
    let text = std::fs::read_to_string(ancestors_find(PIN)?).ok()?;
    pin_field(&text, "commit")
}

fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("googlesql-src"));
    }
    let home = std::env::var_os("HOME").filter(|d| !d.is_empty())?;
    Some(PathBuf::from(home).join(".cache/googlesql-src"))
}

pub fn checkout_root() -> Option<PathBuf> {
    if let Some(dir) = override_dir() {
        return Some(dir);
    }
    let commit = pinned_commit()?;
    let cache = cache_dir()?;
    let tree = cache.join(format!("googlesql-{commit}"));
    tree.join(".git").exists().then_some(tree)
}

/// `name` under this repository's root, absolute so that the hint also reads
/// correctly from a downstream checkout that links this crate by path.
fn in_repository(name: &str) -> String {
    ancestors_find(PIN)
        .and_then(|pin| Some(pin.parent()?.join(name)))
        .map_or_else(|| name.to_owned(), |path| path.display().to_string())
}

pub fn missing() -> String {
    format!(
        "no upstream GoogleSQL checkout. Run `{}` to check out the commit \
         pinned in {}, or set GOOGLESQL_DIR=/path/to/googlesql.",
        in_repository("scripts/fetch-googlesql.sh"),
        in_repository(PIN),
    )
}

pub fn incomplete() -> String {
    let fetch = in_repository("scripts/fetch-googlesql.sh");
    if override_dir().is_some() {
        format!(
            "GOOGLESQL_DIR points at a checkout without it: point it at a complete \
             googlesql checkout, or unset it for the tree `{fetch}` fetches."
        )
    } else {
        format!(
            "The checkout is incomplete — re-run `{fetch}`, which repairs it in \
             place from the local objects, or set GOOGLESQL_DIR=/path/to/googlesql."
        )
    }
}

/// The directory `relative` names under the upstream checkout.
pub fn testdata_dir(relative: &str) -> Result<PathBuf, String> {
    let root = checkout_root().ok_or_else(missing)?;
    let dir = root.join(relative);
    if dir.is_dir() {
        return Ok(dir);
    }
    Err(format!(
        "the upstream checkout at {} has no {relative}. {}",
        root.display(),
        incomplete(),
    ))
}

pub fn corpus_dir() -> Result<PathBuf, String> {
    testdata_dir(CORPUS)
}

pub fn corpus_files() -> Result<Vec<PathBuf>, String> {
    format::try_test_files(&corpus_dir()?)
}
