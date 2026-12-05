use std::collections::BTreeSet;
use std::path::Path;

use crate::feature::LanguageFeature;

use crate::corpus::format::{
    CaseSettings, RawCase, alternation_group_substitutions, expected_from_lines, head_line,
    is_alternation_group_header, next_alternation_group, read_cases, split_on_line, test_files,
};
pub use crate::corpus::format::{Expected, SECTION_SEPARATOR, escape_one_line, split_position};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Statement,
    Type,
    Expression,
    Script,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub features: BTreeSet<LanguageFeature>,
    pub unmodelled_features: BTreeSet<String>,
    pub reserved: BTreeSet<&'static str>,
    pub generic_entity_types: String,
    pub generic_sub_entity_types: String,
    pub macro_expansion_mode: String,
    pub parse_multiple: bool,
    pub unrecognized_directives: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            features: BTreeSet::new(),
            unmodelled_features: BTreeSet::new(),
            reserved: ["qualify", "align", "match_recognize"]
                .into_iter()
                .collect(),
            generic_entity_types: String::new(),
            generic_sub_entity_types: String::new(),
            macro_expansion_mode: "none".to_string(),
            parse_multiple: false,
            unrecognized_directives: BTreeSet::new(),
        }
    }
}

impl Config {
    fn set_language_features(&mut self, value: &str) {
        crate::corpus::format::set_language_features(
            value,
            &mut self.features,
            &mut self.unmodelled_features,
        );
    }
}

#[derive(Debug, Clone)]
pub struct Case {
    pub file: String,
    pub sql: String,
    pub substitution: Option<String>,
    pub occurrence: usize,
    pub mode: Mode,
    pub show_location_text: bool,
    pub config: Config,
    pub expected: Option<Expected>,
}

impl Case {
    pub fn key(&self) -> String {
        crate::corpus::format::case_key(
            &self.file,
            &self.sql,
            self.substitution.as_deref(),
            self.occurrence,
        )
    }
}

#[derive(Debug)]
pub struct UnreadableFile {
    pub file: String,
    pub approximate_cases: usize,
}

pub fn read(dir: &Path) -> (Vec<Case>, Vec<UnreadableFile>) {
    let mut cases = Vec::new();
    let mut unreadable = Vec::new();
    for path in test_files(dir) {
        let name = crate::corpus::format::file_name(&path);
        let bytes = std::fs::read(&path).expect("read test file");
        match String::from_utf8(bytes) {
            Ok(text) => cases.extend(parse_file(&name, &text)),
            Err(e) => {
                let lossy = String::from_utf8_lossy(e.as_bytes()).into_owned();
                unreadable.push(UnreadableFile {
                    file: name,
                    approximate_cases: split_on_line(&lossy, "==")
                        .into_iter()
                        .filter(|c| c.iter().any(|l| !l.trim().is_empty()))
                        .count(),
                });
            }
        }
    }
    (cases, unreadable)
}

fn parse_file(file: &str, text: &str) -> Vec<Case> {
    read_cases(
        text,
        OutputGroups::parse,
        |groups: &OutputGroups, raw: RawCase<Settings>| Case {
            file: file.to_string(),
            sql: raw.sql,
            mode: raw.settings.mode,
            show_location_text: raw.settings.show_location_text,
            expected: groups.lookup(
                raw.substitution.as_deref(),
                raw.settings.config.parse_multiple,
            ),
            config: raw.settings.config,
            substitution: raw.substitution,
            occurrence: raw.occurrence,
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Settings {
    mode: Mode,
    show_location_text: bool,
    strip_trailing_newline: bool,
    config: Config,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Statement,
            show_location_text: true,
            strip_trailing_newline: false,
            config: Config::default(),
        }
    }
}

impl CaseSettings for Settings {
    fn apply(&mut self, name: &str, value: &str) {
        match name {
            "mode" => {
                self.mode = match value {
                    "type" => Mode::Type,
                    "expression" => Mode::Expression,
                    "script" => Mode::Script,
                    _ => Mode::Statement,
                };
            }
            "no_show_parse_location_text" => self.show_location_text = false,
            "strip_trailing_newline" => self.strip_trailing_newline = true,
            "language_features" => self.config.set_language_features(value),
            "qualify_reserved" => {
                self.config.reserved.insert("qualify");
            }
            "no_qualify_reserved" => {
                self.config.reserved.remove("qualify");
            }
            "reserve_align" => {
                self.config.reserved.insert("align");
            }
            "reserve_match_recognize" => {
                self.config.reserved.insert("match_recognize");
            }
            "reserve_graph_table" => {
                self.config.reserved.insert("graph_table");
            }
            "no_reserve_graph_table" => {
                self.config.reserved.remove("graph_table");
            }
            "supported_generic_entity_types" => {
                self.config.generic_entity_types = value.to_string();
            }
            "supported_generic_sub_entity_types" => {
                self.config.generic_sub_entity_types = value.to_string();
            }
            "macro_expansion_mode" => self.config.macro_expansion_mode = value.to_string(),
            "parse_multiple" => self.config.parse_multiple = true,
            "no_parse_multiple" => self.config.parse_multiple = false,

            "node_kind" => {}
            "no_test_get_parse_tokens" => {}
            "no_test_unparse" => {}

            other => {
                self.config
                    .unrecognized_directives
                    .insert(other.to_string());
            }
        }
    }

    fn strip_trailing_newline(&self) -> bool {
        self.strip_trailing_newline
    }
}

struct OutputGroups {
    single: Option<Expected>,
    joined: Option<Expected>,
    by_substitution: std::collections::HashMap<String, Expected>,
}

impl OutputGroups {
    fn parse(outputs: &[Vec<&str>]) -> OutputGroups {
        let Some(first) = outputs.first() else {
            return OutputGroups {
                single: None,
                joined: None,
                by_substitution: std::collections::HashMap::new(),
            };
        };
        if !is_alternation_group_header(first) {
            let sections: Vec<&[&str]> = outputs
                .iter()
                .filter(|s| !is_foreign_newline_section(s))
                .map(Vec::as_slice)
                .collect();
            let section = sections.first().copied().unwrap_or(first.as_slice());
            return OutputGroups {
                single: expected_from_section(section),
                joined: joined_sections(&sections),
                by_substitution: std::collections::HashMap::new(),
            };
        }

        let mut by_substitution = std::collections::HashMap::new();
        let mut i = 0;
        while i < outputs.len() {
            let Some(subs) = alternation_group_substitutions(&outputs[i]) else {
                i += 1;
                continue;
            };

            let mut j = i + 1;
            while j < outputs.len() && is_foreign_newline_section(&outputs[j]) {
                j += 1;
            }
            if let Some(section) = outputs.get(j)
                && let Some(expected) = expected_from_section(section)
            {
                for sub in subs {
                    by_substitution.insert(sub, expected.clone());
                }
            }

            i = next_alternation_group(outputs, j + 1);
        }
        OutputGroups {
            single: None,
            joined: None,
            by_substitution,
        }
    }

    fn lookup(&self, substitution: Option<&str>, parse_multiple: bool) -> Option<Expected> {
        if parse_multiple {
            assert!(
                self.by_substitution.is_empty(),
                "a `parse_multiple` case with `{{{{…}}}}` alternations: upstream records one \
                 output per statement and one per variant, and this reader cannot tell the two \
                 kinds of section apart",
            );
            return self.joined.clone();
        }
        match substitution {
            Some(sub) if !self.by_substitution.is_empty() => self.by_substitution.get(sub).cloned(),
            _ => self.single.clone(),
        }
    }
}

fn joined_sections(sections: &[&[&str]]) -> Option<Expected> {
    let parts: Vec<Expected> = sections
        .iter()
        .filter_map(|s| expected_from_section(s))
        .collect();
    crate::corpus::format::joined_sections(&parts.iter().collect::<Vec<&Expected>>())
}

fn is_foreign_newline_section(section: &[&str]) -> bool {
    head_line(section).is_some_and(|h| h.starts_with("[NEWLINE ") && h != r"[NEWLINE \n]")
}

fn expected_from_section(section: &[&str]) -> Option<Expected> {
    let mut lines: &[&str] = section;
    while lines
        .first()
        .is_some_and(|l| l.trim().is_empty() || l.starts_with("[NEWLINE "))
    {
        lines = &lines[1..];
    }
    expected_from_lines(lines)
}

#[test]
fn a_default_directives_last_alternative_is_the_one_that_carries() {
    let cases = parse_file("synthetic.test", crate::corpus::format::CARRY_FORWARD_FILE);
    crate::corpus::format::assert_last_alternative_carries(
        &cases
            .iter()
            .map(|c| {
                (
                    c.sql.clone(),
                    c.config.features.contains(&LanguageFeature::ForUpdate),
                )
            })
            .collect::<Vec<_>>(),
    );
}
