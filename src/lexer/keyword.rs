use crate::ascii::lower;
use crate::encoding::literal::escape_backquoted;

pub(crate) const RESERVED_KEYWORDS: &[&str] = &[
    "all",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "assert_rows_modified",
    "at",
    "between",
    "by",
    "case",
    "cast",
    "collate",
    "contains",
    "create",
    "cross",
    "cube",
    "current",
    "default",
    "define",
    "desc",
    "distinct",
    "else",
    "end",
    "enum",
    "escape",
    "except",
    "exclude",
    "exists",
    "extract",
    "false",
    "fetch",
    "following",
    "for",
    "from",
    "full",
    "group",
    "grouping",
    "groups",
    "hash",
    "having",
    "if",
    "ignore",
    "in",
    "inner",
    "intersect",
    "interval",
    "into",
    "is",
    "join",
    "lateral",
    "left",
    "like",
    "limit",
    "lookup",
    "merge",
    "natural",
    "new",
    "no",
    "not",
    "null",
    "nulls",
    "of",
    "on",
    "or",
    "order",
    "outer",
    "over",
    "partition",
    "preceding",
    "proto",
    "range",
    "recursive",
    "respect",
    "right",
    "rollup",
    "rows",
    "select",
    "set",
    "some",
    "struct",
    "tablesample",
    "then",
    "to",
    "treat",
    "true",
    "unbounded",
    "union",
    "unnest",
    "using",
    "when",
    "where",
    "window",
    "with",
    "within",
];

const NONRESERVED_KEYWORDS: &[&str] = &[
    "abort",
    "access",
    "action",
    "acyclic",
    "add",
    "after",
    "aggregate",
    "ai",
    "align",
    "alter",
    "always",
    "analyze",
    "approx",
    "are",
    "ascending",
    "assert",
    "auto",
    "backwards",
    "batch",
    "begin",
    "bigdecimal",
    "bignumeric",
    "break",
    "call",
    "cascade",
    "cheapest",
    "check",
    "clamped",
    "clone",
    "cluster",
    "column",
    "columns",
    "commit",
    "condition",
    "conflict",
    "connection",
    "constant",
    "constraint",
    "continue",
    "copy",
    "corresponding",
    "cost",
    "cycle",
    "data",
    "data_policy",
    "database",
    "date",
    "datetime",
    "decimal",
    "declare",
    "definer",
    "delete",
    "deletion",
    "depth",
    "descending",
    "describe",
    "descriptor",
    "destination",
    "detach",
    "deterministic",
    "do",
    "drop",
    "dynamic",
    "edge",
    "elseif",
    "enforced",
    "epoch",
    "error",
    "exception",
    "execute",
    "explain",
    "export",
    "extend",
    "external",
    "files",
    "fill",
    "filter",
    "finish",
    "first",
    "foreign",
    "fork",
    "format",
    "forwards",
    "function",
    "generated",
    "grant",
    "graph",
    "graph_table",
    "group_rows",
    "hidden",
    "identity",
    "immediate",
    "immutable",
    "import",
    "include",
    "increment",
    "index",
    "inout",
    "input",
    "insert",
    "interleave",
    "invoker",
    "isolation",
    "iterate",
    "json",
    "key",
    "label",
    "labeled",
    "language",
    "last",
    "leave",
    "let",
    "level",
    "live",
    "load",
    "locality",
    "log",
    "loop",
    "macro",
    "map",
    "match",
    "match_recognize",
    "matched",
    "materialized",
    "max",
    "maxvalue",
    "measures",
    "message",
    "metadata",
    "metrics",
    "min",
    "minvalue",
    "model",
    "module",
    "name",
    "next",
    "node",
    "nodetach",
    "nothing",
    "null_filtered",
    "numeric",
    "offset",
    "only",
    "optional",
    "options",
    "origin",
    "out",
    "output",
    "overwrite",
    "parent",
    "partitions",
    "past",
    "path",
    "paths",
    "pattern",
    "per",
    "percent",
    "period",
    "pivot",
    "policies",
    "policy",
    "primary",
    "private",
    "privilege",
    "privileges",
    "procedure",
    "project",
    "properties",
    "property",
    "public",
    "qualify",
    "raise",
    "read",
    "rebuild",
    "references",
    "remote",
    "remove",
    "rename",
    "repeat",
    "repeatable",
    "replace",
    "replace_fields",
    "replica",
    "report",
    "restrict",
    "restriction",
    "return",
    "returns",
    "revoke",
    "rollback",
    "row",
    "run",
    "safe_cast",
    "schema",
    "search",
    "security",
    "sequence",
    "sets",
    "shortest",
    "show",
    "simple",
    "skip",
    "snapshot",
    "source",
    "sql",
    "stable",
    "start",
    "static_describe",
    "stored",
    "storing",
    "strict",
    "system",
    "system_time",
    "table",
    "tables",
    "target",
    "tee",
    "temp",
    "temporary",
    "time",
    "timestamp",
    "trail",
    "transaction",
    "transform",
    "truncate",
    "type",
    "types",
    "undrop",
    "unique",
    "unknown",
    "unpivot",
    "until",
    "update",
    "value",
    "values",
    "vector",
    "version",
    "view",
    "views",
    "volatile",
    "walk",
    "weight",
    "while",
    "write",
    "yield",
    "zone",
];

pub(crate) const RESERVABLE_KEYWORDS: &[&str] =
    &["align", "graph_table", "match_recognize", "per", "qualify"];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct KeywordId(u16);

impl KeywordId {
    pub(crate) const fn of(word: &str) -> KeywordId {
        if let Some(i) = binary_search(RESERVED_KEYWORDS, word) {
            return KeywordId(i as u16);
        }
        if let Some(i) = binary_search(NONRESERVED_KEYWORDS, word) {
            return KeywordId((RESERVED_KEYWORDS.len() + i) as u16);
        }
        panic!("not a GoogleSQL keyword (and keyword tables are lowercase)");
    }

    pub(crate) const fn as_str(self) -> &'static str {
        keyword_at(self.0 as usize)
    }
}

impl std::fmt::Debug for KeywordId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

macro_rules! kw {
    ($word:literal) => {{
        const ID: $crate::lexer::keyword::KeywordId = $crate::lexer::keyword::KeywordId::of($word);
        ID
    }};
}
pub(crate) use kw;

pub(crate) mod id {
    use super::KeywordId;

    macro_rules! ids {
        ($($name:ident = $word:literal,)*) => {
            $(pub(crate) const $name: KeywordId = kw!($word);)*
        };
    }

    ids! {
        ADD = "add",
        ALL = "all",
        ALTER = "alter",
        ANY = "any",
        ARRAY = "array",
        CASE = "case",
        CAST = "cast",
        DROP = "drop",
        EXCEPT = "except",
        EXISTS = "exists",
        EXTRACT = "extract",
        FALSE = "false",
        FOLLOWING = "following",
        INTERSECT = "intersect",
        INTERVAL = "interval",
        LIMIT = "limit",
        NEW = "new",
        NOT = "not",
        NULL = "null",
        ORDER = "order",
        PRECEDING = "preceding",
        RANGE = "range",
        REBUILD = "rebuild",
        RENAME = "rename",
        REPLACE = "replace",
        SET = "set",
        SOME = "some",
        STRUCT = "struct",
        TRUE = "true",
        UNION = "union",
        WITH = "with",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Keyword {
    pub id: KeywordId,
    pub reserved: bool,
}

pub(crate) const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub(crate) const fn str_lt(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

const fn binary_search(table: &[&str], word: &str) -> Option<usize> {
    let (mut lo, mut hi) = (0, table.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if str_lt(table[mid], word) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo < table.len() && str_eq(table[lo], word) {
        Some(lo)
    } else {
        None
    }
}

const fn is_strictly_sorted(table: &[&str]) -> bool {
    let mut i = 1;
    while i < table.len() {
        if !str_lt(table[i - 1], table[i]) {
            return false;
        }
        i += 1;
    }
    true
}

const _: () = {
    assert!(
        is_strictly_sorted(RESERVED_KEYWORDS),
        "RESERVED_KEYWORDS must be sorted and duplicate-free"
    );
    assert!(
        is_strictly_sorted(NONRESERVED_KEYWORDS),
        "NONRESERVED_KEYWORDS must be sorted and duplicate-free"
    );
    assert!(
        is_strictly_sorted(RESERVABLE_KEYWORDS),
        "RESERVABLE_KEYWORDS must be sorted and duplicate-free"
    );
    assert!(
        is_strictly_sorted(MUST_BACKQUOTE_KEYWORDS),
        "MUST_BACKQUOTE_KEYWORDS must be sorted and duplicate-free"
    );
};

const KW_COUNT: usize = RESERVED_KEYWORDS.len() + NONRESERVED_KEYWORDS.len();

const fn keyword_at(i: usize) -> &'static str {
    if i < RESERVED_KEYWORDS.len() {
        RESERVED_KEYWORDS[i]
    } else {
        NONRESERVED_KEYWORDS[i - RESERVED_KEYWORDS.len()]
    }
}

const fn reserved_at(i: usize) -> bool {
    i < RESERVED_KEYWORDS.len()
        || crate::bigquery::reserves_keyword(NONRESERVED_KEYWORDS[i - RESERVED_KEYWORDS.len()])
}

const KW_MAX_LEN: usize = {
    let mut max = 0;
    let mut i = 0;
    while i < KW_COUNT {
        let len = keyword_at(i).len();
        if len > max {
            max = len;
        }
        i += 1;
    }
    max
};

const KW_BUCKETS: usize = 26 * (KW_MAX_LEN + 1);

const fn bucket_at(i: usize) -> usize {
    let word = keyword_at(i).as_bytes();
    (word[0] - b'a') as usize * (KW_MAX_LEN + 1) + word.len()
}

struct KeywordIndex {
    starts: [u16; KW_BUCKETS + 1],
    entries: [(u16, bool); KW_COUNT],
}

const fn build_keyword_index() -> KeywordIndex {
    let mut starts = [0u16; KW_BUCKETS + 1];
    let mut i = 0;
    while i < KW_COUNT {
        starts[bucket_at(i) + 1] += 1;
        i += 1;
    }
    let mut b = 0;
    while b < KW_BUCKETS {
        starts[b + 1] += starts[b];
        b += 1;
    }
    let mut cursor = starts;
    let mut entries = [(0u16, false); KW_COUNT];
    let mut i = 0;
    while i < KW_COUNT {
        let b = bucket_at(i);
        entries[cursor[b] as usize] = (i as u16, reserved_at(i));
        cursor[b] += 1;
        i += 1;
    }
    KeywordIndex { starts, entries }
}

static KW_INDEX: KeywordIndex = build_keyword_index();

pub(crate) fn lookup(word: &[u8]) -> Option<Keyword> {
    let len = word.len();
    if len == 0 || len > KW_MAX_LEN {
        return None;
    }
    let first = word[0].to_ascii_lowercase();
    if !first.is_ascii_lowercase() {
        return None;
    }
    let bucket = (first - b'a') as usize * (KW_MAX_LEN + 1) + len;
    let (lo, hi) = (
        KW_INDEX.starts[bucket] as usize,
        KW_INDEX.starts[bucket + 1] as usize,
    );
    for &(i, reserved) in &KW_INDEX.entries[lo..hi] {
        let name = keyword_at(i as usize);
        if name.as_bytes().eq_ignore_ascii_case(word) {
            return Some(Keyword {
                id: KeywordId(i),
                reserved,
            });
        }
    }
    None
}

const MUST_BACKQUOTE_KEYWORDS: &[&str] = &[
    "access",
    "clamped",
    "current_date",
    "current_datetime",
    "current_time",
    "current_timestamp",
    "current_timestamp_micros",
    "current_timestamp_millis",
    "current_timestamp_seconds",
    "epoch",
    "function",
    "inout",
    "out",
    "policy",
    "replace",
    "row",
    "safe_cast",
    "update",
];

fn is_reserved_for_quoting(lower: &str) -> bool {
    RESERVED_KEYWORDS.binary_search(&lower).is_ok() || RESERVABLE_KEYWORDS.contains(&lower)
}

fn is_valid_unquoted_identifier(name: &str, lowered: &str) -> bool {
    let Some((&first, rest)) = name.as_bytes().split_first() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && rest.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_')
        && !is_reserved_for_quoting(lowered)
}

/// Writes `name` as a GoogleSQL identifier: unchanged when it may stand unquoted, otherwise
/// backquoted and escaped, as for a reserved keyword or a name with other characters.
pub fn to_identifier_literal(name: &str) -> String {
    let lowered = lower(name);
    if is_valid_unquoted_identifier(name, lowered.as_str())
        && MUST_BACKQUOTE_KEYWORDS
            .binary_search(&lowered.as_str())
            .is_err()
    {
        name.to_string()
    } else {
        to_always_quoted_identifier_literal(name)
    }
}

/// Writes `name` as a backquoted, escaped GoogleSQL identifier.
pub fn to_always_quoted_identifier_literal(name: &str) -> String {
    format!("`{}`", escape_backquoted(name))
}

pub(crate) fn to_path_literal(names: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let mut literal = String::new();
    for (at, name) in names.into_iter().enumerate() {
        if at > 0 {
            literal.push('.');
        }
        literal.push_str(&to_identifier_literal(name.as_ref()));
    }
    literal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_keyword_classes_are_disjoint() {
        for kw in RESERVED_KEYWORDS {
            assert!(
                NONRESERVED_KEYWORDS.binary_search(kw).is_err(),
                "{kw} is in both tables"
            );
        }
    }

    #[test]
    fn the_bucket_index_finds_exactly_what_a_linear_scan_finds() {
        fn linear_scan(word: &[u8]) -> Option<Keyword> {
            let lower = String::from_utf8_lossy(word).to_ascii_lowercase();
            if let Some(i) = RESERVED_KEYWORDS.iter().position(|w| **w == *lower) {
                return Some(Keyword {
                    id: KeywordId(i as u16),
                    reserved: true,
                });
            }
            let i = NONRESERVED_KEYWORDS.iter().position(|w| **w == *lower)?;
            let name = &NONRESERVED_KEYWORDS[i];
            Some(Keyword {
                id: KeywordId((RESERVED_KEYWORDS.len() + i) as u16),
                reserved: RESERVABLE_KEYWORDS.contains(name)
                    && crate::bigquery::reserves_keyword(name),
            })
        }

        let mut probes: Vec<String> = Vec::new();
        for kw in RESERVED_KEYWORDS.iter().chain(NONRESERVED_KEYWORDS) {
            probes.push(kw.to_string());
            probes.push(kw.to_ascii_uppercase());
            #[rustfmt::skip]
            probes.push(kw.char_indices().map(|(i, c)| if i % 2 == 0 { c.to_ascii_uppercase() } else { c }).collect());
            probes.push(format!("{kw}x"));
            probes.push(kw[..kw.len() - 1].to_string());
        }
        #[rustfmt::skip]
        probes.extend([
            String::new(), "_".into(), "_select".into(), "1select".into(), "é".into(),
            "sélect".into(), "a".repeat(KW_MAX_LEN + 1), "a".repeat(KW_MAX_LEN),
        ]);
        for probe in &probes {
            assert_eq!(
                lookup(probe.as_bytes()),
                linear_scan(probe.as_bytes()),
                "lookup({probe:?})"
            );
        }
        for bytes in [&b"\xff\xfe"[..], b"sele\xffct", b"\x00", b"select\x00"] {
            assert_eq!(lookup(bytes), linear_scan(bytes), "lookup({bytes:?})");
        }
        let longest = RESERVED_KEYWORDS
            .iter()
            .chain(NONRESERVED_KEYWORDS)
            .max_by_key(|kw| kw.len())
            .unwrap();
        assert_eq!(longest.len(), KW_MAX_LEN);
        assert!(lookup(longest.to_ascii_uppercase().as_bytes()).is_some());
    }

    #[test]
    fn only_keywords_and_special_names_are_backquoted() {
        for (name, want) in [
            ("abc", "abc"),
            ("_x9", "_x9"),
            ("date", "date"),
            ("offset", "offset"),
            ("select", "`select`"),
            ("SELECT", "`SELECT`"),
            ("qualify", "`qualify`"),
            ("function", "`function`"),
            ("clamped", "`clamped`"),
            ("123", "`123`"),
            ("foo.bar", "`foo.bar`"),
            ("foo-123", "`foo-123`"),
            ("", "``"),
            ("abc'def", "`abc'def`"),
            ("abc\"def", "`abc\"def`"),
            ("abc`def", "`abc\\`def`"),
        ] {
            assert_eq!(to_identifier_literal(name), want, "{name:?}");
        }
    }

    #[test]
    fn always_quoted_form_quotes_and_escapes_every_name() {
        for (name, want) in [
            ("abc", "`abc`"),
            ("select", "`select`"),
            ("a`b", "`a\\`b`"),
            ("a\\b", "`a\\\\b`"),
            ("a\nb", "`a\\nb`"),
            ("a\u{7}z", "`a\\x07z`"),
            ("a\u{7}b", "`a\\x07\\x62`"),
        ] {
            assert_eq!(to_always_quoted_identifier_literal(name), want, "{name:?}");
        }
    }

    #[test]
    fn a_path_literal_quotes_each_name_on_its_own_and_joins_them_with_dots() {
        assert_eq!(to_path_literal(["catalog", "Graph"]), "catalog.Graph");
        assert_eq!(
            to_path_literal(["my-project", "select", "a.b"]),
            "`my-project`.`select`.`a.b`"
        );
        assert_eq!(to_path_literal(["only"]), "only");
        assert_eq!(to_path_literal([""; 0]), "");
    }
}
