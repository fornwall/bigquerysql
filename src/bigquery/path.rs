//! How BigQuery divides the paths that a statement writes, and which of them name a temporary
//! table.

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

/// The [`dotted_pieces`] of a resolved name path.
pub(crate) fn name_parts(name_path: &[String]) -> Vec<&str> {
    dotted_pieces(name_path.iter().map(String::as_str)).collect()
}

/// The [`dotted_pieces`] of a written path.
pub(crate) fn path_pieces(path: &ast::PathExpression) -> impl Iterator<Item = &str> {
    dotted_pieces(path.names.iter().map(ast::Identifier::as_str))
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

pub(crate) fn is_empty_path(path: &ast::PathExpression) -> bool {
    path_pieces(path).all(str::is_empty)
}

pub(crate) fn is_temporary_table_path(path: &ast::PathExpression) -> bool {
    let names = path.name_strs();
    temporary_table_name(&path_segments(&names)).is_some()
}

pub(crate) fn is_session_path(path: &ast::PathExpression) -> bool {
    let names = path.name_strs();
    session_path(&path_segments(&names)).is_some()
}
