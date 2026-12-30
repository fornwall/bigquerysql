use crate::ascii::{AsciiCase as _, has_identifier_spelling};
use crate::bigquery::RESERVED_KEYWORDS;
use crate::encoding::literal::escape_backquoted;

macro_rules! keywords {
    (reserved { $($reserved:ident)* } nonreserved { $($nonreserved:ident)* }) => {
        /// A GoogleSQL keyword, reserved ones first.
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[repr(u16)]
        pub(crate) enum Keyword {
            $($reserved,)*
            $($nonreserved,)*
        }

        impl Keyword {
            const EVERY: &[Keyword] = &[$(Keyword::$reserved,)* $(Keyword::$nonreserved,)*];
            const NAMES: &[&str] = &[$(stringify!($reserved),)* $(stringify!($nonreserved),)*];
            const RESERVED_COUNT: usize = [$(Keyword::$reserved),*].len();
        }
    };
}

#[rustfmt::skip]
keywords! {
    reserved {
        ALL AND ANY ARRAY AS ASC ASSERT_ROWS_MODIFIED AT BETWEEN BY CASE CAST COLLATE CONTAINS
        CREATE CROSS CUBE CURRENT DEFAULT DEFINE DESC DISTINCT ELSE END ENUM ESCAPE EXCEPT EXCLUDE
        EXISTS EXTRACT FALSE FETCH FOLLOWING FOR FROM FULL GROUP GROUPING GROUPS HASH HAVING IF
        IGNORE IN INNER INTERSECT INTERVAL INTO IS JOIN LATERAL LEFT LIKE LIMIT LOOKUP MERGE
        NATURAL NEW NO NOT NULL NULLS OF ON OR ORDER OUTER OVER PARTITION PRECEDING PROTO RANGE
        RECURSIVE RESPECT RIGHT ROLLUP ROWS SELECT SET SOME STRUCT TABLESAMPLE THEN TO TREAT TRUE
        UNBOUNDED UNION UNNEST USING WHEN WHERE WINDOW WITH WITHIN
    }
    nonreserved {
        ABORT ACCESS ACTION ACYCLIC ADD AFTER AGGREGATE AI ALIGN ALTER ALWAYS ANALYZE APPROX ARE
        ASCENDING ASSERT AUTO BACKWARDS BATCH BEGIN BIGDECIMAL BIGNUMERIC BREAK CALL CASCADE
        CHEAPEST CHECK CLAMPED CLONE CLUSTER COLUMN COLUMNS COMMIT CONDITION CONFLICT CONNECTION
        CONSTANT CONSTRAINT CONTINUE COPY CORRESPONDING COST CYCLE DATA DATA_POLICY DATABASE DATE
        DATETIME DECIMAL DECLARE DEFINER DELETE DELETION DEPTH DESCENDING DESCRIBE DESCRIPTOR
        DESTINATION DETACH DETERMINISTIC DO DROP DYNAMIC EDGE ELSEIF ENFORCED EPOCH ERROR EXCEPTION
        EXECUTE EXPLAIN EXPORT EXTEND EXTERNAL FILES FILL FILTER FINISH FIRST FOREIGN FORK FORMAT
        FORWARDS FUNCTION GENERATED GRANT GRAPH GRAPH_TABLE GROUP_ROWS HIDDEN IDENTITY IMMEDIATE
        IMMUTABLE IMPORT INCLUDE INCREMENT INDEX INOUT INPUT INSERT INTERLEAVE INVOKER ISOLATION
        ITERATE JSON KEY LABEL LABELED LANGUAGE LAST LEAVE LET LEVEL LIVE LOAD LOCALITY LOG LOOP
        MACRO MAP MATCH MATCH_RECOGNIZE MATCHED MATERIALIZED MAX MAXVALUE MEASURES MESSAGE METADATA
        METRICS MIN MINVALUE MODEL MODULE NAME NEXT NODE NODETACH NOTHING NULL_FILTERED NUMERIC
        OFFSET ONLY OPTIONAL OPTIONS ORIGIN OUT OUTPUT OVERWRITE PARENT PARTITIONS PAST PATH PATHS
        PATTERN PER PERCENT PERIOD PIVOT POLICIES POLICY PRIMARY PRIVATE PRIVILEGE PRIVILEGES
        PROCEDURE PROJECT PROPERTIES PROPERTY PUBLIC QUALIFY RAISE READ REBUILD REFERENCES REMOTE
        REMOVE RENAME REPEAT REPEATABLE REPLACE REPLACE_FIELDS REPLICA REPORT RESTRICT RESTRICTION
        RETURN RETURNS REVOKE ROLLBACK ROW RUN SAFE_CAST SCHEMA SEARCH SECURITY SEQUENCE SETS
        SHORTEST SHOW SIMPLE SKIP SNAPSHOT SOURCE SQL STABLE START STATIC_DESCRIBE STORED STORING
        STRICT SYSTEM SYSTEM_TIME TABLE TABLES TARGET TEE TEMP TEMPORARY TIME TIMESTAMP TRAIL
        TRANSACTION TRANSFORM TRUNCATE TYPE TYPES UNDROP UNIQUE UNKNOWN UNPIVOT UNTIL UPDATE VALUE
        VALUES VECTOR VERSION VIEW VIEWS VOLATILE WALK WEIGHT WHILE WRITE YIELD ZONE
    }
}

pub(crate) use Keyword as kw;

/// The keywords GoogleSQL lets a product choose to reserve.
const RESERVABLE_KEYWORDS: &[&str] = &["align", "graph_table", "match_recognize", "per", "qualify"];

const RESERVED: [bool; Keyword::EVERY.len()] = {
    let mut reserved = [false; Keyword::EVERY.len()];
    let mut i = 0;
    while i < reserved.len() {
        reserved[i] = i < Keyword::RESERVED_COUNT;
        let mut choice = 0;
        while choice < RESERVED_KEYWORDS.len() {
            reserved[i] |= str_eq(Keyword::NAMES[i], RESERVED_KEYWORDS[choice]);
            choice += 1;
        }
        i += 1;
    }
    reserved
};

impl Keyword {
    /// The keyword in upper case.
    pub(crate) const fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Whether BigQuery reserves the keyword, so that a bare name cannot use it.
    pub(crate) const fn is_reserved(self) -> bool {
        RESERVED[self as usize]
    }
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

const MAX_LEN: usize = {
    let mut max = 0;
    let mut i = 0;
    while i < Keyword::NAMES.len() {
        if Keyword::NAMES[i].len() > max {
            max = Keyword::NAMES[i].len();
        }
        i += 1;
    }
    max
};

const BUCKETS: usize = 26 * (MAX_LEN + 1);

const fn bucket(word: &[u8]) -> usize {
    (word[0].to_ascii_uppercase() - b'A') as usize * (MAX_LEN + 1) + word.len()
}

/// The keywords by first letter and length: those of bucket `b` are
/// `entries[starts[b]..starts[b + 1]]`.
struct KeywordIndex {
    starts: [u16; BUCKETS + 1],
    entries: [Keyword; Keyword::EVERY.len()],
}

static INDEX: KeywordIndex = {
    let mut starts = [0; BUCKETS + 1];
    let mut i = 0;
    while i < Keyword::EVERY.len() {
        starts[bucket(Keyword::NAMES[i].as_bytes()) + 1] += 1;
        i += 1;
    }
    let mut b = 0;
    while b < BUCKETS {
        starts[b + 1] += starts[b];
        b += 1;
    }
    let mut next = starts;
    let mut entries = [Keyword::EVERY[0]; Keyword::EVERY.len()];
    let mut i = 0;
    while i < Keyword::EVERY.len() {
        let b = bucket(Keyword::NAMES[i].as_bytes());
        entries[next[b] as usize] = Keyword::EVERY[i];
        next[b] += 1;
        i += 1;
    }
    KeywordIndex { starts, entries }
};

/// The keyword `word` is in any letter case.
pub(crate) fn lookup(word: &[u8]) -> Option<Keyword> {
    if word.len() > MAX_LEN || !word.first()?.is_ascii_alphabetic() {
        return None;
    }
    let bucket = bucket(word);
    let (start, end) = (INDEX.starts[bucket], INDEX.starts[bucket + 1]);
    INDEX.entries[start as usize..end as usize]
        .iter()
        .copied()
        .find(|keyword| is_spelling(word, keyword.as_str().as_bytes()))
}

/// Whether `word` is `name` in any letter case, for a `word` of the same length.
fn is_spelling(word: &[u8], name: &[u8]) -> bool {
    let mut bytes = word.iter().zip(name);
    bytes.all(|(byte, upper)| byte == upper || byte & !0x20 == *upper)
}

/// Names GoogleSQL backquotes although they are not reserved.
const BACKQUOTED_NAMES: &[&str] = &[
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

fn needs_backquotes(name: &str) -> bool {
    !has_identifier_spelling(name)
        || lookup(name.as_bytes())
            .is_some_and(|keyword| (keyword as usize) < Keyword::RESERVED_COUNT)
        || RESERVABLE_KEYWORDS
            .iter()
            .chain(BACKQUOTED_NAMES)
            .any(|quoted| quoted.eq_ignore_case(name))
}

/// Writes `name` as a GoogleSQL identifier: unchanged when it may stand unquoted, otherwise
/// backquoted and escaped, as for a reserved keyword or a name with other characters.
pub fn to_identifier_literal(name: &str) -> String {
    if needs_backquotes(name) {
        to_always_quoted_identifier_literal(name)
    } else {
        name.to_string()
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
    fn lookup_finds_every_keyword_in_any_case_and_nothing_else() {
        let linear_scan = |word: &[u8]| {
            let mut keywords = Keyword::EVERY.iter().copied();
            keywords.find(|keyword| keyword.as_str().as_bytes().eq_ignore_ascii_case(word))
        };
        let mut words: Vec<String> = Vec::new();
        for name in Keyword::NAMES {
            assert!(lookup(name.as_bytes()).is_some(), "{name}");
            #[rustfmt::skip]
            words.extend([
                name.to_string(), name.to_ascii_lowercase(), format!("{name}x"), name[1..].to_string(),
                name.char_indices().map(|(i, c)| if i % 2 == 0 { c.to_ascii_lowercase() } else { c }).collect(),
            ]);
        }
        #[rustfmt::skip]
        words.extend([
            String::new(), "_".into(), "_select".into(), "1select".into(), "é".into(),
            "sélect".into(), "a".repeat(MAX_LEN + 1), "a".repeat(MAX_LEN),
        ]);
        let words = words.iter().map(String::as_bytes);
        for word in words.chain([&b"\xff\xfe"[..], b"sele\xffct", b"\x00", b"select\x00"]) {
            assert_eq!(lookup(word), linear_scan(word), "{word:?}");
        }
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
