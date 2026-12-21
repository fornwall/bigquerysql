use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::feature::{self, FEATURES, Features};

pub fn assert_every_directive_is_recognized<'a, C>(
    cases: &'a [C],
    directives: impl Fn(&'a C) -> &'a BTreeSet<String>,
    key: impl Fn(&'a C) -> String,
) {
    let mut unrecognized: BTreeMap<&'a str, String> = BTreeMap::new();
    for case in cases {
        for name in directives(case) {
            unrecognized.entry(name).or_insert_with(|| key(case));
        }
    }
    assert!(
        unrecognized.is_empty(),
        "the corpus writes {} directive(s) `Settings::apply` neither applies nor ignores by \
         name.\nRead each one, or give it an arm saying why it changes nothing this harness \
         measures:\n{}",
        unrecognized.len(),
        unrecognized
            .iter()
            .map(|(name, key)| format!("  [{name}]\n    first seen at: {key}"))
            .collect::<Vec<String>>()
            .join("\n"),
    );
}

pub fn split_on_line<'a>(text: &'a str, sep: &str) -> Vec<Vec<&'a str>> {
    split_sections(text.split('\n'), sep)
}

pub fn test_files(dir: &Path) -> Vec<PathBuf> {
    try_test_files(dir).unwrap_or_else(|why| panic!("{why}"))
}

pub fn try_test_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("corpus not readable at {}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries
        .map(|e| {
            e.map(|e| e.path())
                .map_err(|e| format!("corpus entry not readable under {}: {e}", dir.display()))
        })
        .collect::<Result<Vec<PathBuf>, String>>()?;
    paths.retain(|p| p.extension().is_some_and(|x| x == "test"));
    paths.sort();
    Ok(paths)
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string()
}

fn split_sections<'a>(lines: impl Iterator<Item = &'a str>, sep: &str) -> Vec<Vec<&'a str>> {
    let mut groups = vec![Vec::new()];
    for line in lines {
        if line == sep {
            groups.push(Vec::new());
        } else {
            groups.last_mut().expect("non-empty").push(line);
        }
    }
    groups
}

pub fn head_line<'a>(section: &[&'a str]) -> Option<&'a str> {
    section.iter().find(|l| !l.trim().is_empty()).copied()
}

pub fn strip_leading_comments<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let start = lines
        .iter()
        .take_while(|line| line.is_empty() || line.starts_with('#'))
        .count();
    &lines[start..]
}

fn strip_trailing_comments<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty() && !line.starts_with('#'))
        .map_or(0, |last| last + 1);
    &lines[..end]
}

pub fn unescape_line(line: &str) -> &str {
    let bytes = line.as_bytes();
    if bytes.first() == Some(&b'\\') && matches!(bytes.get(1), Some(b'#' | b'-' | b'=' | b'\\')) {
        &line[1..]
    } else {
        line
    }
}

fn directive_bodies(line: &str) -> Option<(Vec<&str>, &str)> {
    let mut rest = line;
    let mut bodies = Vec::new();
    while let Some(open) = rest.strip_prefix('[') {
        let close = open.find(']')?;
        bodies.push(&open[..close]);
        rest = open[close + 1..].trim_start();
    }
    (!bodies.is_empty() && bodies.iter().all(|b| is_directive_name(b))).then_some((bodies, rest))
}

fn strip_default_prefix(body: &str) -> Option<&str> {
    let (head, rest) = body.split_at_checked("default ".len())?;
    head.eq_ignore_ascii_case("default ")
        .then(|| rest.trim_start())
}

fn is_directive_name(body: &str) -> bool {
    let named = strip_default_prefix(body).unwrap_or(body).trim();
    let name = named.split('=').next().unwrap_or("").trim_end();
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn substitution_text(s: &str) -> String {
    if s == "<empty>" {
        String::new()
    } else {
        s.to_string()
    }
}

/// Upstream prints each recorded output section on its own, separated by a bare
/// `--` line, and a case whose root reads the whole run compares them joined.
pub const SECTION_SEPARATOR: &str = "\n--\n";

/// The one expectation a run of recorded sections stands for.
pub fn joined_sections(parts: &[&Expected]) -> Option<Expected> {
    match parts {
        [] => None,
        [only] => Some((*only).clone()),
        many => Some(Expected::Tree(
            many.iter()
                .map(|e| e.text())
                .collect::<Vec<&str>>()
                .join(SECTION_SEPARATOR),
        )),
    }
}

pub fn escape_one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

pub fn unescape_one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn looks_like_position(s: &str) -> bool {
    s.split_once(':').is_some_and(|(line, col)| {
        !line.is_empty()
            && !col.is_empty()
            && line.bytes().chain(col.bytes()).all(|b| b.is_ascii_digit())
    })
}

pub fn split_position(message: &str) -> (&str, Option<&str>) {
    if let Some(open) = message.rfind(" [at ") {
        let inside = &message[open + " [at ".len()..];
        if let Some(inside) = inside.strip_suffix(']')
            && looks_like_position(inside)
        {
            return (&message[..open], Some(inside));
        }
    }
    (message, None)
}

/// `split_position`'s twin for the other of the two position notations this
/// crate reads. GoogleSQL records ` [at L:C]`; BigQuery, and so bigquerysql's own
/// errors, write ` at [L:C]`.
pub fn split_bigquery_position(message: &str) -> (&str, Option<&str>) {
    let Some((head, span)) = message
        .strip_suffix(']')
        .and_then(|rest| rest.rsplit_once(" at ["))
    else {
        return (message, None);
    };
    if looks_like_position(span) {
        (head, Some(span))
    } else {
        (message, None)
    }
}

pub fn set_language_features(
    value: &str,
    features: &mut Features,
    unmodelled: &mut BTreeSet<String>,
) {
    features.clear();
    unmodelled.clear();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part {
            "NONE" => {}
            "MAXIMUM" => {
                features.extend(FEATURES.iter().filter(|f| f.in_maximum).map(|f| f.name));
            }
            "ALL" => features.extend(FEATURES.iter().map(|f| f.name)),
            _ => {
                let (enable, name) = match part.split_at_checked(1) {
                    Some(("+", rest)) => (true, rest),
                    Some(("-", rest)) => (false, rest),
                    _ => continue,
                };
                match feature::find(name) {
                    Some(feature) if enable => {
                        features.insert(feature.name);
                    }
                    Some(feature) => {
                        features.remove(feature.name);
                    }
                    None if enable => {
                        unmodelled.insert(name.to_string());
                    }
                    None => {}
                }
            }
        }
    }
}

pub trait CaseSettings: Clone + Default {
    fn apply(&mut self, name: &str, value: &str);

    fn strip_trailing_newline(&self) -> bool {
        false
    }
}

pub fn apply_directive<S: CaseSettings>(body: &str, effective: &mut S, defaults: &mut S) {
    let (is_default, body) = match strip_default_prefix(body) {
        Some(rest) => (true, rest.trim()),
        None => (false, body.trim()),
    };
    let (name, value) = match body.split_once('=') {
        Some((n, v)) => (n.trim(), v.trim()),
        None => (body, ""),
    };
    effective.apply(name, value);
    if is_default {
        defaults.apply(name, value);
    }
}

fn build_input<S: CaseSettings>(text: &str, defaults: &S) -> (S, S, String) {
    let mut effective = defaults.clone();
    let mut file_defaults = defaults.clone();

    let lines: Vec<&str> = text.split('\n').collect();
    let mut start = 0;
    let mut trailer = "";
    while start < lines.len() {
        let line = lines[start].trim();
        if line.is_empty() {
            start += 1;
        } else if let Some((bodies, rest)) = directive_bodies(line) {
            for body in bodies {
                apply_directive(body, &mut effective, &mut file_defaults);
            }
            start += 1;
            if !rest.is_empty() {
                trailer = rest;
                break;
            }
        } else {
            break;
        }
    }

    let mut sql = String::new();
    if !trailer.is_empty() {
        sql.push_str(trailer);
        sql.push('\n');
    }
    for line in &lines[start..] {
        sql.push_str(unescape_line(line));
        sql.push('\n');
    }
    if effective.strip_trailing_newline() {
        sql.pop();
    }
    (effective, file_defaults, sql)
}

#[derive(Debug)]
pub struct RawCase<S> {
    pub settings: S,
    pub sql: String,
    pub substitution: Option<String>,
    pub occurrence: usize,
}

pub fn read_cases<S: CaseSettings, G, C>(
    text: &str,
    read_outputs: impl Fn(&[Vec<&str>]) -> G,
    mut build: impl FnMut(&G, RawCase<S>) -> C,
) -> Vec<C> {
    let mut defaults = S::default();
    let mut out: Vec<C> = Vec::new();
    let mut seen: HashMap<(String, Option<String>), usize> = HashMap::new();

    for raw_case in split_on_line(text, "==") {
        if raw_case.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        let sections = split_sections(raw_case.iter().copied(), "--");
        let (input_lines, outputs) = sections.split_first().expect("at least one section");
        let groups = read_outputs(outputs);

        let input_text = strip_trailing_comments(strip_leading_comments(input_lines)).join("\n");
        let mut case_defaults: Option<S> = None;

        for variant in &expand_alternations(&input_text) {
            let (effective, file_defaults, sql) = build_input(&variant.text, &defaults);
            case_defaults = Some(file_defaults);
            let counter = seen
                .entry((sql.clone(), variant.substitution.clone()))
                .or_insert(0);
            *counter += 1;
            out.push(build(
                &groups,
                RawCase {
                    settings: effective,
                    sql,
                    substitution: variant.substitution.clone(),
                    occurrence: *counter,
                },
            ));
        }
        if let Some(d) = case_defaults {
            defaults = d;
        }
    }
    out
}

pub fn case_key(file: &str, sql: &str, substitution: Option<&str>, occurrence: usize) -> String {
    let mut key = format!("{file} :: {}", escape_one_line(sql));
    if let Some(sub) = substitution {
        key.push_str(" :: {{");
        key.push_str(&escape_one_line(sub));
        key.push_str("}}");
    }
    if occurrence > 1 {
        key.push_str(&format!(" :: #{occurrence}"));
    }
    key
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Tree(String),
    Error {
        line: String,
        message: String,
        position: Option<String>,
    },
}

impl Expected {
    pub fn error(line: impl Into<String>) -> Self {
        let line = line.into();
        let (message, position) = split_position(&line);
        Self::Error {
            message: message.to_owned(),
            position: position.map(str::to_owned),
            line,
        }
    }

    /// The recorded section: the tree, or the whole error line.
    pub fn text(&self) -> &str {
        match self {
            Expected::Tree(tree) => tree,
            Expected::Error { line, .. } => line,
        }
    }
}

pub fn expected_from_lines(section: &[&str]) -> Option<Expected> {
    let mut lines: &[&str] = section;
    while lines
        .last()
        .is_some_and(|l| l.trim().is_empty() || l.starts_with("# POST-COMMENT "))
    {
        lines = &lines[..lines.len() - 1];
    }
    let lines: Vec<&str> = lines.iter().map(|l| unescape_line(l)).collect();
    let first = lines.first()?;

    if first.starts_with("ERROR: ") {
        let end = lines
            .iter()
            .position(|l| split_position(l).1.is_some())
            .map_or(1, |i| i + 1);
        return Some(Expected::error(lines[..end].join("\n")));
    }
    Some(Expected::Tree(lines.join("\n")))
}

pub fn is_alternation_group_header(section: &[&str]) -> bool {
    head_line(section).is_some_and(|h| h.starts_with("ALTERNATION GROUP"))
}

pub fn alternation_group_substitutions(section: &[&str]) -> Option<Vec<String>> {
    let header = section.iter().position(|l| !l.trim().is_empty())?;
    let head = section[header];
    if let Some(rest) = head.strip_prefix("ALTERNATION GROUPS:") {
        debug_assert!(rest.trim().is_empty());
        Some(
            section[header + 1..]
                .iter()
                .filter(|l| !l.trim().is_empty())
                .map(|l| substitution_text(l.strip_prefix("    ").unwrap_or(l)))
                .collect(),
        )
    } else {
        head.strip_prefix("ALTERNATION GROUP:")
            .map(|rest| vec![substitution_text(rest.strip_prefix(' ').unwrap_or(rest))])
    }
}

pub fn next_alternation_group(outputs: &[Vec<&str>], from: usize) -> usize {
    let mut i = from;
    while i < outputs.len() && !is_alternation_group_header(&outputs[i]) {
        i += 1;
    }
    i
}

const MAX_EXPANSIONS: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Variant {
    pub text: String,
    pub substitution: Option<String>,
}

fn expand_alternations(input: &str) -> Vec<Variant> {
    enum Seg<'a> {
        Lit(&'a str),
        Group(Vec<String>),
    }

    let mut segs = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut lit_start = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && bytes.get(i + 1) == Some(&b'{')
            && let Some(rel) = input[i + 2..].find("}}")
        {
            let end = i + 2 + rel;
            if lit_start < i {
                segs.push(Seg::Lit(&input[lit_start..i]));
            }
            segs.push(Seg::Group(split_alternatives(&input[i + 2..end])));
            i = end + 2;
            lit_start = i;
            continue;
        }
        i += 1;
    }
    if lit_start < input.len() {
        segs.push(Seg::Lit(&input[lit_start..]));
    }

    let group_sizes: Vec<usize> = segs
        .iter()
        .filter_map(|s| match s {
            Seg::Group(alts) => Some(alts.len()),
            Seg::Lit(_) => None,
        })
        .collect();
    if group_sizes.is_empty() {
        return vec![Variant {
            text: input.to_string(),
            substitution: None,
        }];
    }

    let total = group_sizes
        .iter()
        .fold(1usize, |total, &size| total.saturating_mul(size));
    assert!(
        total <= MAX_EXPANSIONS,
        "alternation template expands to {total} variants, over the {MAX_EXPANSIONS} cap",
    );
    let mut out = Vec::with_capacity(total);
    let mut choice = vec![0usize; group_sizes.len()];
    loop {
        let mut text = String::with_capacity(input.len());
        let mut chosen: Vec<&str> = Vec::with_capacity(group_sizes.len());
        let mut g = 0;
        for seg in &segs {
            match seg {
                Seg::Lit(t) => text.push_str(t),
                Seg::Group(alts) => {
                    let alt = alts[choice[g]].as_str();
                    text.push_str(alt);
                    chosen.push(alt);
                    g += 1;
                }
            }
        }
        let first_non_empty = chosen
            .iter()
            .position(|a| !a.is_empty())
            .unwrap_or(chosen.len());
        out.push(Variant {
            text,
            substitution: Some(chosen[first_non_empty..].join(",")),
        });

        let mut k = choice.len();
        loop {
            if k == 0 {
                return out;
            }
            k -= 1;
            choice[k] += 1;
            if choice[k] < group_sizes[k] {
                break;
            }
            choice[k] = 0;
        }
    }
}

fn split_alternatives(group: &str) -> Vec<String> {
    let mut alternatives = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for c in group.chars() {
        match (escaped, c) {
            (true, '|') => {
                current.push('|');
                escaped = false;
            }
            (true, other) => {
                current.push('\\');
                current.push(other);
                escaped = false;
            }
            (false, '\\') => escaped = true,
            (false, '|') => alternatives.push(std::mem::take(&mut current)),
            (false, other) => current.push(other),
        }
    }
    if escaped {
        current.push('\\');
    }
    alternatives.push(current);
    alternatives
}

#[test]
#[should_panic(expected = "over the 8192 cap")]
fn alternation_product_overflow_cannot_bypass_the_expansion_limit() {
    expand_alternations(&"{{a|b}}".repeat(usize::BITS as usize));
}

#[test]
fn expand_alternations_semantics() {
    let texts =
        |s: &str| -> Vec<String> { expand_alternations(s).into_iter().map(|v| v.text).collect() };
    let names = |s: &str| -> Vec<Option<String>> {
        expand_alternations(s)
            .into_iter()
            .map(|v| v.substitution)
            .collect()
    };

    assert_eq!(texts("plain sql"), vec!["plain sql"]);
    assert_eq!(names("plain sql"), vec![None]);

    assert_eq!(texts("a{{1|2}}b"), vec!["a1b", "a2b"]);
    assert_eq!(names("a{{1|2}}b"), vec![Some("1".into()), Some("2".into())],);

    assert_eq!(
        texts("a{{1|2}}b{{x|y}}c"),
        vec!["a1bxc", "a1byc", "a2bxc", "a2byc"],
    );

    assert_eq!(texts("sel{{|ect}}"), vec!["sel", "select"]);
    assert_eq!(
        names("{{or replace|}} t {{|if not exists}}"),
        vec![
            Some("or replace,".into()),
            Some("or replace,if not exists".into()),
            Some(String::new()),
            Some("if not exists".into()),
        ],
    );

    assert_eq!(
        texts("select {{cast|safe_cast}}(1 as int64)"),
        vec!["select cast(1 as int64)", "select safe_cast(1 as int64)"],
    );

    assert_eq!(texts("select {{a"), vec!["select {{a"]);

    assert_eq!(
        texts("FROM t {{|()|(\\|> WHERE true)}}"),
        vec!["FROM t ", "FROM t ()", "FROM t (|> WHERE true)"],
    );
    assert_eq!(
        names("t{{|\\|> x}}"),
        vec![Some(String::new()), Some("|> x".into())],
    );
    assert_eq!(texts("{{a\\b|c\\}}"), vec!["a\\b", "c\\"]);
    assert_eq!(texts("a \\| b{{x}}"), vec!["a \\| bx"]);
}

#[test]
fn a_header_comment_is_not_an_alternation_template() {
    let case = [
        "# show this by using an alternation {{ | \\|> }} that includes a pipe or not.",
        "[default language_features=MAXIMUM]",
        "",
        "FROM KeyValue",
        "|> PIVOT(COUNT(Value) FOR Key IN (0 AS zero)){{| AS pt}}",
    ];
    let variants = expand_alternations(&strip_leading_comments(&case).join("\n"));
    assert_eq!(
        variants
            .iter()
            .map(|v| v.substitution.clone())
            .collect::<Vec<_>>(),
        vec![Some(String::new()), Some(" AS pt".to_string())],
    );
    assert_eq!(expand_alternations(&case.join("\n")).len(), 4);
}

#[test]
fn a_trailing_blank_or_hash_run_is_comment_rather_than_input() {
    let case = ["-- Comment", ""];
    assert_eq!(strip_trailing_comments(&case), ["-- Comment"]);

    let case = ["select 1", "# note", "", "# more"];
    assert_eq!(strip_trailing_comments(&case), ["select 1"]);

    let case = ["select 1 +", "# note", "2"];
    assert_eq!(strip_trailing_comments(&case), case);

    let case = ["select 1", "  "];
    assert_eq!(strip_trailing_comments(&case), case);
    let case = ["select 1", "\\"];
    assert_eq!(strip_trailing_comments(&case), case);
}

pub const CARRY_FORWARD_FILE: &str = "[default language_features=NONE,{{|+FOR_UPDATE}}]\n\
     select 1;\n--\nfirst\n==\nselect 2;\n--\nsecond\n";

pub fn assert_last_alternative_carries(cases: &[(String, bool)]) {
    let own: Vec<&(String, bool)> = cases
        .iter()
        .filter(|c| c.0.starts_with("select 1"))
        .collect();
    assert_eq!(own.len(), 2);
    assert!(!own[0].1, "the first alternative enables nothing");
    assert!(own[1].1, "the second alternative enables FOR_UPDATE");

    let next: Vec<&(String, bool)> = cases
        .iter()
        .filter(|c| c.0.starts_with("select 2"))
        .collect();
    assert_eq!(next.len(), 1);
    assert!(
        next[0].1,
        "the later case must inherit the last alternative"
    );
}

#[test]
fn a_directive_line_is_told_apart_from_bracketed_sql() {
    assert_eq!(
        directive_bodies("[mode=expression]"),
        Some((vec!["mode=expression"], ""))
    );
    assert_eq!(
        directive_bodies("[language_features=NONE,+SPANNER_LEGACY_DDL][no_test_unparse]"),
        Some((
            vec![
                "language_features=NONE,+SPANNER_LEGACY_DDL",
                "no_test_unparse"
            ],
            "",
        )),
    );
    assert_eq!(
        directive_bodies("[default parameter_mode=named]"),
        Some((vec!["default parameter_mode=named"], "")),
    );
    assert_eq!(directive_bodies("[1, 2, 3]"), None);
    assert_eq!(directive_bodies("select 1"), None);
    for sql in [
        "[OFFSET(2)]",
        "[OFFSET(0)]",
        "[(3, 3), (4, 4)]",
        "[STRUCT<int32_val INT32, string_val STRING>(1, \"foo\")]",
    ] {
        assert_eq!(directive_bodies(sql), None, "{sql}");
    }
    assert_eq!(directive_bodies("[no_java"), None);
    assert_eq!(directive_bodies("[mode=expression][no_java"), None);
}

#[test]
fn a_directive_line_may_be_padded_capitalized_or_trailed_by_input() {
    assert_eq!(
        directive_bodies("[no_java]  # TODO"),
        Some((vec!["no_java"], "# TODO")),
    );
    assert_eq!(
        directive_bodies("[no_run_sqlbuilder] # ProjectScans do not unparse"),
        Some((vec!["no_run_sqlbuilder"], "# ProjectScans do not unparse")),
    );
    assert_eq!(
        directive_bodies("[default no_run_sqlbuilder]  # TODO not yet"),
        Some((vec!["default no_run_sqlbuilder"], "# TODO not yet")),
    );
    assert_eq!(
        directive_bodies("[DEFAULT language_features=NONE,+DIFFERENTIAL_PRIVACY]"),
        Some((
            vec!["DEFAULT language_features=NONE,+DIFFERENTIAL_PRIVACY"],
            ""
        )),
    );
    assert_eq!(
        directive_bodies("[ language_features=NONE,+ANONYMIZATION]"),
        Some((vec![" language_features=NONE,+ANONYMIZATION"], "")),
    );
    assert_eq!(directive_bodies("[a # b]"), None);
    assert_eq!(directive_bodies("[1, 2] + [3]"), None);
    assert_eq!(
        directive_bodies("[mode=expression] x [no_java]"),
        Some((vec!["mode=expression"], "x [no_java]")),
    );
    assert_eq!(
        directive_bodies("[mode=expression]  [no_java]"),
        Some((vec!["mode=expression", "no_java"], "")),
    );
    assert_eq!(
        directive_bodies("[int64],  -- must support equality"),
        Some((vec!["int64"], ",  -- must support equality")),
    );
    assert_eq!(directive_bodies("[3] y,"), Some((vec!["3"], "y,")));

    #[derive(Clone, Default)]
    struct Nothing;
    impl CaseSettings for Nothing {
        fn apply(&mut self, _name: &str, _value: &str) {}
    }
    let (_, _, sql) = build_input("[no_java]  # TODO\nselect 1\n", &Nothing);
    assert_eq!(sql, "# TODO\nselect 1\n\n");

    #[derive(Clone, Default)]
    struct Seen(Vec<(String, String)>);
    impl CaseSettings for Seen {
        fn apply(&mut self, name: &str, value: &str) {
            self.0.push((name.to_string(), value.to_string()));
        }
    }
    let defaulted = |body: &str| {
        let (mut effective, mut defaults) = (Seen::default(), Seen::default());
        apply_directive(body, &mut effective, &mut defaults);
        defaults.0
    };
    assert_eq!(
        defaulted("DEFAULT language_features=NONE,+X"),
        vec![("language_features".into(), "NONE,+X".into())],
    );
    assert_eq!(defaulted(" language_features=NONE,+X"), vec![]);
    assert_eq!(defaulted("language_features=NONE,+X"), vec![]);
    assert_eq!(defaulted(" default language_features=NONE,+X"), vec![]);
    assert_eq!(defaulted("default\tlanguage_features=NONE,+X"), vec![]);
    assert_eq!(defaulted("default_timezone=UTC"), vec![]);
}

#[test]
fn the_leading_comment_run_ends_at_the_first_directive_or_sql_line() {
    let case = ["", "# a comment", "# another", "[mode=expression]", "1 + 1"];
    assert_eq!(
        strip_leading_comments(&case),
        &["[mode=expression]", "1 + 1"],
    );
    let case = ["[mode=expression]", "# not framing", "1 + 1"];
    assert_eq!(strip_leading_comments(&case), &case[..]);

    let case = ["  ", "select 1"];
    assert_eq!(strip_leading_comments(&case), &case[..]);
    let case = [" # indented", "select 1"];
    assert_eq!(strip_leading_comments(&case), &case[..]);
}
