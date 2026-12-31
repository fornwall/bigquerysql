use std::fmt::{self, Write as _};

/// A range of bytes in the SQL text that was parsed, from `start` up to but not including
/// `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    /// The offset of the first byte.
    pub start: usize,
    /// The offset just past the last byte.
    pub end: usize,
}

impl Span {
    /// The range from `start` to `end`, unchecked against any text.
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    /// The smallest range covering both spans.
    #[must_use]
    pub fn to(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    #[must_use]
    pub(crate) fn to_opt(self, other: Option<Span>) -> Span {
        match other {
            Some(other) => self.to(other),
            None => self,
        }
    }

    #[must_use]
    pub(crate) fn to_end_of<T: crate::ast::visit::SyntaxNode>(self, other: &Option<T>) -> Span {
        other
            .as_ref()
            .map_or(self, |other| self.to(other.node_span()))
    }

    /// The text the span covers in `src`, or an empty string when the span does not fall on
    /// character boundaries within `src`.
    #[must_use]
    pub fn text<'s>(&self, src: &'s str) -> &'s str {
        src.get(self.start..self.end).unwrap_or("")
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}-{}]", self.start, self.end)
    }
}

/// A line and column in SQL text, both counted from 1, as BigQuery reports them in
/// `at [line:column]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    /// The line; `\n`, `\r` and `\r\n` each end a line.
    pub line: u32,
    /// The column in characters, with a tab advancing to the next multiple of eight plus one.
    pub column: u32,
}

impl Position {
    /// The position of the byte at `byte_offset` in `src`; an offset past the end of `src`
    /// counts as its end.
    pub fn in_source(src: &str, byte_offset: usize) -> Position {
        let before = &src[..src.floor_char_boundary(byte_offset)];
        let breaks = before.matches(['\n', '\r']).count() - before.matches("\r\n").count();
        let line = &before[last_line_start(before)..];
        Position {
            line: 1 + breaks as u32,
            column: line.chars().fold(1, next_column),
        }
    }

    /// The byte offset of this position in `src`, the inverse of
    /// [`in_source`](Self::in_source); `None` for a position outside `src` or inside the
    /// columns a tab spans.
    pub fn byte_offset(self, src: &str) -> Option<usize> {
        let mut start = 0;
        for _ in 0..self.line.checked_sub(1)? {
            start += line_at(src, start).len();
            let line_break = if src[start..].starts_with("\r\n") {
                2
            } else {
                1
            };
            start += line_break;
            if start > src.len() {
                return None;
            }
        }
        let line = line_at(src, start);
        let mut column = 1;
        for (offset, ch) in line.char_indices().chain([(line.len(), ' ')]) {
            if column >= self.column {
                return (column == self.column).then_some(start + offset);
            }
            column = next_column(column, ch);
        }
        None
    }
}

/// `head`, then the line of `src` that `span` starts on, with tabs expanded, and a caret under
/// `column` of that line, each on a line of its own.
pub(crate) fn with_caret_line(mut head: String, column: u32, span: Span, src: &str) -> String {
    let before = &src[..src.floor_char_boundary(span.start)];
    let mut end = 1;
    head.push('\n');
    for ch in line_at(src, last_line_start(before)).chars() {
        let next = next_column(end, ch);
        if ch == '\t' {
            head.extend((end..next).map(|_| ' '));
        } else {
            head.push(ch);
        }
        end = next;
    }
    head.push('\n');
    head.extend((1..column.clamp(1, end)).map(|_| ' '));
    head.push('^');
    head
}

fn last_line_start(text: &str) -> usize {
    text.rfind(['\n', '\r']).map_or(0, |index| index + 1)
}

/// The rest of the line from `start`, without its line break.
fn line_at(src: &str, start: usize) -> &str {
    src[start..].split(['\n', '\r']).next().unwrap_or("")
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// The column after `ch` at `column`.
fn next_column(column: u32, ch: char) -> u32 {
    if ch == '\t' {
        column.next_multiple_of(8) + 1
    } else {
        column + 1
    }
}

/// The error of a statement that breaks a rule, formatted as [`format!`] does, at a [`Span`] or
/// an option of one if that comes before the message.
macro_rules! invalid {
    ($message:literal $($arguments:tt)*) => {
        $crate::error::Error::invalid(None, format_args!($message $($arguments)*))
    };
    ($span:expr, $($message:tt)+) => {
        $crate::error::Error::invalid(Option::from($span), format_args!($($message)+))
    };
}

/// The error for a value of a type that its place does not accept, formatted as by [`invalid!`].
macro_rules! mismatch {
    ($($error:tt)+) => {
        invalid!($($error)+).reclassified_as($crate::error::AnalysisKind::TypeMismatch)
    };
}

/// The error for a name that is not in scope, formatted as by [`invalid!`].
macro_rules! not_found {
    ($($error:tt)+) => {
        invalid!($($error)+).reclassified_as($crate::error::AnalysisKind::NameNotFound)
    };
}

/// Returns the error that [`invalid!`] makes of the same arguments.
macro_rules! reject {
    ($($error:tt)+) => {
        return Err(invalid!($($error)+))
    };
}

/// What an [`ErrorKind::Analysis`] error reports, for programs that react to errors
/// without matching their messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalysisKind {
    /// The statement breaks a rule of BigQuery that no other kind names.
    Invalid,
    /// The catalog has no table at the referenced path.
    TableNotFound,
    /// The catalog has no model at the referenced path.
    ModelNotFound,
    /// The catalog has no connection at the referenced path.
    ConnectionNotFound,
    /// The catalog has no property graph at the referenced path.
    PropertyGraphNotFound,
    /// A constraint statement names a table the catalog does not have.
    ConstraintTableNotFound,
    /// A catalog lookup failed; see [`Error::catalog_cause`].
    CatalogFailure,
    /// A column, alias, field or other name does not resolve in scope.
    NameNotFound,
    /// A named query parameter the analysis options do not declare.
    ParameterNotFound,
    /// An expression has a type its context does not accept.
    TypeMismatch,
    /// The input exceeds a nesting or size limit.
    ResourceExhausted,
    /// An invalid option value, column default, clustering, key or connection, an invalid name of
    /// a field or of an object, or a table without a change history that is asked for one, which
    /// BigQuery reports as an invalid value rather than an invalid query.
    InvalidValue,
    /// A primary key added to a table that has one, which BigQuery reports as a duplicate.
    AlreadyExists,
    /// An error BigQuery reports when it runs the statement as a step of a script, rather
    /// than when it analyzes the statement.
    ScriptStepRestriction,
}

impl AnalysisKind {
    fn is_missing_object(self) -> bool {
        use AnalysisKind as K;
        matches!(
            self,
            K::TableNotFound
                | K::ModelNotFound
                | K::ConnectionNotFound
                | K::PropertyGraphNotFound
                | K::ConstraintTableNotFound
        )
    }
}

/// What an [`Error`] reports: invalid SQL, SQL that does not analyze, or SQL this crate does
/// not support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The input contains text that is not a SQL token, such as an unterminated string.
    Lex,
    /// The tokens do not form a valid statement, expression or type.
    Parse,
    /// The SQL is well-formed but does not resolve against the catalog, does not type-check or
    /// breaks a BigQuery rule.
    Analysis(AnalysisKind),
    /// Valid GoogleSQL that this crate does not support yet. It is not a verdict on the input.
    Unsupported,
}

/// An error that parsing or analysis reports: what kind of problem it is, BigQuery's message
/// for it, and where in the SQL it arose.
///
/// [`Display`](fmt::Display) renders the error as BigQuery reports it, with an
/// `at [line:column]` suffix when the error has a position;
/// [`caret_string`](Error::caret_string) also shows the offending line.
///
/// ```
/// use bigquerysql::{ErrorKind, Position};
///
/// let error = bigquerysql::parse("SELECT 1 +").unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::Parse);
/// assert_eq!(error.message(), "Syntax error: Unexpected end of statement");
/// assert_eq!(error.position(), Some(Position { line: 1, column: 11 }));
/// assert_eq!(error.to_string(), "Syntax error: Unexpected end of statement at [1:11]");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(Box<Fields>);

// An error's contents. `Error` boxes them because every fallible call in the crate returns
// `Result<T, Error>`: held inline, they made each such result, and each `?` that moves one,
// 72 bytes wide.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fields {
    kind: ErrorKind,
    message: String,
    span: Option<Span>,
    position: Option<Position>,
    details: Option<Box<Details>>,
}

/// What an analysis error knows beyond its message, kept out of line because few errors have it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Details {
    object_path: Option<Box<[Box<str>]>>,
    catalog_failure: Option<crate::catalog::CatalogFailure>,
    /// Whether the message already names the stored view or routine body it arose in.
    names_its_stored_body: bool,
    /// Whether that stored body is a table function's.
    names_a_table_function: bool,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_unsupported() {
            f.write_str("unsupported: ")?;
        }
        f.write_str(self.message())?;
        if let Some(position) = self.0.position {
            write!(f, " at [{position}]")?;
        }
        f.write_str(crate::bigquery::syntax_error_hint(self))
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.catalog_cause().map(|failure| failure as _)
    }
}

/// Wraps a [`Catalog`](crate::Catalog) failure in an unpositioned
/// [`AnalysisKind::CatalogFailure`] error that keeps the failure as its
/// [`catalog_cause`](Error::catalog_cause).
impl From<crate::catalog::CatalogFailure> for Error {
    fn from(failure: crate::catalog::CatalogFailure) -> Self {
        Error::from_catalog_failure(None, failure)
    }
}

/// The result type of parsing and analysis.
pub type Result<T> = std::result::Result<T, Error>;

pub(crate) const fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

impl Error {
    /// What kind of problem the error reports.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    /// The error's message as BigQuery words it, without the position. For an
    /// [`ErrorKind::Unsupported`] error, a description of the unsupported construct.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// The message, for a rule that adds context to an error it passes on.
    pub(crate) fn message_mut(&mut self) -> &mut String {
        &mut self.0.message
    }

    /// The error, which also asks whether `name` was meant if there is one.
    pub(crate) fn suggesting(mut self, name: Option<impl fmt::Display>) -> Error {
        if let Some(name) = name {
            let _ = write!(self.message_mut(), "; Did you mean {name}?");
        }
        self
    }

    /// The error with its analysis kind replaced by `kind`; other kinds of error are unchanged.
    #[must_use]
    pub(crate) fn reclassified_as(mut self, kind: AnalysisKind) -> Error {
        if let ErrorKind::Analysis(current) = &mut self.0.kind {
            *current = kind;
        }
        self
    }

    /// The byte range of the SQL the error is about, when it has one.
    #[must_use]
    pub fn span(&self) -> Option<Span> {
        self.0.span
    }

    /// The line and column BigQuery reports for the error, when it has one.
    #[must_use]
    pub fn position(&self) -> Option<Position> {
        self.0.position
    }

    /// The path, as written in the SQL, of the catalog object an analysis error is about, such as
    /// the table an [`AnalysisKind::TableNotFound`] error could not find.
    #[must_use]
    pub fn object_path(&self) -> Option<&[Box<str>]> {
        self.0.details.as_ref()?.object_path.as_deref()
    }

    /// The failure a [`Catalog`](crate::Catalog) lookup returned, for an
    /// [`AnalysisKind::CatalogFailure`] error.
    #[must_use]
    pub fn catalog_cause(&self) -> Option<&crate::catalog::CatalogFailure> {
        self.0.details.as_ref()?.catalog_failure.as_ref()
    }

    /// The error as [`Display`](fmt::Display) renders it, followed by the line of `sql` the
    /// error is on and a caret under its column. `sql` must be the text that was parsed or
    /// analyzed. An error without a location renders as `Display` alone.
    ///
    /// ```
    /// let sql = "SELECT 1 +";
    /// let error = bigquerysql::parse(sql).unwrap_err();
    /// assert_eq!(
    ///     error.caret_string(sql),
    ///     "Syntax error: Unexpected end of statement at [1:11]\nSELECT 1 +\n          ^",
    /// );
    /// ```
    #[must_use]
    pub fn caret_string(&self, sql: &str) -> String {
        let rendered = self.to_string();
        match (self.0.position, self.0.span) {
            (Some(position), Some(span)) => with_caret_line(rendered, position.column, span, sql),
            _ => rendered,
        }
    }

    /// An unpositioned analysis error, for example for a [`Catalog`](crate::Catalog) hook to
    /// return.
    #[cold]
    #[must_use]
    pub fn analysis(kind: AnalysisKind, message: impl Into<String>) -> Error {
        Error::analysis_of(kind, None, message)
    }

    #[cold]
    pub(crate) fn invalid_value(message: impl Into<String>) -> Error {
        Error::analysis(AnalysisKind::InvalidValue, message)
    }

    /// An error for valid SQL that a program cannot handle yet, described by `feature`.
    #[cold]
    #[must_use]
    pub fn unsupported(feature: impl Into<String>) -> Error {
        Error::new(ErrorKind::Unsupported, feature.into(), None, None)
    }

    /// The error with its location replaced, for example to remove a location that does not
    /// apply, or to place an error found in a fragment of a larger text into that text.
    #[must_use]
    pub fn with_location(mut self, span: Option<Span>, position: Option<Position>) -> Error {
        self.0.span = span;
        self.0.position = position;
        self
    }

    /// This error, at `at` if it is an analysis error without a place.
    #[must_use]
    pub(crate) fn or_at(self, at: Option<Span>) -> Error {
        if self.0.span.is_some() || self.is_unsupported() {
            return self;
        }
        self.with_location(at, None)
    }

    /// The error naming `path` as the catalog object it is about; see
    /// [`object_path`](Error::object_path).
    #[must_use]
    pub fn with_object_path<S: Into<Box<str>>>(
        mut self,
        path: impl IntoIterator<Item = S>,
    ) -> Error {
        self.details_mut().object_path = Some(path.into_iter().map(Into::into).collect());
        self
    }

    fn details_mut(&mut self) -> &mut Details {
        self.0.details.get_or_insert_default()
    }

    /// The analysis category, for an analysis error.
    pub(crate) fn analysis_kind(&self) -> Option<AnalysisKind> {
        match self.0.kind {
            ErrorKind::Analysis(kind) => Some(kind),
            _ => None,
        }
    }

    pub(crate) fn is_unsupported(&self) -> bool {
        self.0.kind == ErrorKind::Unsupported
    }

    #[cold]
    pub(crate) fn from_catalog_failure(
        span: Option<Span>,
        failure: crate::catalog::CatalogFailure,
    ) -> Self {
        let mut error = Error::analysis_of(AnalysisKind::CatalogFailure, span, failure.message());
        error.details_mut().catalog_failure = Some(failure);
        error
    }

    /// This error of what a script step evaluates at `at`. An object that is missing stays one, and
    /// an invalid value.
    #[must_use]
    pub(crate) fn in_a_script_step_at(mut self, at: Span) -> Self {
        match &mut self.0.kind {
            ErrorKind::Analysis(AnalysisKind::CatalogFailure | AnalysisKind::InvalidValue) => {
                return self;
            }
            ErrorKind::Analysis(kind) if !kind.is_missing_object() => {
                *kind = AnalysisKind::ScriptStepRestriction;
            }
            _ => {}
        }
        self.in_script_at(at)
    }

    /// This error where BigQuery reports it for what a script evaluates at `at`: there if it has no
    /// position, or is of an object that is missing.
    fn in_script_at(mut self, at: Span) -> Self {
        let is_missing =
            matches!(self.0.kind, ErrorKind::Analysis(kind) if kind.is_missing_object());
        if is_missing || self.0.span.is_none() && self.0.position.is_none() {
            self.0.span = Some(at);
            self.0.position = None;
        }
        self
    }

    fn name_stored_body(&mut self, clause: &str) -> bool {
        if !matches!(self.0.kind, ErrorKind::Analysis(_)) || stored_body::names_the_body(self) {
            return false;
        }
        self.details_mut().names_its_stored_body = true;
        self.0.message.push_str("; ");
        self.0.message.push_str(clause);
        true
    }

    #[cold]
    pub(crate) fn invalid(span: Option<Span>, message: fmt::Arguments<'_>) -> Error {
        Error::analysis_of(AnalysisKind::Invalid, span, fmt::format(message))
    }

    fn new(
        kind: ErrorKind,
        message: String,
        span: Option<Span>,
        position: Option<Position>,
    ) -> Error {
        Error(Box::new(Fields {
            kind,
            message,
            span,
            position,
            details: None,
        }))
    }

    /// An error of the lexer or the parser at `span` of `src`.
    #[cold]
    pub(crate) fn in_source(kind: ErrorKind, src: &str, span: Span, message: String) -> Error {
        let position = Position::in_source(src, span.start);
        Error::new(kind, message, Some(span), Some(position))
    }

    #[cold]
    pub(crate) fn analysis_of(
        kind: AnalysisKind,
        span: impl Into<Option<Span>>,
        message: impl Into<String>,
    ) -> Error {
        Error::new(ErrorKind::Analysis(kind), message.into(), span.into(), None)
    }

    /// This error of a query or an expression at `at` of a script.
    pub(crate) fn of_query_in_script(self, at: Span) -> Error {
        use AnalysisKind as K;
        let prefix = match self.0.kind {
            ErrorKind::Unsupported | ErrorKind::Analysis(K::CatalogFailure) => return self,
            ErrorKind::Analysis(K::InvalidValue) => "Invalid value: ",
            ErrorKind::Analysis(kind) if kind == K::AlreadyExists || kind.is_missing_object() => "",
            _ => "Query error: ",
        };
        self.in_script_at(at).prefixed(prefix)
    }

    /// This error of a step in the body of a procedure as creating the procedure reports it.
    /// `begin` is where `sql` has the body.
    pub(crate) fn of_procedure_body(self, sql: &str, begin: usize) -> Error {
        let mut error = self.with_source(sql);
        if let ErrorKind::Analysis(kind) = &mut error.0.kind
            && let AnalysisKind::InvalidValue | AnalysisKind::ScriptStepRestriction = kind
        {
            *kind = AnalysisKind::Invalid;
        }
        // BigQuery finds no position after a line break in a message, where it would change it from
        // one in the text of the body to one in the request.
        if error.0.message.contains('\n')
            && let Some(span) = error.0.span
        {
            let position = Position::in_source(&sql[begin..], span.start - begin);
            error.0.message += &format!(" at [{position}]");
            error.0.position = Some(Position::in_source(sql, begin));
        }
        error.prefixed(
            "Error validating procedure body (add OPTIONS(strict_mode=false) to suppress): ",
        )
    }

    pub(crate) fn prefixed(mut self, prefix: &str) -> Error {
        let is_verdict = !matches!(
            self.0.kind,
            ErrorKind::Unsupported | ErrorKind::Analysis(AnalysisKind::CatalogFailure)
        );
        if is_verdict {
            self.0.message.insert_str(0, prefix);
        }
        self
    }

    /// The error of `statement` as BigQuery words it once it runs the statement as a script.
    pub(crate) fn of_script_step(mut self, statement: Span) -> Error {
        let prefix = match self.0.kind {
            ErrorKind::Analysis(AnalysisKind::ScriptStepRestriction) => "Query error: ",
            ErrorKind::Analysis(AnalysisKind::InvalidValue) => "Invalid value: ",
            ErrorKind::Analysis(AnalysisKind::ConnectionNotFound) => "",
            _ => return self,
        };
        self.0.message.insert_str(0, prefix);
        let start = Span::new(statement.start, statement.start);
        self.0.span.get_or_insert(start);
        self
    }

    pub(crate) fn with_source(mut self, src: &str) -> Error {
        if let (ErrorKind::Analysis(_), Some(span), None) =
            (self.0.kind, self.0.span, self.0.position)
        {
            self.0.position = Some(Position::in_source(src, span.start));
        }
        self
    }
}

/// The errors a statement reports for a stored body it reads, re-exported by
/// [`service::stored_body`](crate::service::stored_body).
pub(crate) mod stored_body {
    use super::{Error, Position};

    /// The error a statement reports when the query of a view it reads, named `written` in the
    /// statement, fails with `error`: the message names the view, and the position stays in
    /// the view's query. An error that already names a stored body is returned unchanged.
    #[must_use]
    pub fn view_error(mut error: Error, written: &str) -> Error {
        error.name_stored_body(&format!("failed to parse view '{written}'"));
        error
    }

    /// The error a call reports when the statement of the persistent function it calls fails
    /// with `error`: the message names the function's statement, and the error has no
    /// position. An error that already names a stored body is returned unchanged.
    #[must_use]
    pub fn function_error(mut error: Error) -> Error {
        if error.name_stored_body("failed to parse CREATE [TEMP] FUNCTION statement") {
            error.0.span = None;
            error.0.position = None;
        }
        error
    }

    /// The error a call reports when the statement of the table function it calls fails with
    /// `error`: the message names the function's statement, and the position stays in it. An
    /// error that already names a stored body is returned unchanged.
    #[must_use]
    pub fn table_function_error(mut error: Error) -> Error {
        if error.name_stored_body("failed to parse CREATE TABLE FUNCTION statement") {
            error.details_mut().names_a_table_function = true;
        }
        error
    }

    /// The error for a cycle of stored bodies, or for bodies nested deeper than
    /// [`MAX_NESTING_DEPTH`](crate::service::stored_body::MAX_NESTING_DEPTH), which a statement
    /// reports ahead of its own name resolution.
    #[must_use]
    pub fn too_deeply_nested() -> Error {
        let mut error = invalid!(
            "{}",
            crate::service::stored_body::TOO_MANY_NESTED_STORED_BODIES
        );
        error.details_mut().names_its_stored_body = true;
        error
    }

    /// Whether the error's message already names the stored body it arose in.
    #[must_use]
    pub fn names_the_body(error: &Error) -> bool {
        error
            .0
            .details
            .as_ref()
            .is_some_and(|details| details.names_its_stored_body)
    }

    /// Whether a script statement reading the stored body the error names reports it without a
    /// position: always for a table function's body, and for a view's past its first line.
    #[must_use]
    pub fn unpositioned_in_script(error: &Error) -> bool {
        let (Some(position), Some(details)) = (error.0.position, &error.0.details) else {
            return false;
        };
        details.names_its_stored_body && (details.names_a_table_function || position.line > 1)
    }

    /// The error with a position in the stored body it names placed as a script reports it:
    /// counted on from `statement_start`, the start of the script statement that read it.
    #[must_use]
    pub fn positioned_in_script(mut error: Error, statement_start: Position) -> Error {
        if names_the_body(&error)
            && let Some(position) = &mut error.0.position
        {
            if position.line == 1 {
                position.column += statement_start.column - 1;
            }
            position.line += statement_start.line - 1;
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_code_points_tabs_and_line_breaks() {
        let src = "abc\nde\r\n\ngh\ti\t\tj\rk\u{b2}\tlmno\u{b2}pq\tr\n";
        assert_eq!(src.len(), 32);
        #[rustfmt::skip]
        let cases = [
            (0, 1, 1), (1, 1, 2), (2, 1, 3), (3, 1, 4), (4, 2, 1), (5, 2, 2), (6, 2, 3),
            (8, 3, 1), (9, 4, 1), (10, 4, 2), (11, 4, 3), (12, 4, 9), (13, 4, 10), (14, 4, 17),
            (15, 4, 25), (16, 4, 26), (17, 5, 1), (18, 5, 2), (19, 5, 2), (20, 5, 3), (21, 5, 9),
            (22, 5, 10), (23, 5, 11), (24, 5, 12), (25, 5, 13), (27, 5, 14), (28, 5, 15),
            (29, 5, 16), (30, 5, 17), (31, 5, 18), (32, 6, 1),
        ];
        for (offset, line, column) in cases {
            let position = Position { line, column };
            assert_eq!(
                Position::in_source(src, offset),
                position,
                "at byte {offset}"
            );
            if src.is_char_boundary(offset) {
                assert_eq!(position.byte_offset(src), Some(offset));
            }
        }
        for (src, offset, line, column) in [
            ("1\u{10330}:", 5, 1, 3),
            ("a\n\rb", 3, 3, 1),
            ("abc", 99, 1, 4),
        ] {
            assert_eq!(
                Position::in_source(src, offset),
                Position { line, column },
                "{src:?}"
            );
        }
    }

    #[test]
    fn positions_without_a_source_boundary_have_no_offset() {
        for (src, line, column) in [
            ("", 0, 1),
            ("", 1, 0),
            ("", 2, 1),
            ("é\t😀", 1, 3),
            ("é\t😀", 1, 8),
            ("é\t😀", 1, 11),
            ("x\r\ny", 2, 3),
            ("x\ry", 3, 1),
        ] {
            assert_eq!(Position { line, column }.byte_offset(src), None);
        }
    }

    #[test]
    fn with_source_only_fills_unlocated_analysis_errors() {
        let err = Error::in_source(ErrorKind::Parse, "SELECT 1", Span::new(7, 8), "boom".into());
        assert_eq!(err.clone().with_source("\n\n\nSELECT 1"), err);

        let filled = mismatch!(Span::new(7, 8), "boom").with_source("SELECT 1");
        assert_eq!(filled.position().map(|p| (p.line, p.column)), Some((1, 8)));
        assert_eq!(filled.clone().with_source("\n\n\nSELECT 1"), filled);

        let spanless = Error::analysis(AnalysisKind::TypeMismatch, "boom").with_source("SELECT 1");
        assert_eq!(spanless.position(), None);
        assert_eq!(spanless.caret_string("SELECT 1"), "boom");
    }

    /// What the caret rendering of `error` adds to its `Display` text.
    fn caret_lines(error: &Error, src: &str) -> String {
        error.caret_string(src).split_off(error.to_string().len())
    }

    #[test]
    fn caret_string_reproduces_upstream_caret_expectations() {
        let str1 = "abc\ndef\nghi";
        let accented = "SELECT \u{e9}\u{e9} %";
        #[rustfmt::skip]
        let cases = [
            (str1, 0, "abc\n^"), (str1, 2, "abc\n  ^"), (str1, 5, "def\n ^"),
            (str1, 7, "def\n   ^"), (str1, 10, "ghi\n  ^"), (str1, 11, "ghi\n   ^"),
            ("abc\ndef\tghi\njkl", 9, "def     ghi\n         ^"),
            ("1234567\txxx", 9, "1234567 xxx\n         ^"),
            ("12345678\txxx", 10, "12345678        xxx\n                 ^"),
            ("\t\txxx\tyyy", 3, "                xxx     yyy\n                 ^"),
            ("ab\rcd\ref", 3, "cd\n^"), ("ab\r\ncd\r\nef", 4, "cd\n^"),
            ("ab\n\rcd\n\ref", 3, "\n^"), ("ab\n\rcd\n\ref", 4, "cd\n^"),
            (accented, 12, "SELECT \u{e9}\u{e9} %\n          ^"),
            ("\u{e9}\tx", 3, "\u{e9}       x\n        ^"), ("SELECT 1", 0, "SELECT 1\n^"),
            ("", 0, "\n^"), ("SELECT 1 +", 0, "SELECT 1 +\n^"),
            ("SELECT 'é😀'", 0, "SELECT 'é😀'\n^"), ("SELECT '\\t'", 0, "SELECT '\\t'\n^"),
        ];
        for (src, offset, body) in cases {
            let error = Error::in_source(
                ErrorKind::Parse,
                src,
                Span::new(offset, offset + 1),
                "boom".into(),
            );
            let lines = caret_lines(&error, src);
            assert_eq!(lines, format!("\n{body}"), "{src:?} at byte {offset}");
        }
    }

    #[test]
    fn caret_rendering_bounds_public_positions_and_spans() {
        for (src, start, column, body) in [
            ("SELECT 1", 0, 0, "SELECT 1\n^"),
            ("SELECT 1", usize::MAX, u32::MAX, "SELECT 1\n        ^"),
            ("é\tx", 1, 0, "é       x\n^"),
            ("é\tx", 1, u32::MAX, "é       x\n         ^"),
            ("a\r\né", 2, 0, "\n^"),
            ("a\r\né", 4, u32::MAX, "é\n ^"),
            ("", usize::MAX, 0, "\n^"),
            ("", usize::MAX, u32::MAX, "\n^"),
        ] {
            let error = Error::in_source(ErrorKind::Lex, "", Span::new(0, 0), "boom".into())
                .with_location(
                    Some(Span::new(start, 0)),
                    Some(Position { line: 0, column }),
                );
            assert_eq!(error.to_string(), format!("boom at [0:{column}]"));
            assert_eq!(caret_lines(&error, src), format!("\n{body}"), "{src:?}");
        }
    }

    #[test]
    fn span_text_is_panic_free_where_indexing_is_not() {
        let sql = "SELECT 1 + 2";
        assert_eq!(Span::new(7, 12).text(sql), "1 + 2");
        assert_eq!(Span::new(0, 0).text(sql), "");
        assert_eq!(Span::new(7, 99).text(sql), "");
        assert_eq!(Span::new(99, 100).text(sql), "");
        assert_eq!(Span::new(5, 2).text(sql), "");
        let unicode = "SELECT '\u{e9}'";
        assert_eq!(Span::new(8, 9).text(unicode), "");
        assert_eq!(Span::new(8, 10).text(unicode), "\u{e9}");
    }
}
