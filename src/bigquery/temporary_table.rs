use crate::ast;
use std::borrow::Cow;

pub(crate) const SESSION_DATASET: &str = "_SESSION";

/// The error for a `_SESSION`-qualified name where BigQuery does not allow one, such
/// as a permanent table created in `_SESSION` or a project-qualified
/// `project._SESSION.table`.
pub const SESSION_NOT_ALLOWED: &str = "Use of _SESSION is not allowed here";

/// The pieces between the dots of a path's written identifiers, empty ones
/// included.
pub(crate) fn dotted_pieces<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> impl Iterator<Item = &'a str> {
    names.into_iter().flat_map(|name| name.split('.'))
}

/// The segments of a catalog object's path, whose identifiers may hold several between dots:
/// `` `a.b`.c `` has three. Empty ones are dropped.
pub fn path_segments<'p, 'a>(path: &'p [&'a str]) -> Cow<'p, [&'a str]> {
    if path.iter().any(|name| name.contains('.')) {
        Cow::Owned(
            dotted_pieces(path.iter().copied())
                .filter(|piece| !piece.is_empty())
                .collect(),
        )
    } else {
        Cow::Borrowed(path)
    }
}

/// A table path that names the `_SESSION` dataset, which holds a session's temporary tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPath<'a> {
    /// `_SESSION.name`, naming the session's temporary table `name`.
    Table(&'a str),
    /// `project._SESSION.name`, which BigQuery rejects.
    ProjectQualified,
}

/// Reads a table path, split into its dotted segments, as one that names `_SESSION`, which
/// is matched case-sensitively; `None` for any other path.
pub fn session_path<'a>(segments: &[&'a str]) -> Option<SessionPath<'a>> {
    match segments {
        [SESSION_DATASET, name] => Some(SessionPath::Table(name)),
        [_, SESSION_DATASET, _] => Some(SessionPath::ProjectQualified),
        _ => None,
    }
}

/// The temporary table a path could name: a single segment, or the table of
/// `_SESSION.name`; `None` for any other path.
pub fn temporary_table_name<'a>(segments: &[&'a str]) -> Option<&'a str> {
    match segments {
        [name] | [SESSION_DATASET, name] => Some(name),
        _ => None,
    }
}

fn names_of(path: &ast::PathExpression) -> Vec<&str> {
    path.names.iter().map(ast::Identifier::as_str).collect()
}

pub(crate) fn names_nothing(path: &ast::PathExpression) -> bool {
    path_segments(&names_of(path)).is_empty()
}

pub(crate) fn names_its_temporary_table(path: &ast::PathExpression) -> bool {
    let names = names_of(path);
    temporary_table_name(&path_segments(&names)).is_some()
}

pub(crate) fn places_a_table_in_the_session_dataset(path: &ast::PathExpression) -> bool {
    let names = names_of(path);
    session_path(&path_segments(&names)).is_some()
}
