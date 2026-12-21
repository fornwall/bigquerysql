use crate::ast;
use std::borrow::Cow;

pub(crate) const SESSION_DATASET: &str = "_SESSION";

/// The error for a `_SESSION`-qualified name where BigQuery does not allow one, such
/// as a permanent table created in `_SESSION` or a project-qualified
/// `project._SESSION.table`.
pub const SESSION_IS_NOT_ALLOWED_HERE: &str = "Use of _SESSION is not allowed here";

/// The pieces between the dots of a path's written identifiers, empty ones
/// included.
pub(crate) fn dotted_pieces<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> impl Iterator<Item = &'a str> {
    names.into_iter().flat_map(|name| name.split('.'))
}

/// The segments a catalog object path names: its dotted pieces, empty ones
/// dropped.
pub fn written_path_segments<'p, 'a>(path: &'p [&'a str]) -> Cow<'p, [&'a str]> {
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

/// How a table path relates to the `_SESSION` dataset that holds a session's
/// temporary tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionReading<'a> {
    /// The path does not name a table in `_SESSION`.
    NotTheSessionDataset,
    /// `_SESSION.name`, naming the session's temporary table `name`.
    Table(&'a str),
    /// `project._SESSION.name`, which BigQuery rejects.
    ProjectQualified,
}

/// Reads a table path, split into its dotted segments, as a reference into
/// `_SESSION`; the dataset name is matched case-sensitively.
pub fn session_reading<'a>(segments: &[&'a str]) -> SessionReading<'a> {
    match segments {
        [dataset, name] if *dataset == SESSION_DATASET => SessionReading::Table(name),
        [_, dataset, _] if *dataset == SESSION_DATASET => SessionReading::ProjectQualified,
        _ => SessionReading::NotTheSessionDataset,
    }
}

/// The temporary table a path could name: a single segment, or the table of
/// `_SESSION.name`; `None` for any other path.
pub fn temporary_table_name<'a>(segments: &[&'a str]) -> Option<&'a str> {
    match (segments, session_reading(segments)) {
        ([name], _) => Some(name),
        (_, SessionReading::Table(name)) => Some(name),
        _ => None,
    }
}

fn names_of(path: &ast::PathExpression) -> Vec<&str> {
    path.names.iter().map(ast::Identifier::as_str).collect()
}

pub(crate) fn names_nothing(path: &ast::PathExpression) -> bool {
    written_path_segments(&names_of(path)).is_empty()
}

pub(crate) fn names_its_temporary_table(path: &ast::PathExpression) -> bool {
    let names = names_of(path);
    temporary_table_name(&written_path_segments(&names)).is_some()
}

pub(crate) fn places_a_table_in_the_session_dataset(path: &ast::PathExpression) -> bool {
    let names = names_of(path);
    session_reading(&written_path_segments(&names)) != SessionReading::NotTheSessionDataset
}
