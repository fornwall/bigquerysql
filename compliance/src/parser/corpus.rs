use std::collections::BTreeSet;
use std::path::Path;

use crate::corpus::format::{
    self, CaseConfig, expected_from_lines, head_line, joined_sections, read_cases, test_files,
};
pub use crate::corpus::format::{Expected, SECTION_SEPARATOR, escape_one_line};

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
    parse_multiple: bool,
    pub show_location_text: bool,
    strip_trailing_newline: bool,
    pub unrecognized_directives: BTreeSet<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Root::Statement,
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

pub fn read(dir: &Path) -> Vec<Case> {
    let mut cases = Vec::new();
    for path in test_files(dir).expect("a corpus") {
        let file = format::file_name(&path);
        // Its bytes are no UTF-8, as SQL for BigQuery is.
        if file != "literals_structurally_invalid.test" {
            let text = std::fs::read_to_string(&path).expect("read test file");
            cases.extend(read_cases(&file, &text));
        }
    }
    cases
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
            "parse_multiple" => self.parse_multiple = true,
            "no_parse_multiple" => self.parse_multiple = false,

            "node_kind" | "no_test_get_parse_tokens" | "no_test_unparse" => {}

            // `bigquery_verified.txt` has BigQuery's answer where one of its own settings matters.
            "language_features"
            | "qualify_reserved"
            | "no_qualify_reserved"
            | "reserve_align"
            | "reserve_match_recognize"
            | "reserve_graph_table"
            | "no_reserve_graph_table"
            | "supported_generic_entity_types"
            | "supported_generic_sub_entity_types"
            | "macro_expansion_mode" => {}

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
    "AliasedGroupRows",
    "AliasedQueryModifiers",
    "AlterAllRowAccessPoliciesStatement",
    "AlterApproxViewStatement",
    "AlterDatabaseStatement",
    "AlterPrivilegeRestrictionStatement",
    "AlterRowAccessPolicyStatement",
    "AlterSequenceStatement",
    "AnalyzeStatement",
    "AtVersionClause",
    "BracedConstructor",
    "BracedNewConstructor",
    "CheckConstraint",
    "ClampedBetweenModifier",
    "CloneDataStatement",
    "ColumnPosition",
    "CreateConstantStatement",
    "CreateDatabaseStatement",
    "CreateLiveTableStatement",
    "CreatePrivilegeRestrictionStatement",
    "CreatePropertyGraphTypeStatement",
    "CreateSequenceStatement",
    "CreateSnapshotStatement",
    "DefineTableStatement",
    "DeleteUsingClause",
    "DescribeStatement",
    "DropPrivilegeRestrictionStatement",
    "ExplainStatement",
    "FunctionRefArg",
    "GqlDelete",
    "GqlInsert",
    "GqlRemove",
    "GqlSet",
    "GraphInlinedEdgeDefinition",
    "ImportStatement",
    "InsertColumnUsingClause",
    "Lambda",
    "ModelArg",
    "ModuleStatement",
    "NewConstructor",
    "OnConflictClause",
    "ParameterAssignment",
    "PipeAssert",
    "PipeCreateTable",
    "PipeDescribe",
    "PipeExportData",
    "PipeFinish",
    "PipeFork",
    "PipeIf",
    "PipeInsert",
    "PipeLog",
    "PipeRecursiveUnion",
    "PipeStaticDescribe",
    "PipeTee",
    "RenameStatement",
    "ReplaceFieldsExpression",
    "ReturningClause",
    "RunBatchStatement",
    "SequenceArg",
    "SetTransactionStatement",
    "ShowStatement",
    "StartBatchStatement",
    "StructBracedConstructor",
    "SubpipelineStatement",
    "TypedBracedConstructor",
    "UpdateConstructor",
    "WithReportModifier",
    "WithTimestamp",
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
