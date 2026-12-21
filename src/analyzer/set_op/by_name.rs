use super::{Branch, SetOperationSyntax, is_by_name, propagation_mode, propagation_mode_name};
use crate::analyzer::index::NameIndex;
use crate::analyzer::{NamedColumn, is_internal_alias};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved::SetOperationColumnPropagationMode as P;
use std::sync::Arc;

/// The columns a branch gives a set operation, found by name.
pub(super) struct BranchNames<'a> {
    /// The branch's place in the set operation.
    branch: usize,
    columns: &'a [NamedColumn],
    index: NameIndex,
}

impl<'a> BranchNames<'a> {
    pub(super) fn new(branch: usize, columns: &'a [NamedColumn]) -> Self {
        BranchNames {
            branch,
            columns,
            index: NameIndex::new(columns),
        }
    }

    /// The position of the first column named `name`.
    pub(super) fn position(&self, name: &str) -> Option<usize> {
        self.index.position(self.columns, name, 0)
    }

    fn has(&self, name: &str) -> bool {
        self.position(name).is_some()
    }

    fn has_exactly<'n>(&self, names: impl ExactSizeIterator<Item = &'n Arc<str>>) -> bool {
        self.columns.len() == names.len() && { names }.all(|name| self.has(name))
    }

    fn repeats_earlier_name(&self, index: usize) -> bool {
        self.position(&self.columns[index].name) != Some(index)
    }
}

/// Finds the names of the set operation's columns, and in each branch the position of each.
pub(super) fn match_branches(
    syntax: &SetOperationSyntax<'_>,
    branches: &mut [Branch],
) -> Result<Vec<Arc<str>>> {
    let by_name: Vec<BranchNames<'_>> = branches
        .iter()
        .enumerate()
        .map(|(index, branch)| BranchNames::new(index, &branch.namelist))
        .collect();
    reject_value_tables(syntax, &by_name)?;
    let names = match &syntax.first().column_list {
        Some(list) => names_from_list(syntax, list, &by_name)?,
        None => names_from_branches(syntax, &by_name)?,
    };
    let positions: Vec<Vec<Option<usize>>> = by_name
        .iter()
        .map(|branch| names.iter().map(|name| branch.position(name)).collect())
        .collect();
    for (branch, positions) in branches.iter_mut().zip(positions) {
        branch.positions = Some(positions);
    }
    Ok(names)
}

fn mode_name(metadata: &ast::SetOperationMetadata) -> &'static str {
    if is_by_name(metadata) {
        "BY NAME"
    } else {
        "CORRESPONDING"
    }
}

pub(super) fn list_name(metadata: &ast::SetOperationMetadata) -> &'static str {
    if is_by_name(metadata) {
        "BY NAME ON"
    } else {
        "CORRESPONDING BY"
    }
}

/// The column matching with its propagation mode, where that is not the default.
fn matching_sql(metadata: &ast::SetOperationMetadata) -> String {
    let name = mode_name(metadata);
    match (is_by_name(metadata), propagation_mode(metadata)) {
        (true, P::Strict) | (false, P::Inner) => name.to_string(),
        _ => format!("{} {name}", propagation_mode_name(metadata)),
    }
}

fn column_names_to_string(branch: &BranchNames<'_>) -> String {
    let names: Vec<String> = branch
        .columns
        .iter()
        .map(|column| crate::lexer::keyword::to_identifier_literal(&column.name))
        .collect();
    format!("[{}]", names.join(", "))
}

pub(super) fn reject_value_tables(
    syntax: &SetOperationSyntax<'_>,
    branches: &[BranchNames<'_>],
) -> Result<()> {
    let value_table = |b: &&BranchNames<'_>| b.columns.iter().any(|c| c.is_value_table_column);
    branches.iter().find(value_table).map_or(Ok(()), |branch| {
        Err(Error::invalid_clause(
            Some(syntax.first().op_span),
            format!(
                "Value table type not allowed in set operations when {} is used: {}",
                mode_name(syntax.first()),
                syntax.branch_label(branch.branch),
            ),
        ))
    })
}

/// The names of the set operation's columns when no list gives them.
pub(super) fn names_from_branches(
    syntax: &SetOperationSyntax<'_>,
    branches: &[BranchNames<'_>],
) -> Result<Vec<Arc<str>>> {
    let operator = syntax.first();
    let mode_name = mode_name(operator);
    for branch in branches {
        let at = Some(syntax.branch_span(branch.branch));
        for (index, column) in branch.columns.iter().enumerate() {
            if is_internal_alias(&column.name) {
                return Err(Error::invalid_clause(
                    at,
                    format!(
                        "Anonymous columns are not allowed in set operations when {mode_name} is \
                         used: {}, column {}",
                        syntax.branch_label(branch.branch),
                        index + 1,
                    ),
                ));
            }
            if branch.repeats_earlier_name(index) {
                return Err(Error::duplicate_name(
                    at,
                    format!(
                        "Duplicate columns found when using {mode_name} in set operations: {} in \
                         {}",
                        column.name,
                        syntax.branch_label(branch.branch),
                    ),
                ));
            }
        }
    }

    let (first, others) = branches
        .split_first()
        .expect("a set operation has branches");
    let mut names: Vec<Arc<str>> = first.columns.iter().map(|c| c.name.clone()).collect();
    let mismatch = match propagation_mode(operator) {
        P::Inner => {
            names.retain(|name| others.iter().all(|branch| branch.has(name)));
            names.is_empty().then(|| {
                format!(
                    "Queries of the set operation using {mode_name} do not have any columns in \
                     common"
                )
            })
        }
        P::Left => others
            .iter()
            .find(|branch| !names.iter().any(|name| branch.has(name)))
            .map(|branch| {
                format!(
                    "{} of the set operation with LEFT mode does not share any common columns \
                     with {}",
                    syntax.capitalized_branch_label(branch.branch),
                    syntax.branch_label(0),
                )
            }),
        P::Full => {
            let mut seen = NameSet::default();
            names = branches
                .iter()
                .flat_map(|branch| branch.columns)
                .filter(|column| seen.insert(&column.name))
                .map(|column| column.name.clone())
                .collect();
            None
        }
        P::Strict => others
            .iter()
            .find(|branch| !branch.has_exactly(names.iter()))
            .map(|branch| {
                format!(
                    "{} requires all input queries to have identical column names, but {} has {} \
                     and {} has {}",
                    matching_sql(operator),
                    syntax.branch_label(0),
                    column_names_to_string(first),
                    syntax.branch_label(branch.branch),
                    column_names_to_string(branch),
                )
            }),
    };
    match mismatch {
        None => Ok(names),
        Some(message) => Err(Error::invalid_clause(Some(operator.op_span), message)),
    }
}

/// The names in the BY NAME ON or CORRESPONDING BY list.
fn names_from_list(
    syntax: &SetOperationSyntax<'_>,
    list: &ast::ColumnMatchList,
    branches: &[BranchNames<'_>],
) -> Result<Vec<Arc<str>>> {
    let operator = syntax.first();
    let list_name = list_name(operator);
    let preposition = if is_by_name(operator) { "ON" } else { "BY" };

    let mut listed = NameSet::default();
    let mut names: Vec<(Arc<str>, crate::Span)> = Vec::with_capacity(list.columns.len());
    for element in &list.columns {
        let ast::IdentifierOrUnpack::Identifier(identifier) = element else {
            return Err(Error::unsupported(
                "a `**` unpack in a CORRESPONDING BY / BY NAME ON list (an internal error in \
                 both GoogleSQL and BigQuery)",
            ));
        };
        if !listed.insert(&identifier.name) {
            return Err(Error::duplicate_name(
                Some(identifier.span),
                format!(
                    "Duplicate identifiers are not allowed in the {list_name} list: {}",
                    identifier.name
                ),
            ));
        }
        names.push((identifier.name.as_str().into(), identifier.span));
    }

    for branch in branches {
        for (index, column) in branch.columns.iter().enumerate() {
            if listed.contains(&column.name) && branch.repeats_earlier_name(index) {
                return Err(Error::duplicate_name(
                    Some(syntax.branch_span(branch.branch)),
                    format!(
                        "The column name {} from the {list_name} list appears multiple times in {}",
                        column.name,
                        syntax.branch_label(branch.branch),
                    ),
                ));
            }
        }
    }

    let missing_in = |branch: &BranchNames<'_>| names.iter().find(|(name, _)| !branch.has(name));
    let missing = match propagation_mode(operator) {
        P::Inner => branches.iter().find_map(|branch| {
            let (name, span) = missing_in(branch)?;
            let mode_name = mode_name(operator);
            let message = format!(
                "The column name {name} from the {list_name} list does not appear in {}. All \
                 columns in the {preposition} list must appear in each input query unless FULL \
                 {mode_name} or LEFT {mode_name} is specified",
                syntax.branch_label(branch.branch),
            );
            Some((span, message))
        }),
        P::Full => names
            .iter()
            .find(|(name, _)| !branches.iter().any(|branch| branch.has(name)))
            .map(|(name, span)| {
                let message = format!(
                    "The column name {name} from the {list_name} list does not appear in any \
                     input queries."
                );
                (span, message)
            }),
        P::Left => missing_in(&branches[0]).map(|(name, span)| {
            let message = format!(
                "The column name '{name}' from the LEFT {list_name} list must appear in {}",
                syntax.branch_label(0),
            );
            (span, message)
        }),
        P::Strict => {
            let differs = |b: &&BranchNames<'_>| !b.has_exactly(names.iter().map(|(name, _)| name));
            if let Some(branch) = branches.iter().find(differs) {
                return Err(Error::invalid_clause(
                    Some(syntax.branch_span(branch.branch)),
                    format!(
                        "{} must share the same set of column names as the {preposition} list \
                         when using {} {preposition}",
                        syntax.capitalized_branch_label(branch.branch),
                        matching_sql(operator),
                    ),
                ));
            }
            None
        }
    };
    match missing {
        None => Ok(names.into_iter().map(|(name, _)| name).collect()),
        Some((span, message)) => Err(Error::name_not_found(Some(*span), message)),
    }
}
