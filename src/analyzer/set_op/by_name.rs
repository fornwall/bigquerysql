use super::*;
use crate::ast::ColumnPropagationMode as P;

/// The place of a branch in the set operation, and the columns that it gives.
pub(super) type BranchNames<'a> = (usize, &'a NameList);

fn has(columns: &NameList, name: &str) -> bool {
    columns.position(name).is_some()
}

fn has_exactly<'n>(columns: &NameList, names: impl ExactSizeIterator<Item = &'n Arc<str>>) -> bool {
    columns.len() == names.len() && { names }.all(|name| has(columns, name))
}

fn repeats_earlier_name(columns: &NameList, index: usize) -> bool {
    columns.position(&columns[index].name) != Some(index)
}

/// Finds the names of the set operation's columns, and in each branch the position of each.
pub(super) fn match_branches(
    syntax: &SetOperationSyntax<'_>,
    branches: &mut [Branch],
) -> Result<Vec<Arc<str>>> {
    let by_name = branches.iter().map(|branch| &*branch.namelist).enumerate();
    let by_name = Vec::from_iter(by_name);
    reject_value_tables(syntax, &by_name)?;
    let names = match &syntax.first().column_list {
        Some(list) => names_from_list(syntax, list, &by_name)?,
        None => names_from_branches(syntax, &by_name)?,
    };
    for branch in branches {
        let positions = names.iter().map(|name| branch.namelist.position(name));
        branch.positions = Some(positions.collect());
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
    if let Some((branch, _)) = branches.find(|(_, columns)| columns.is_value_table()) {
        let (mode_name, label) = (mode_name(syntax.first()), syntax.branch_label(*branch));
        reject!(
            syntax.first().op.span,
            "Value table type not allowed in set operations when {mode_name} is used: {label}"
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
    for &(branch, columns) in branches {
        let at = syntax.branch_span(branch);
        for (index, name) in columns.iter().map(|column| &column.name).enumerate() {
            if is_internal_alias(name) {
                let (label, number) = (syntax.branch_label(branch), index + 1);
                reject!(
                    at,
                    "Anonymous columns are not allowed in set operations when {mode_name} is \
                     used: {label}, column {number}"
                );
            }
            if repeats_earlier_name(columns, index) {
                let label = syntax.branch_label(branch);
                reject!(
                    at,
                    "Duplicate columns found when using {mode_name} in set operations: {name} in \
                     {label}"
                );
            }
        }
    }

    let at = operator.op.span;
    let ((_, first), others) = branches
        .split_first()
        .expect("a set operation has branches");
    let first_label = syntax.branch_label(0);
    let mut names: Vec<Arc<str>> = first.iter().map(|column| column.name.clone()).collect();
    match propagation_mode(operator) {
        P::Inner => {
            names.retain(|name| others.iter().all(|(_, columns)| has(columns, name)));
            if names.is_empty() {
                reject!(
                    at,
                    "Queries of the set operation using {mode_name} do not have any columns in \
                     common"
                );
            }
        }
        P::Left => {
            for (branch, columns) in others {
                if !names.iter().any(|name| has(columns, name)) {
                    let label = syntax.capitalized_branch_label(*branch);
                    reject!(
                        at,
                        "{label} of the set operation with LEFT mode does not share any common \
                         columns with {first_label}"
                    );
                }
            }
        }
        P::Full => {
            let mut seen = NameSet::default();
            let columns = branches.iter().flat_map(|(_, columns)| columns.iter());
            let columns = columns.filter(|column| seen.insert(&column.name));
            names = columns.map(|column| column.name.clone()).collect();
        }
        P::Strict => {
            for (branch, columns) in others {
                if !has_exactly(columns, names.iter()) {
                    let (matching, label) = (matching_sql(operator), syntax.branch_label(*branch));
                    let [first, columns] = [first, columns].map(|it| column_names_to_string(it));
                    reject!(
                        at,
                        "{matching} requires all input queries to have identical column names, but \
                         {first_label} has {first} and {label} has {columns}"
                    );
                }
            }
        }
    }
    Ok(names)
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

    for &(branch, columns) in branches {
        for (index, name) in columns.iter().map(|column| &column.name).enumerate() {
            if listed.contains(name) && repeats_earlier_name(columns, index) {
                let label = syntax.branch_label(branch);
                reject!(
                    syntax.branch_span(branch),
                    "The column name {name} from the {list_name} list appears multiple times in \
                     {label}"
                );
            }
        }
    }

    let missing_in = |columns| names.iter().find(|name| !has(columns, &name.name));
    match propagation_mode(operator) {
        P::Inner => {
            for &(branch, columns) in branches {
                let Some(name) = missing_in(columns) else {
                    continue;
                };
                let (mode_name, label) = (mode_name(operator), syntax.branch_label(branch));
                return Err(not_found!(
                    name.span,
                    "The column name {name} from the {list_name} list does not appear in {label}. \
                     All columns in the {preposition} list must appear in each input query unless \
                     FULL {mode_name} or LEFT {mode_name} is specified"
                ));
            }
        }
        P::Full => {
            let is_missing =
                |name: &&&ast::Identifier| !branches.iter().any(|(_, it)| has(it, &name.name));
            if let Some(name) = names.iter().find(is_missing) {
                return Err(not_found!(
                    name.span,
                    "The column name {name} from the {list_name} list does not appear in any input \
                     queries."
                ));
            }
        }
        P::Left => {
            if let Some(name) = missing_in(branches[0].1) {
                let label = syntax.branch_label(0);
                return Err(not_found!(
                    name.span,
                    "The column name '{name}' from the LEFT {list_name} list must appear in {label}"
                ));
            }
        }
        P::Strict => {
            for &(branch, columns) in branches {
                if !has_exactly(columns, names.iter().map(|name| &name.name)) {
                    let label = syntax.capitalized_branch_label(branch);
                    let matching = matching_sql(operator);
                    reject!(
                        syntax.branch_span(branch),
                        "{label} must share the same set of column names as the {preposition} list \
                         when using {matching} {preposition}"
                    );
                }
            }
        }
    }
    Ok(names.iter().map(|name| Arc::clone(&name.name)).collect())
}
