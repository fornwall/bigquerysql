use super::*;
use crate::ast::ColumnPropagationMode as P;

/// The columns a branch gives a set operation, found by name.
pub(super) struct BranchNames<'a> {
    /// The branch's place in the set operation.
    branch: usize,
    columns: &'a NameList,
}

impl<'a> BranchNames<'a> {
    pub(super) fn new(branch: usize, columns: &'a NameList) -> Self {
        BranchNames { branch, columns }
    }

    pub(super) fn position(&self, name: &str) -> Option<usize> {
        self.columns.position(name)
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
    let by_name = branches.iter().enumerate();
    let by_name = by_name.map(|(index, branch)| BranchNames::new(index, &branch.namelist));
    let by_name = Vec::from_iter(by_name);
    reject_value_tables(syntax, &by_name)?;
    let names = match &syntax.first().column_list {
        Some(list) => names_from_list(syntax, list, &by_name)?,
        None => names_from_branches(syntax, &by_name)?,
    };
    let positions = by_name.iter().map(|branch| {
        let positions = names.iter().map(|name| branch.position(name));
        positions.collect()
    });
    let positions: Vec<Vec<Option<usize>>> = positions.collect();
    for (branch, positions) in branches.iter_mut().zip(positions) {
        branch.positions = Some(positions);
    }
    Ok(names)
}

fn mode_name(metadata: &ast::SetOperationMetadata) -> &'static str {
    let by_name = is_by_name(metadata);
    if by_name { "BY NAME" } else { "CORRESPONDING" }
}

pub(super) fn list_name(metadata: &ast::SetOperationMetadata) -> &'static str {
    let by_name = is_by_name(metadata);
    if by_name {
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

/// The names in brackets, as errors list them.
pub(in crate::analyzer) fn column_names_to_string(columns: &NameList) -> String {
    let names = columns
        .iter()
        .map(|column| to_identifier_literal(&column.name));
    format!("[{}]", Vec::from_iter(names).join(", "))
}

pub(super) fn reject_value_tables(
    syntax: &SetOperationSyntax<'_>,
    branches: &[BranchNames<'_>],
) -> Result<()> {
    let mut branches = branches.iter();
    if let Some(branch) = branches.find(|branch| branch.columns.is_value_table()) {
        reject!(
            syntax.first().op.span,
            "Value table type not allowed in set operations when {} is used: {}",
            mode_name(syntax.first()),
            syntax.branch_label(branch.branch)
        );
    }
    Ok(())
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
                reject!(
                    at,
                    "Anonymous columns are not allowed in set operations when {mode_name} is \
                     used: {}, column {}",
                    syntax.branch_label(branch.branch),
                    index + 1
                );
            }
            if branch.repeats_earlier_name(index) {
                reject!(
                    at,
                    "Duplicate columns found when using {mode_name} in set operations: {} in {}",
                    column.name,
                    syntax.branch_label(branch.branch)
                );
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
        P::Left => {
            let shares_none = |b: &&BranchNames<'_>| !names.iter().any(|name| b.has(name));
            others.iter().find(shares_none).map(|branch| {
                format!(
                    "{} of the set operation with LEFT mode does not share any common columns \
                     with {}",
                    syntax.capitalized_branch_label(branch.branch),
                    syntax.branch_label(0),
                )
            })
        }
        P::Full => {
            let mut seen = NameSet::default();
            let columns = branches.iter().flat_map(|branch| branch.columns.iter());
            let columns = columns.filter(|column| seen.insert(&column.name));
            names = columns.map(|column| column.name.clone()).collect();
            None
        }
        P::Strict => {
            let differs = |branch: &&BranchNames<'_>| !branch.has_exactly(names.iter());
            others.iter().find(differs).map(|branch| {
                format!(
                    "{} requires all input queries to have identical column names, but {} has {} \
                     and {} has {}",
                    matching_sql(operator),
                    syntax.branch_label(0),
                    column_names_to_string(first.columns),
                    syntax.branch_label(branch.branch),
                    column_names_to_string(branch.columns),
                )
            })
        }
    };
    match mismatch {
        None => Ok(names),
        Some(message) => Err(invalid!(operator.op.span, "{message}")),
    }
}

fn names_from_list(
    syntax: &SetOperationSyntax<'_>,
    list: &ast::IdentifierOrUnpackList,
    branches: &[BranchNames<'_>],
) -> Result<Vec<Arc<str>>> {
    let operator = syntax.first();
    let list_name = list_name(operator);
    let preposition = if is_by_name(operator) { "ON" } else { "BY" };

    let mut listed = NameSet::default();
    let mut names: Vec<&ast::Identifier> = Vec::with_capacity(list.len());
    for element in list {
        let identifier = listed_identifier(element)?;
        if !listed.insert(&identifier.name) {
            reject!(
                identifier.span,
                "Duplicate identifiers are not allowed in the {list_name} list: {identifier}"
            );
        }
        names.push(identifier);
    }

    for branch in branches {
        for (index, column) in branch.columns.iter().enumerate() {
            if listed.contains(&column.name) && branch.repeats_earlier_name(index) {
                reject!(
                    syntax.branch_span(branch.branch),
                    "The column name {} from the {list_name} list appears multiple times in {}",
                    column.name,
                    syntax.branch_label(branch.branch)
                );
            }
        }
    }

    let missing_in = |branch: &BranchNames<'_>| names.iter().find(|name| !branch.has(&name.name));
    let missing = match propagation_mode(operator) {
        P::Inner => branches.iter().find_map(|branch| {
            let name = missing_in(branch)?;
            let mode_name = mode_name(operator);
            let message = format!(
                "The column name {name} from the {list_name} list does not appear in {}. All \
                 columns in the {preposition} list must appear in each input query unless FULL \
                 {mode_name} or LEFT {mode_name} is specified",
                syntax.branch_label(branch.branch),
            );
            Some((name.span, message))
        }),
        P::Full => names
            .iter()
            .find(|name| !branches.iter().any(|branch| branch.has(&name.name)))
            .map(|name| {
                let message = format!(
                    "The column name {name} from the {list_name} list does not appear in any input \
                     queries."
                );
                (name.span, message)
            }),
        P::Left => missing_in(&branches[0]).map(|name| {
            let message = format!(
                "The column name '{name}' from the LEFT {list_name} list must appear in {}",
                syntax.branch_label(0),
            );
            (name.span, message)
        }),
        P::Strict => {
            let differs =
                |b: &&BranchNames<'_>| !b.has_exactly(names.iter().map(|name| &name.name));
            if let Some(branch) = branches.iter().find(differs) {
                reject!(
                    syntax.branch_span(branch.branch),
                    "{} must share the same set of column names as the {preposition} list when \
                     using {} {preposition}",
                    syntax.capitalized_branch_label(branch.branch),
                    matching_sql(operator)
                );
            }
            None
        }
    };
    match missing {
        None => Ok(names.iter().map(|name| Arc::clone(&name.name)).collect()),
        Some((span, message)) => Err(not_found!(span, "{message}")),
    }
}
