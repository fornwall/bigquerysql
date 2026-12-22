use std::collections::BTreeSet;
use std::path::Path;

use crate::corpus::format::{
    self, CaseConfig, expected_from_lines, head_line, joined_sections, read_cases, split_on_line,
    test_files,
};
pub use crate::corpus::format::{Expected, SECTION_SEPARATOR, escape_one_line};
use crate::feature::FeatureSet;

/// What a case or a request parses its SQL as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    Statement,
    Script,
    Expression,
    Type,
    /// Several statements, one after the other.
    Multiple,
}

impl Root {
    pub const ALL: [Root; 5] = [
        Root::Statement,
        Root::Script,
        Root::Expression,
        Root::Type,
        Root::Multiple,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Root::Statement => "statement",
            Root::Script => "script",
            Root::Expression => "expression",
            Root::Type => "type",
            Root::Multiple => "parse_multiple",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    mode: Root,
    pub features: FeatureSet,
    pub reserved: BTreeSet<&'static str>,
    pub generic_entity_types: String,
    pub generic_sub_entity_types: String,
    pub macro_expansion_mode: String,
    parse_multiple: bool,
    pub show_location_text: bool,
    strip_trailing_newline: bool,
    pub unrecognized_directives: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Root::Statement,
            features: FeatureSet::default(),
            reserved: BTreeSet::from(["qualify", "align", "match_recognize"]),
            generic_entity_types: String::new(),
            generic_sub_entity_types: String::new(),
            macro_expansion_mode: "none".to_string(),
            parse_multiple: false,
            show_location_text: true,
            strip_trailing_newline: false,
            unrecognized_directives: BTreeSet::new(),
        }
    }
}

impl Config {
    pub fn root(&self) -> Root {
        if self.parse_multiple {
            Root::Multiple
        } else {
            self.mode
        }
    }
}

pub type Case = format::Case<Config>;

#[derive(Debug)]
pub struct UnreadableFile {
    pub file: String,
    pub approximate_cases: usize,
}

pub fn read(dir: &Path) -> (Vec<Case>, Vec<UnreadableFile>) {
    let mut cases = Vec::new();
    let mut unreadable = Vec::new();
    for path in test_files(dir).expect("a corpus") {
        let file = format::file_name(&path);
        match String::from_utf8(std::fs::read(&path).expect("read test file")) {
            Ok(text) => cases.extend(read_cases(&file, &text)),
            Err(e) => {
                let text = String::from_utf8_lossy(e.as_bytes());
                let has_input = |case: &Vec<&str>| case.iter().any(|line| !line.trim().is_empty());
                unreadable.push(UnreadableFile {
                    file,
                    approximate_cases: split_on_line(&text, "==")
                        .into_iter()
                        .filter(has_input)
                        .count(),
                });
            }
        }
    }
    (cases, unreadable)
}

impl CaseConfig for Config {
    fn apply(&mut self, name: &str, value: &str) {
        match name {
            "mode" => {
                self.mode = match value {
                    "type" => Root::Type,
                    "expression" => Root::Expression,
                    "script" => Root::Script,
                    _ => Root::Statement,
                };
            }
            "no_show_parse_location_text" => self.show_location_text = false,
            "strip_trailing_newline" => self.strip_trailing_newline = true,
            "language_features" => self.features = FeatureSet::parse(value),
            "qualify_reserved" => _ = self.reserved.insert("qualify"),
            "no_qualify_reserved" => _ = self.reserved.remove("qualify"),
            "reserve_align" => _ = self.reserved.insert("align"),
            "reserve_match_recognize" => _ = self.reserved.insert("match_recognize"),
            "reserve_graph_table" => _ = self.reserved.insert("graph_table"),
            "no_reserve_graph_table" => _ = self.reserved.remove("graph_table"),
            "supported_generic_entity_types" => {
                self.generic_entity_types = value.to_string();
            }
            "supported_generic_sub_entity_types" => {
                self.generic_sub_entity_types = value.to_string();
            }
            "macro_expansion_mode" => self.macro_expansion_mode = value.to_string(),
            "parse_multiple" => self.parse_multiple = true,
            "no_parse_multiple" => self.parse_multiple = false,

            "node_kind" | "no_test_get_parse_tokens" | "no_test_unparse" => {}

            other => {
                self.unrecognized_directives.insert(other.to_string());
            }
        }
    }

    fn strip_trailing_newline(&self) -> bool {
        self.strip_trailing_newline
    }

    fn expected(&self, sections: &[&[&str]]) -> Option<Expected> {
        let mut own = sections.iter().filter(|s| !is_foreign_newline_section(s));
        if self.parse_multiple {
            joined_sections(own.filter_map(|s| expected_from_section(s)).collect())
        } else {
            expected_from_section(own.next()?)
        }
    }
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
    Some(expected_from_lines(lines)?.map_tree(without_unread_content))
}

/// The nodes that bigquerysql reads for their syntax errors, because BigQuery refuses them
/// wherever they stand. Its tree has their name and span, and no more of their content than the
/// expressions that BigQuery looks up tables in.
const NODES_WITHOUT_CONTENT: &[&str] = &[
    "AbortBatchStatement",
    "AlterAllRowAccessPoliciesStatement",
    "AlterApproxViewStatement",
    "AlterDatabaseStatement",
    "AlterPrivilegeRestrictionStatement",
    "AlterRowAccessPolicyStatement",
    "AlterSequenceStatement",
    "AnalyzeStatement",
    "BracedConstructor",
    "BracedNewConstructor",
    "CloneDataStatement",
    "CreateConstantStatement",
    "CreateDatabaseStatement",
    "CreateLiveTableStatement",
    "CreatePrivilegeRestrictionStatement",
    "CreatePropertyGraphTypeStatement",
    "CreateSequenceStatement",
    "CreateSnapshotStatement",
    "DefineTableStatement",
    "DescribeStatement",
    "DropPrivilegeRestrictionStatement",
    "ExplainStatement",
    "GqlDelete",
    "GqlInsert",
    "GqlRemove",
    "GqlSet",
    "GraphInlinedEdgeDefinition",
    "ImportStatement",
    "ModuleStatement",
    "NewConstructor",
    "ParameterAssignment",
    "RenameStatement",
    "ReplaceFieldsExpression",
    "RunBatchStatement",
    "SetTransactionStatement",
    "ShowStatement",
    "StartBatchStatement",
    "StructBracedConstructor",
    "TypedBracedConstructor",
    "UpdateConstructor",
];

/// The `tree` without the content of `NODES_WITHOUT_CONTENT`.
pub fn without_unread_content(tree: &str) -> String {
    let mut lines = Vec::new();
    let mut unread_node_indent = None;
    for line in tree.lines() {
        let node = line.trim_start();
        let indent = line.len() - node.len();
        // Not a node, but the rest of a literal with a line break.
        let continues = !node.starts_with(|c: char| c.is_ascii_uppercase() || c == '-');
        if unread_node_indent.is_some_and(|unread| indent > unread || continues) {
            continue;
        }
        let (name, rest) = node.split_at(node.find(['(', ' ']).unwrap_or(node.len()));
        let is_unread = NODES_WITHOUT_CONTENT.contains(&name);
        unread_node_indent = is_unread.then_some(indent);
        let span = rest.find(" [").map_or("", |at| &rest[at..]);
        lines.push(if is_unread {
            format!("{}{name}{span}", &line[..indent])
        } else {
            line.to_owned()
        });
    }
    lines.join("\n")
}
