use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[cfg(test)]
use crate::feature::FeatureSet;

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

/// Upstream prints each recorded output section on its own, separated by a bare
/// `--` line, and a case whose root reads the whole run compares them joined.
pub const SECTION_SEPARATOR: &str = "\n--\n";

/// The one expectation of a case that answers for all the recorded sections.
pub fn joined_sections(mut parts: Vec<Expected>) -> Option<Expected> {
    if parts.len() < 2 {
        return parts.pop();
    }
    let parts: Vec<&str> = parts.iter().map(Expected::text).collect();
    Some(Expected::Tree(parts.join(SECTION_SEPARATOR)))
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

/// The settings a tier reads from a case's directives.
pub trait CaseConfig: Clone + Default {
    fn apply(&mut self, name: &str, value: &str);

    fn strip_trailing_newline(&self) -> bool {
        false
    }

    /// What the output `sections` recorded for a case expect of it.
    fn expected(&self, sections: &[Vec<&str>]) -> Option<Expected>;
}

fn apply_directive<S: CaseConfig>(body: &str, effective: &mut S, defaults: &mut S) {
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

fn build_input<S: CaseConfig>(text: &str, defaults: &S) -> (S, S, String) {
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

/// One variant of a recorded case, under the settings its directives give it.
#[derive(Debug, Clone)]
pub struct Case<C> {
    pub file: String,
    pub sql: String,
    pub substitution: Option<String>,
    /// Counts the cases of the file with this input and substitution, from 1.
    pub occurrence: usize,
    pub config: C,
    pub expected: Option<Expected>,
    /// Whether the file records output for the variant, even if `expected` cannot read it.
    pub is_recorded: bool,
}

impl<C> Case<C> {
    pub fn key(&self) -> String {
        let mut key = format!("{} :: {}", self.file, escape_one_line(&self.sql));
        if let Some(substitution) = &self.substitution {
            key.push_str(&format!(" :: {{{{{}}}}}", escape_one_line(substitution)));
        }
        if self.occurrence > 1 {
            key.push_str(&format!(" :: #{}", self.occurrence));
        }
        key
    }
}

#[cfg(test)]
impl<C: CaseConfig> Case<C> {
    /// A case under the corpus defaults.
    pub(crate) fn synthetic(file: &str, sql: &str, expected: Option<Expected>) -> Case<C> {
        Case {
            file: file.to_owned(),
            sql: sql.to_owned(),
            substitution: None,
            occurrence: 1,
            config: C::default(),
            expected,
            is_recorded: true,
        }
    }
}

pub fn read_cases<C: CaseConfig>(file: &str, text: &str) -> Vec<Case<C>> {
    let mut defaults = C::default();
    let mut cases = Vec::new();
    let mut seen: HashMap<(String, Option<String>), usize> = HashMap::new();

    for raw_case in split_on_line(text, "==") {
        if raw_case.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        let sections = split_sections(raw_case.iter().copied(), "--");
        let (input_lines, outputs) = sections.split_first().expect("at least one section");
        let input_text = strip_trailing_comments(strip_leading_comments(input_lines)).join("\n");
        let case_defaults = defaults.clone();
        for Variant { text, substitution } in expand_alternations(&input_text) {
            let (config, file_defaults, sql) = build_input(&text, &case_defaults);
            defaults = file_defaults;
            let occurrence = seen
                .entry((sql.clone(), substitution.clone()))
                .and_modify(|count| *count += 1)
                .or_insert(1);
            let sections = recorded_sections(outputs, substitution.as_deref());
            cases.push(Case {
                file: file.to_owned(),
                sql,
                substitution,
                occurrence: *occurrence,
                expected: sections.and_then(|sections| config.expected(sections)),
                is_recorded: sections.is_some(),
                config,
            });
        }
    }
    cases
}

/// The output sections of the variant made by `substitution`: all of them, unless the file
/// groups them by substitution.
fn recorded_sections<'a, 's>(
    outputs: &'a [Vec<&'s str>],
    substitution: Option<&str>,
) -> Option<&'a [Vec<&'s str>]> {
    let is_grouped = outputs
        .first()
        .is_some_and(|section| is_group_header(section));
    let Some(substitution) = substitution.filter(|_| is_grouped) else {
        return Some(outputs);
    };
    outputs
        .chunk_by(|_, next| !is_group_header(next))
        .rfind(|group| group_has(&group[0], substitution))
        .map(|group| &group[1..])
}

fn is_group_header(section: &[&str]) -> bool {
    head_line(section).is_some_and(|head| head.starts_with("ALTERNATION GROUP"))
}

/// Whether the group under `header` records the variant made by `substitution`.
fn group_has(header: &[&str], substitution: &str) -> bool {
    let is_it = |recorded: &str| match recorded {
        "<empty>" => substitution.is_empty(),
        recorded => recorded == substitution,
    };
    let mut lines = header.iter().filter(|line| !line.trim().is_empty());
    let head = lines.next().copied().unwrap_or_default();
    match head.strip_prefix("ALTERNATION GROUP:") {
        Some(rest) => is_it(rest.strip_prefix(' ').unwrap_or(rest)),
        None => lines.any(|line| is_it(line.strip_prefix("    ").unwrap_or(line))),
    }
}

/// The output recorded for a case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Tree(String),
    /// The `ERROR: <message> [at <line>:<column>]` line.
    Error(String),
}

impl Expected {
    pub fn text(&self) -> &str {
        match self {
            Expected::Tree(text) | Expected::Error(text) => text,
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
        return Some(Expected::Error(lines[..end].join("\n")));
    }
    Some(Expected::Tree(lines.join("\n")))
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

#[test]
fn a_default_directives_last_alternative_is_the_one_that_carries() {
    let text = "[default language_features=NONE,{{|+FOR_UPDATE}}]\n\
                select 1;\n--\nfirst\n==\nselect 2;\n--\nsecond\n";
    fn has_for_update<C: CaseConfig>(text: &str, features: fn(&C) -> &FeatureSet) -> Vec<bool> {
        let cases = read_cases::<C>("synthetic.test", text);
        cases
            .iter()
            .map(|case| features(&case.config).contains("FOR_UPDATE"))
            .collect()
    }
    let want = [false, true, true];
    assert_eq!(
        has_for_update(text, |c: &crate::parser::corpus::Config| &c.features),
        want
    );
    assert_eq!(
        has_for_update(text, |c: &crate::analyzer::corpus::Config| &c.features),
        want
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
    struct Seen(Vec<(String, String)>);
    impl CaseConfig for Seen {
        fn apply(&mut self, name: &str, value: &str) {
            self.0.push((name.to_string(), value.to_string()));
        }
        fn expected(&self, _sections: &[Vec<&str>]) -> Option<Expected> {
            None
        }
    }
    let (_, _, sql) = build_input("[no_java]  # TODO\nselect 1\n", &Seen::default());
    assert_eq!(sql, "# TODO\nselect 1\n\n");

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
