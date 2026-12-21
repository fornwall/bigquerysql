use std::borrow::Cow;
use std::fmt;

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
    pub(crate) fn to_end_of<T: crate::ast::visit::NodeSpan>(self, other: &Option<T>) -> Span {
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

const TAB_WIDTH: u32 = 8;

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
        let bytes = src.as_bytes();
        let offset = byte_offset.min(bytes.len());
        let (line, line_start) = line_of(bytes, offset);
        let column = column_of(bytes, line_start, offset);
        Position { line, column }
    }

    /// The byte offset of this position in `src`, the inverse of
    /// [`in_source`](Self::in_source); `None` for a position outside `src` or inside the
    /// columns a tab spans.
    pub fn byte_offset(self, src: &str) -> Option<usize> {
        let bytes = src.as_bytes();
        let mut start = 0;
        for _ in 0..self.line.checked_sub(1)? {
            let end = line_end(bytes, start);
            start = end + 1;
            if *bytes.get(end)? == b'\r' && bytes.get(start) == Some(&b'\n') {
                start += 1;
            }
        }
        let end = line_end(bytes, start);
        let mut column = 1;
        for (offset, ch) in src[start..end].char_indices() {
            if column == self.column {
                return Some(start + offset);
            }
            if column > self.column {
                return None;
            }
            column = next_column(column, ch == '\t');
        }
        (column == self.column).then_some(end)
    }
}

/// `head`, then the line of `src` that `span` starts on, with tabs expanded, and a caret under
/// `column` of that line, each on a line of its own.
pub(crate) fn with_caret_line(mut head: String, column: u32, span: Span, src: &str) -> String {
    let bytes = src.as_bytes();
    let start = span.start.min(bytes.len());
    let (_, line_start) = line_of(bytes, start);
    let line = expand_tabs(&src[line_start..line_end(bytes, line_start)]);
    let column = (column as usize).clamp(1, line.chars().count() + 1);
    head.reserve(line.len() + column + 2);
    head.push('\n');
    head.push_str(&line);
    head.push('\n');
    head.extend(std::iter::repeat_n(' ', column - 1));
    head.push('^');
    head
}

fn line_of(bytes: &[u8], offset: usize) -> (u32, usize) {
    let mut line = 1;
    let mut line_start = 0;
    let mut i = 0;
    while i < offset {
        match bytes[i] {
            b'\n' => {
                i += 1;
                line += 1;
                line_start = i;
            }
            b'\r' => {
                i += 1;
                if i < offset && bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                line += 1;
                line_start = i;
            }
            _ => i += 1,
        }
    }
    (line, line_start)
}

fn column_of(bytes: &[u8], line_start: usize, offset: usize) -> u32 {
    let mut column = 1;
    let mut i = line_start;
    while i < offset {
        if bytes[i] == b'\t' {
            column = next_column(column, true);
            i += 1;
            continue;
        }
        let next = i + utf8_char_len(bytes[i]);
        if next > offset {
            break;
        }
        column = next_column(column, false);
        i = next;
    }
    column
}

fn line_end(bytes: &[u8], line_start: usize) -> usize {
    let mut i = line_start;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    i
}

fn expand_tabs(line: &str) -> Cow<'_, str> {
    if !line.contains('\t') {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut column = 1;
    for ch in line.chars() {
        if ch == '\t' {
            let next = next_column(column, true);
            for _ in column..next {
                out.push(' ');
            }
            column = next;
        } else {
            out.push(ch);
            column = next_column(column, false);
        }
    }
    Cow::Owned(out)
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

fn next_column(column: u32, tab: bool) -> u32 {
    if tab {
        column.div_ceil(TAB_WIDTH) * TAB_WIDTH + 1
    } else {
        column + 1
    }
}

fn utf8_char_len(first_byte: u8) -> usize {
    match first_byte {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

macro_rules! analysis_kinds {
    (
        $(#[$enum_meta:meta])*
        pub enum AnalysisKind {
            $($(#[$variant_meta:meta])* $variant:ident => $constructor:ident,)+
        }
    ) => {
        $(#[$enum_meta])*
        pub enum AnalysisKind {
            $($(#[$variant_meta])* $variant,)+
        }

        impl AnalysisKind {
            #[cfg(test)]
            const ALL: &'static [(AnalysisKind, &'static str)] =
                &[$((AnalysisKind::$variant, stringify!($constructor))),+];
        }

        // The constructors only forward to `analysis_of`, which stays out of line: inlined,
        // each of their hundreds of call sites copied the message conversion and the error
        // layout into the surrounding code.
        impl Error {
            $(
                #[cold]
                pub(crate) fn $constructor(span: Option<Span>, message: impl Into<String>) -> Error {
                    Error::analysis_of(AnalysisKind::$variant, span, message)
                }
            )+
        }
    };
}

analysis_kinds! {
    /// What an [`ErrorKind::Analysis`] error reports, for programs that react to errors
    /// without matching their messages.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AnalysisKind {
        /// The catalog has no table at the referenced path.
        TableNotFound => table_not_found,
        /// The catalog has no table-valued function at the referenced path.
        TableValuedFunctionNotFound => table_valued_function_not_found,
        /// The catalog has no model at the referenced path.
        ModelNotFound => model_not_found,
        /// The catalog has no connection at the referenced path.
        ConnectionNotFound => connection_not_found,
        /// An `EXTERNAL_QUERY` connection argument is missing or invalid.
        ExternalQueryConnection => external_query_connection,
        /// The catalog has no property graph at the referenced path.
        PropertyGraphNotFound => property_graph_not_found,
        /// A constraint statement names a table the catalog does not have.
        ConstraintTableNotFound => constraint_table_not_found,
        /// A catalog lookup failed; see [`Error::catalog_cause`].
        CatalogFailure => catalog_failure,
        /// A column, alias, field or other name does not resolve in scope.
        NameNotFound => name_not_found,
        /// A name resolves to more than one column or object.
        NameAmbiguous => name_ambiguous,
        /// A column is referenced outside `GROUP BY` and outside an aggregate.
        NotGroupedOrAggregated => not_grouped_or_aggregated,
        /// An aggregate or analytic function in a clause that forbids it.
        AggregateOrAnalyticNotAllowed => aggregate_or_analytic_not_allowed,
        /// A name declared twice where it must be unique.
        DuplicateName => duplicate_name,
        /// An expression has a type its context does not accept.
        TypeMismatch => type_mismatch,
        /// Values that must share a type have no common supertype.
        NoCommonSupertype => no_common_supertype,
        /// No signature of the called function accepts the argument types.
        NoMatchingSignature => no_matching_signature,
        /// A `CAST` between types that cannot be converted.
        InvalidCast => invalid_cast,
        /// A literal whose text is not a valid value of its type.
        InvalidLiteral => invalid_literal,
        /// A clause not allowed in its position or combination.
        InvalidClause => invalid_clause,
        /// A clause argument of the wrong form, such as a non-literal `LIMIT`.
        InvalidClauseArgument => invalid_clause_argument,
        /// Valid GoogleSQL syntax that BigQuery does not accept.
        FeatureNotEnabled => feature_not_enabled,
        /// A type name that neither the builtin types nor the catalog define.
        TypeNotFound => type_not_found,
        /// The input exceeds a nesting or size limit.
        ResourceExhausted => resource_exhausted,
        /// A named query parameter the analysis options do not declare.
        ParameterNotFound => parameter_not_found,
        /// A query parameter where parameters are not allowed.
        ParameterNotAllowed => parameter_not_allowed,
        /// A BigQuery-specific restriction on otherwise resolvable SQL.
        ProductRestriction => product_restriction,
        /// A column default value that does not fit its column.
        InvalidColumnDefault => invalid_column_default,
        /// An `OPTIONS` value that is invalid for its option, or for the statement it configures,
        /// which BigQuery reports as an invalid value rather than an invalid query.
        InvalidOptionValue => invalid_option_value,
        /// An error BigQuery reports when it runs the statement as a step of a script, rather
        /// than when it analyzes the statement.
        ScriptStepRestriction => script_step_restriction,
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
#[derive(Clone, PartialEq, Eq)]
pub struct Error(Box<Fields>);

// An error's contents. `Error` boxes them because every fallible call in the crate returns
// `Result<T, Error>`: held inline, they made each such result, and each `?` that moves one,
// 72 bytes wide.
#[derive(Clone, PartialEq, Eq)]
struct Fields {
    kind: ErrorKind,
    message: String,
    span: Option<Span>,
    position: Option<Position>,
    details: Option<Box<Details>>,
}

// Lists the fields as `Error`'s own rather than as a wrapped `Fields`.
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.0.kind)
            .field("message", &self.0.message)
            .field("span", &self.0.span)
            .field("position", &self.0.position)
            .field("details", &self.0.details)
            .finish()
    }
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
        self.write_sentence(f)?;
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
    #[must_use]
    pub fn analysis(kind: AnalysisKind, message: impl Into<String>) -> Error {
        Error::analysis_of(kind, None, message)
    }

    /// An error for valid SQL that a program cannot handle yet, described by `feature`.
    #[cold]
    #[inline(never)]
    #[must_use]
    pub fn unsupported(feature: impl Into<String>) -> Error {
        Error(Box::new(Fields {
            kind: ErrorKind::Unsupported,
            message: feature.into(),
            span: None,
            position: None,
            details: None,
        }))
    }

    /// The error with its location replaced, for example to remove a location that does not
    /// apply, or to place an error found in a fragment of a larger text into that text.
    #[must_use]
    pub fn with_location(mut self, span: Option<Span>, position: Option<Position>) -> Error {
        self.0.span = span;
        self.0.position = position;
        self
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

    pub(crate) fn write_sentence(&self, out: &mut impl fmt::Write) -> fmt::Result {
        if self.0.kind == ErrorKind::Unsupported {
            out.write_str("unsupported: ")?;
        }
        out.write_str(&self.0.message)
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

    /// This error as a read of the view it came from, as `written` names it. Its position
    /// stays in that view's query, and an error that already names a stored body keeps it.
    #[must_use]
    pub(crate) fn failing_to_parse_view(mut self, written: &str) -> Self {
        self.names_a_stored_body(&format!("failed to parse view '{written}'"));
        self
    }

    /// This error as a call of the persistent function it came from, which has no position.
    /// An error that already names a stored body keeps it and its position.
    #[must_use]
    pub(crate) fn failing_to_parse_function(mut self) -> Self {
        if self.names_a_stored_body("failed to parse CREATE [TEMP] FUNCTION statement") {
            self.0.span = None;
            self.0.position = None;
        }
        self
    }

    /// This error as a call of the table function it came from, at its position in the
    /// function's statement. An error that already names a stored body keeps it.
    #[must_use]
    pub(crate) fn failing_to_parse_table_function(mut self) -> Self {
        if self.names_a_stored_body("failed to parse CREATE TABLE FUNCTION statement") {
            self.details_mut().names_a_table_function = true;
        }
        self
    }

    /// Whether a script step reading the stored body this error names reports it without a
    /// position: a table function's always, and a view's past the first line of its body.
    pub(crate) fn unpositioned_in_script(&self) -> bool {
        let (Some(position), Some(details)) = (self.0.position, &self.0.details) else {
            return false;
        };
        details.names_its_stored_body && (details.names_a_table_function || position.line > 1)
    }

    /// A position in a stored body's text as a script reports it: counted on from the start of
    /// the statement at `start`.
    #[must_use]
    pub(crate) fn positioned_in_script_statement_at(mut self, start: Position) -> Self {
        if self.names_its_stored_body()
            && let Some(position) = &mut self.0.position
        {
            if position.line == 1 {
                position.column += start.column - 1;
            }
            position.line += start.line - 1;
        }
        self
    }

    /// This error of a body a script step reads, at `at` when it has no position of its own.
    #[must_use]
    pub(crate) fn in_a_script_step_at(mut self, at: Span) -> Self {
        if let ErrorKind::Analysis(kind) = &mut self.0.kind
            && *kind != AnalysisKind::CatalogFailure
        {
            *kind = AnalysisKind::ScriptStepRestriction;
            if self.0.position.is_none() && self.0.span.is_none() {
                self.0.span = Some(at);
            }
        }
        self
    }

    /// The error for a cycle of stored bodies, or a chain of them nested deeper than BigQuery
    /// allows, which a statement reports ahead of its own name resolution.
    pub(crate) fn too_many_nested_stored_bodies() -> Self {
        let mut error = Error::product_restriction(
            None,
            crate::service::message::TOO_MANY_NESTED_STORED_BODIES,
        );
        error.details_mut().names_its_stored_body = true;
        error
    }

    /// Whether this error's message already names the stored body it arose in.
    pub(crate) fn names_its_stored_body(&self) -> bool {
        self.0
            .details
            .as_ref()
            .is_some_and(|details| details.names_its_stored_body)
    }

    fn names_a_stored_body(&mut self, clause: &str) -> bool {
        if !matches!(self.0.kind, ErrorKind::Analysis(_)) || self.names_its_stored_body() {
            return false;
        }
        self.details_mut().names_its_stored_body = true;
        self.0.message.push_str("; ");
        self.0.message.push_str(clause);
        true
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn parse(src: &str, span: Span, message: impl Into<String>) -> Error {
        Self::parse_unprefixed(src, span, format!("Syntax error: {}", message.into()))
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn parse_unprefixed(src: &str, span: Span, message: impl Into<String>) -> Error {
        Error(Box::new(Fields {
            kind: ErrorKind::Parse,
            message: message.into(),
            span: Some(span),
            position: Some(Position::in_source(src, span.start)),
            details: None,
        }))
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn lex(src: &str, span: Span, message: impl Into<String>) -> Error {
        Error(Box::new(Fields {
            kind: ErrorKind::Lex,
            message: format!("Syntax error: {}", message.into()),
            span: Some(span),
            position: Some(Position::in_source(src, span.start)),
            details: None,
        }))
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn analysis_of(
        kind: AnalysisKind,
        span: Option<Span>,
        message: impl Into<String>,
    ) -> Error {
        Error(Box::new(Fields {
            kind: ErrorKind::Analysis(kind),
            message: message.into(),
            span,
            position: None,
            details: None,
        }))
    }

    #[must_use]
    pub(crate) fn naming_the_unresolved_object_path(self, path: &[&str]) -> Error {
        self.with_object_path(path.iter().copied())
    }

    #[must_use]
    pub(crate) fn naming_the_schema_mismatched_table(self, path: &[String]) -> Error {
        self.with_object_path(path.iter().map(String::as_str))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::ErrorExt as _;

    #[test]
    fn diagnostic_lines_without_tabs_remain_borrowed() {
        for line in ["", "SELECT 1 +", "SELECT 'é😀'", "SELECT '\\t'"] {
            assert!(matches!(expand_tabs(line), Cow::Borrowed(text) if text == line));
        }
        assert_eq!(expand_tabs("é\tx"), "é       x");
    }

    fn at(src: &str, offset: usize) -> (u32, u32) {
        let p = Position::in_source(src, offset);
        (p.line, p.column)
    }

    #[test]
    fn matches_upstream_line_and_column_table() {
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
            assert_eq!(at(src, offset), (line, column), "at byte offset {offset}");
            if src.is_char_boundary(offset) {
                assert_eq!(Position { line, column }.byte_offset(src), Some(offset));
            }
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
    fn columns_count_code_points_tabs_and_line_breaks() {
        let between = "select col BETWEEN NOT a AND b";
        assert_eq!(between.find("NOT"), Some(19));
        let quoted = "create table tbl(`\u{d4}` INT64, `\u{f4}` INT64);";
        assert_eq!(quoted.match_indices('`').nth(2).unwrap().0, 29);
        let astral = "select `1\u{10330}:`";
        assert_eq!("\u{10330}".len(), 4);
        let lines = "SELECT 1\nFROM t\nWHERE x %% 1";
        assert_eq!(lines.find("%%"), Some(24));
        let crlf = "SELECT 1\r\nFROM t\r\nWHERE x";

        #[rustfmt::skip]
        let cases = [
            (between, 19, 1, 20), (quoted, 29, 1, 29), (astral, 9, 1, 10), (astral, 13, 1, 11),
            (lines, 0, 1, 1), (lines, 9, 2, 1), (lines, 16, 3, 1), (lines, 24, 3, 9),
            (crlf, 10, 2, 1), (crlf, 18, 3, 1), (crlf, 24, 3, 7),
            ("a\rb", 2, 2, 1), ("a\n\rb", 3, 3, 1), ("SELECT 1 +", 10, 1, 11),
            ("SELECT 1\n", 9, 2, 1), ("", 0, 1, 1), ("abc", 99, 1, 4), ("\tx", 1, 1, 9),
            ("1234567\tx", 8, 1, 9), ("12345678\tx", 9, 1, 17),
        ];
        for (src, offset, line, column) in cases {
            assert_eq!(at(src, offset), (line, column), "{src:?} at byte {offset}");
        }
    }

    #[test]
    fn upstream_and_bigquery_renderings_place_the_position_on_opposite_sides() {
        for (err, upstream, bigquery) in [
            (
                Error::parse(
                    "select col BETWEEN NOT a AND b",
                    Span::new(19, 22),
                    "Expression in BETWEEN must be parenthesized",
                ),
                "ERROR: Syntax error: Expression in BETWEEN must be parenthesized [at 1:20]",
                "Syntax error: Expression in BETWEEN must be parenthesized at [1:20]",
            ),
            (
                Error::parse_unprefixed(
                    "select x IN UNNEST(select 1)",
                    Span::new(19, 25),
                    "The argument to UNNEST is …",
                ),
                "ERROR: The argument to UNNEST is … [at 1:20]",
                "The argument to UNNEST is … at [1:20]",
            ),
            (
                Error::lex("SELECT %", Span::new(7, 8), "Illegal input character \"%\""),
                "ERROR: Syntax error: Illegal input character \"%\" [at 1:8]",
                "Syntax error: Illegal input character \"%\" at [1:8]",
            ),
            (
                Error::name_not_found(Some(Span::new(7, 18)), "Unrecognized name: no_such_col")
                    .with_source("SELECT no_such_col FROM t"),
                "ERROR: Unrecognized name: no_such_col [at 1:8]",
                "Unrecognized name: no_such_col at [1:8]",
            ),
            (
                Error::unsupported("aggregation"),
                "ERROR: unsupported: aggregation",
                "unsupported: aggregation",
            ),
            (
                Error::resource_exhausted(
                    None,
                    "Out of stack space due to deeply nested query expression during query \
                     resolution",
                ),
                "ERROR: Out of stack space due to deeply nested query expression during query \
                 resolution",
                "Out of stack space due to deeply nested query expression during query resolution",
            ),
        ] {
            assert_eq!(err.upstream_string(), upstream, "{err:?}");
            assert_eq!(err.to_string(), bigquery, "{err:?}");
        }
    }

    #[test]
    fn analysis_errors_carry_their_kind() {
        let err = Error::table_not_found(Some(Span::new(14, 18)), "Table not found: ds.t");
        assert_eq!(err.kind(), ErrorKind::Analysis(AnalysisKind::TableNotFound));
        let located = err.clone().with_source("SELECT * FROM ds.t");
        assert_eq!(
            located.kind(),
            ErrorKind::Analysis(AnalysisKind::TableNotFound)
        );
        assert_eq!(
            located.upstream_string(),
            "ERROR: Table not found: ds.t [at 1:15]"
        );

        let stated = Error::catalog_failure(Some(Span::new(14, 18)), "Table not found: ds.t");
        assert_eq!(
            stated.kind(),
            ErrorKind::Analysis(AnalysisKind::CatalogFailure)
        );
        assert_eq!(stated.upstream_string(), err.upstream_string());
    }

    #[test]
    fn with_source_only_fills_unlocated_analysis_errors() {
        let err = Error::parse("SELECT 1", Span::new(7, 8), "boom");
        assert_eq!(err.clone().with_source("\n\n\nSELECT 1"), err);

        let filled = Error::type_mismatch(Some(Span::new(7, 8)), "boom").with_source("SELECT 1");
        assert_eq!(filled.position().map(|p| (p.line, p.column)), Some((1, 8)));
        assert_eq!(filled.clone().with_source("\n\n\nSELECT 1"), filled);

        let spanless = Error::type_mismatch(None, "boom").with_source("SELECT 1");
        assert_eq!(spanless.position(), None);
    }

    fn caret_body(src: &str, offset: usize) -> String {
        let err = Error::parse(src, Span::new(offset, offset + 1), "boom");
        let rendered = err.caret_string(src);
        let head = format!(
            "Syntax error: boom at [{}]\n",
            Position::in_source(src, offset)
        );
        rendered
            .strip_prefix(&head)
            .unwrap_or_else(|| panic!("{rendered:?} does not start with {head:?}"))
            .to_string()
    }

    #[test]
    fn caret_string_reproduces_upstream_caret_expectations() {
        let str1 = "abc\ndef\nghi";
        let accented = "SELECT \u{e9}\u{e9} %";
        assert_eq!(
            accented.len(),
            13,
            "two of those characters are two bytes each"
        );
        assert_eq!(accented.find('%'), Some(12));
        assert_eq!(Position::in_source("\u{e9}\tx", 3).column, 9);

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
        ];
        for (src, offset, body) in cases {
            assert_eq!(caret_body(src, offset), body, "{src:?} at byte {offset}");
        }
    }

    #[test]
    fn caret_string_edge_cases() {
        let eof = "SELECT 1 +";
        let err = Error::parse(eof, Span::new(eof.len(), eof.len()), "boom");
        assert_eq!(
            err.caret_string(eof),
            "Syntax error: boom at [1:11]\nSELECT 1 +\n          ^"
        );

        let empty = Error::parse("", Span::new(0, 0), "boom");
        assert_eq!(empty.caret_string(""), "Syntax error: boom at [1:1]\n\n^");

        let multi = "SELECT 1\nFROM t";
        let err = Error::parse(multi, Span::new(7, 12), "boom");
        assert_eq!(
            err.caret_string(multi),
            "Syntax error: boom at [1:8]\nSELECT 1\n       ^"
        );
        let elsewhere = Error::parse("SELECT 1 + 2", Span::new(11, 12), "boom");
        assert_eq!(
            elsewhere.caret_string("ab"),
            "Syntax error: boom at [1:12]\nab\n  ^"
        );

        assert_eq!(
            Error::unsupported("aggregation").caret_string("SELECT COUNT(*)"),
            "unsupported: aggregation"
        );
        assert_eq!(
            Error::resource_exhausted(None, "Out of stack").caret_string("SELECT 1"),
            "Out of stack"
        );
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
            let error = Error::lex("", Span::new(0, 0), "boom").with_location(
                Some(Span::new(start, 0)),
                Some(Position { line: 0, column }),
            );
            let expected = format!("Syntax error: boom at [0:{column}]\n{body}");
            assert_eq!(error.caret_string(src), expected, "{src:?}");
        }
    }

    #[test]
    fn the_caret_rendering_starts_with_the_display_rendering() {
        let bracket = "SELECT * FROM [t]";
        for (src, err) in [
            (
                "select col BETWEEN NOT a AND b",
                Error::parse(
                    "select col BETWEEN NOT a AND b",
                    Span::new(19, 22),
                    "Expression in BETWEEN must be parenthesized",
                ),
            ),
            (
                bracket,
                Error::parse(bracket, Span::new(14, 15), "Unexpected \"[\""),
            ),
        ] {
            let caret = err.caret_string(src);
            let (head, _) = caret.split_once('\n').unwrap();
            assert_eq!(head, err.to_string());
            assert!(head.contains(err.message()), "{head}");
        }
    }

    #[test]
    fn kind_discriminates_the_stage() {
        for (err, kind) in [
            (Error::lex("%", Span::new(0, 1), "boom"), ErrorKind::Lex),
            (Error::parse("x", Span::new(0, 1), "boom"), ErrorKind::Parse),
            (
                Error::parse_unprefixed("x", Span::new(0, 1), "boom"),
                ErrorKind::Parse,
            ),
            (
                Error::type_mismatch(None, "boom"),
                ErrorKind::Analysis(AnalysisKind::TypeMismatch),
            ),
            (Error::unsupported("aggregation"), ErrorKind::Unsupported),
        ] {
            assert_eq!(err.kind(), kind, "{err:?}");
        }
        assert_eq!(Error::unsupported("aggregation").position(), None);
    }

    #[test]
    fn the_message_is_bigquerys_without_the_position() {
        let err = Error::parse("x", Span::new(0, 1), "Unexpected end of statement");
        assert_eq!(err.message(), "Syntax error: Unexpected end of statement");
        assert_eq!(
            err.upstream_string(),
            format!("ERROR: {} [at 1:1]", err.message())
        );

        let bare = Error::parse_unprefixed("x", Span::new(0, 1), "The argument to UNNEST is …");
        assert_eq!(bare.message(), "The argument to UNNEST is …");

        let analysis = Error::name_not_found(None, "Unrecognized name: x");
        assert_eq!(analysis.message(), "Unrecognized name: x");

        assert_eq!(Error::unsupported("aggregation").message(), "aggregation");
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

#[cfg(test)]
mod end_to_end {
    use super::AnalysisKind;
    use crate::{
        Catalog, Column, SimpleCatalog, SimpleTable, Type, analyze,
        catalog::{CatalogError, Table},
    };
    use std::sync::Arc;

    struct KindCatalog(SimpleCatalog);

    impl Catalog for KindCatalog {
        fn evaluate_request_option(
            &self,
            option: &crate::resolved::ResolvedOption,
        ) -> Result<Option<crate::resolved::Value>, CatalogError> {
            Ok(match &option.value {
                crate::resolved::Expr::Literal { value, .. } => Some(value.clone()),
                _ => None,
            })
        }

        fn find_table_valued_function(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn crate::catalog::TableValuedFunction>, CatalogError> {
            self.0.find_table_valued_function(path)
        }

        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            if path == ["unavailable"] {
                return Err(CatalogError::Failed("Table not found: unavailable".into()));
            }
            self.0.find_table(path)
        }
    }

    fn kind_catalog() -> KindCatalog {
        use crate::catalog::{
            SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
            TableValuedFunctionResult, TableValuedFunctionSignature,
        };

        KindCatalog(
            SimpleCatalog::new()
                .with_table(SimpleTable::new(
                    "t",
                    vec![
                        Column::new("a", Type::Int64),
                        Column::new("b", Type::String),
                    ],
                ))
                .with_table(SimpleTable::new("u", vec![Column::new("a", Type::Int64)]))
                .with_table_valued_function(SimpleTableValuedFunction::new(
                    ["takes_a_model"],
                    vec![TableValuedFunctionSignature {
                        arguments: vec![TableValuedFunctionArgument::any_model()],
                        result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                            "out",
                            Type::Int64,
                        )]),
                    }],
                    TableValuedFunctionOutput::Fixed(vec![Column::new("out", Type::Int64)]),
                ))
                .with_table_valued_function(SimpleTableValuedFunction::new(
                    ["takes_a_connection"],
                    vec![TableValuedFunctionSignature {
                        arguments: vec![TableValuedFunctionArgument::any_connection()],
                        result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                            "out",
                            Type::Int64,
                        )]),
                    }],
                    TableValuedFunctionOutput::Fixed(vec![Column::new("out", Type::Int64)]),
                )),
        )
    }

    type Reach = (String, &'static str);

    fn snake_case(camel: &str) -> String {
        let mut out = String::new();
        for (i, c) in camel.char_indices() {
            if c.is_ascii_uppercase() && i != 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        }
        out
    }

    fn reach(kind: AnalysisKind) -> Reach {
        match kind {
            AnalysisKind::TableNotFound => (
                "SELECT 1 FROM no_such_table".to_string(),
                "Table not found: no_such_table",
            ),
            AnalysisKind::TableValuedFunctionNotFound => (
                "SELECT out FROM no_such_tvf(1)".to_string(),
                "Table-valued function not found: no_such_tvf",
            ),
            AnalysisKind::ModelNotFound => (
                "SELECT out FROM takes_a_model(MODEL no_such_model)".to_string(),
                "Model not found: no_such_model",
            ),
            AnalysisKind::ConnectionNotFound => (
                "SELECT out FROM takes_a_connection(CONNECTION no_such_connection)".to_string(),
                "Connection not found: no_such_connection",
            ),
            AnalysisKind::ExternalQueryConnection => (
                "SELECT * FROM EXTERNAL_QUERY('', 'SELECT 1')".to_string(),
                "Connection name cannot be missing or empty.",
            ),
            AnalysisKind::PropertyGraphNotFound => (
                "GRAPH no_such_graph RETURN 1 AS x".to_string(),
                "Not found: Property graph no_such_graph",
            ),
            AnalysisKind::ConstraintTableNotFound => (
                "ALTER VIEW t DROP PRIMARY KEY".to_string(),
                "Table not found: t",
            ),
            AnalysisKind::CatalogFailure => (
                "SELECT 1 FROM unavailable".to_string(),
                "Table not found: unavailable",
            ),
            AnalysisKind::NameNotFound => {
                ("SELECT nope FROM t".to_string(), "Unrecognized name: nope")
            }
            AnalysisKind::NameAmbiguous => (
                "SELECT a FROM t AS x, u AS y".to_string(),
                "Column name a is ambiguous",
            ),
            AnalysisKind::DuplicateName => (
                "SELECT 1 FROM t, t".to_string(),
                "Duplicate table alias t in the same FROM clause",
            ),
            AnalysisKind::NotGroupedOrAggregated => (
                "SELECT a FROM t GROUP BY b".to_string(),
                "SELECT list expression references column a which is neither grouped nor \
                 aggregated",
            ),
            AnalysisKind::AggregateOrAnalyticNotAllowed => (
                "SELECT 1 FROM t WHERE COUNT(a) > 0".to_string(),
                "Aggregate function COUNT not allowed in WHERE clause",
            ),
            AnalysisKind::TypeMismatch => (
                "SELECT 1 FROM t WHERE a".to_string(),
                "WHERE clause should return type BOOL, but returns INT64",
            ),
            AnalysisKind::NoCommonSupertype => (
                "SELECT [1, 'x']".to_string(),
                "Array elements of types {INT64, STRING} do not have a common supertype",
            ),
            AnalysisKind::NoMatchingSignature => (
                "SELECT CONCAT('a', b'b')".to_string(),
                "No matching signature for function CONCAT\n  \
                 Argument types: STRING, BYTES\n  \
                 Signature: CONCAT(STRING, [STRING, ...])\n    \
                 Argument 2: Unable to coerce type BYTES to expected type STRING\n  \
                 Signature: CONCAT(BYTES, [BYTES, ...])\n    \
                 Argument 1: Unable to coerce type STRING to expected type BYTES",
            ),
            AnalysisKind::InvalidCast => (
                "SELECT CAST([1] AS INT64)".to_string(),
                "Invalid cast from ARRAY<INT64> to INT64",
            ),
            AnalysisKind::InvalidLiteral => (
                "SELECT 99999999999999999999".to_string(),
                "Invalid integer literal: 99999999999999999999",
            ),
            AnalysisKind::InvalidClause => {
                ("SELECT *".to_string(), "SELECT * must have a FROM clause")
            }
            AnalysisKind::InvalidClauseArgument => (
                "SELECT 1 LIMIT 1+1".to_string(),
                "LIMIT expects an integer literal or parameter",
            ),
            AnalysisKind::ParameterNotFound => {
                ("SELECT @p".to_string(), "Query parameter 'p' not found")
            }
            AnalysisKind::ParameterNotAllowed => (
                "SELECT ?".to_string(),
                "Positional parameters are not supported",
            ),
            AnalysisKind::FeatureNotEnabled => (
                "SELECT 1::INT64".to_string(),
                "CAST operators are not supported",
            ),
            AnalysisKind::TypeNotFound => (
                "SELECT CAST(1 AS DOUBLE)".to_string(),
                "Type not found: DOUBLE",
            ),
            AnalysisKind::ResourceExhausted => (
                format!("SELECT {}", vec!["1"; 200].join(" + ")),
                "Out of stack space due to deeply nested query expression during query resolution",
            ),
            AnalysisKind::InvalidOptionValue => (
                "CREATE TABLE d.t OPTIONS(kms_key_name='bad') AS SELECT 1 x".to_owned(),
                "KMS key should be in the following format: projects/[project]/locations/[location]/keyRings/[ring]/cryptoKeys/[key], projects/[project]/locations/[location]/keyRings/[ring]/cryptoKeys/[key]/cryptoKeyVersions/[version]",
            ),
            AnalysisKind::InvalidColumnDefault => (
                "CREATE TABLE d.t (x STRING(2) DEFAULT 'abc')".to_owned(),
                "Field x: STRING(2) has maximum length 2 but got a value with length 3",
            ),
            AnalysisKind::ProductRestriction => (
                "CREATE TABLE d.t (a INT64) OPTIONS(description='x', description='y')".to_string(),
                "'description' is specified more than once in table OPTIONS",
            ),
            AnalysisKind::ScriptStepRestriction => (
                "CREATE TEMP FUNCTION f() RETURNS INT64 LANGUAGE r AS 'x'".to_string(),
                "Only 'js' or 'python' is supported as the 'language' for CREATE [TEMP] FUNCTION.",
            ),
        }
    }

    #[test]
    fn every_analysis_kind_is_reachable_from_the_analyzer() {
        let catalog = kind_catalog();

        for &(kind, constructor) in AnalysisKind::ALL {
            assert_eq!(
                constructor,
                snake_case(&format!("{kind:?}")),
                "Error::{constructor} is not the snake-cased spelling of AnalysisKind::{kind:?}"
            );

            let (sql, message) = reach(kind);
            let result = if kind == AnalysisKind::InvalidOptionValue {
                let statement = crate::parse(&sql).unwrap();
                crate::service::analyze_request(
                    &statement,
                    &sql,
                    &catalog,
                    &crate::AnalyzeOptions::default(),
                )
            } else {
                analyze(&sql, &catalog)
            };
            let err = result.expect_err(&format!("{sql:?} should not analyze"));
            assert_eq!(
                err.kind(),
                crate::ErrorKind::Analysis(kind),
                "{sql:?} raised the wrong kind"
            );
            assert_eq!(err.message(), message, "{sql:?} raised the wrong message");
        }
    }
}
