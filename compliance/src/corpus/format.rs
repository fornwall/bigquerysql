use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The lines of `text` in groups, which the lines `sep` separate.
pub fn split_on_line<'a>(text: &'a str, sep: &str) -> Vec<Vec<&'a str>> {
    let lines: Vec<_> = text.split('\n').collect();
    lines
        .split(|line| *line == sep)
        .map(<[_]>::to_vec)
        .collect()
}

/// The `.test` files in `dir`, sorted.
pub fn test_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir).and_then(Iterator::collect::<Result<Vec<_>, _>>);
    let entries = entries.map_err(|e| format!("corpus not readable at {}: {e}", dir.display()))?;
    let mut paths: Vec<_> = entries.iter().map(std::fs::DirEntry::path).collect();
    paths.retain(|path| {
        path.extension()
            .is_some_and(|extension| extension == "test")
    });
    paths.sort();
    Ok(paths)
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string()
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
    fn expected(&self, sections: &[&[&str]]) -> Option<Expected>;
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

pub fn read_cases<C: CaseConfig>(file: &str, text: &str) -> Vec<Case<C>> {
    let mut defaults = C::default();
    let mut cases = Vec::new();
    let mut seen: HashMap<(String, Option<String>), usize> = HashMap::new();

    for raw_case in split_on_line(text, "==") {
        if raw_case.iter().all(|l| l.trim().is_empty()) {
            continue;
        }
        let sections: Vec<_> = raw_case.split(|line| *line == "--").collect();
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
    outputs: &'a [&'s [&'s str]],
    substitution: Option<&str>,
) -> Option<&'a [&'s [&'s str]]> {
    let is_grouped = outputs
        .first()
        .is_some_and(|section| is_group_header(section));
    let Some(substitution) = substitution.filter(|_| is_grouped) else {
        return Some(outputs);
    };
    outputs
        .chunk_by(|_, next| !is_group_header(next))
        .rfind(|group| group_has(group[0], substitution))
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

    #[must_use]
    pub fn map_tree(self, change: impl FnOnce(&str) -> String) -> Expected {
        match self {
            Expected::Tree(tree) => Expected::Tree(change(&tree)),
            error @ Expected::Error(_) => error,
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
    text: String,
    substitution: Option<String>,
}

/// The variants of `input` with one alternative of each `{{a|b}}` in it.
fn expand_alternations(input: &str) -> Vec<Variant> {
    let mut variants = vec![(String::new(), Vec::new())];
    let mut rest = input;
    while let Some((before, group)) = rest.split_once("{{")
        && let Some((group, after)) = group.split_once("}}")
    {
        let alternatives = split_alternatives(group);
        let total = variants.len() * alternatives.len();
        assert!(
            total <= MAX_EXPANSIONS,
            "alternation template expands to {total} variants, over the {MAX_EXPANSIONS} cap",
        );
        let with_alternative = |(text, chosen): &(String, Vec<String>), alternative: &String| {
            let chosen = [&chosen[..], std::slice::from_ref(alternative)].concat();
            (format!("{text}{before}{alternative}"), chosen)
        };
        variants = variants
            .iter()
            .flat_map(|variant| {
                alternatives
                    .iter()
                    .map(move |a| with_alternative(variant, a))
            })
            .collect();
        rest = after;
    }
    let variant = |(text, chosen): (String, Vec<String>)| {
        let names: Vec<_> = chosen
            .iter()
            .map(String::as_str)
            .skip_while(|a| a.is_empty())
            .collect();
        Variant {
            text: text + rest,
            substitution: (!chosen.is_empty()).then(|| names.join(",")),
        }
    };
    variants.into_iter().map(variant).collect()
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
