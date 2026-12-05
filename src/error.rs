use std::borrow::Cow;
use std::fmt;
use std::io::Write;

/// A half-open byte range in the original SQL source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    /// Inclusive byte offset.
    pub start: usize,
    /// Exclusive byte offset.
    pub end: usize,
}

impl Span {
    /// Constructs a range without validating bounds or UTF-8 boundaries.
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    /// Returns the smallest range covering both spans.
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

    /// Returns the source slice, or an empty string for invalid bounds or UTF-8 boundaries.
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

/// A one-based line and character column in SQL source, with tabs expanded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

impl Position {
    /// Computes a position, counting Unicode characters and expanding tabs to eight-column stops.
    pub fn in_source(src: &str, byte_offset: usize) -> Position {
        let bytes = src.as_bytes();
        let offset = byte_offset.min(bytes.len());
        let (line, line_start) = line_of(bytes, offset);
        let column = column_of(bytes, line_start, offset);
        Position { line, column }
    }

    /// Finds this position's UTF-8 boundary, or `None` outside the source or inside a tab.
    /// A line starts after the complete CRLF pair when that is its preceding line break.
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

pub(crate) fn caret_render(message: &str, position: Position, span: Span, src: &str) -> String {
    String::from_utf8(caret_render_bytes(
        b"",
        message.as_bytes(),
        position,
        span,
        src,
    ))
    .expect("UTF-8 inputs produce a UTF-8 rendering")
}

fn caret_render_bytes(
    prefix: &[u8],
    message: &[u8],
    position: Position,
    span: Span,
    src: &str,
) -> Vec<u8> {
    let bytes = src.as_bytes();
    let start = span.start.min(bytes.len());
    let (_, line_start) = line_of(bytes, start);
    let line = expand_tabs(&src[line_start..line_end(bytes, line_start)]);
    let column = (position.column as usize).clamp(1, line.chars().count() + 1);
    let mut rendered = Vec::with_capacity(prefix.len() + message.len() + line.len() + column + 32);
    rendered.extend_from_slice(prefix);
    rendered.extend_from_slice(message);
    writeln!(rendered, " [at {position}]").expect("writing to a Vec cannot fail");
    rendered.extend_from_slice(line.as_bytes());
    rendered.push(b'\n');
    rendered.resize(rendered.len() + column - 1, b' ');
    rendered.push(b'^');
    rendered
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
            $($variant:ident => $constructor:ident,)+
        }
    ) => {
        $(#[$enum_meta])*
        pub enum AnalysisKind {
            $($variant,)+
        }

        impl AnalysisKind {
            #[cfg(test)]
            const ALL: &'static [(AnalysisKind, &'static str)] =
                &[$((AnalysisKind::$variant, stringify!($constructor))),+];
        }

        impl Error {
            $(
                pub(crate) fn $constructor(span: Option<Span>, message: impl Into<String>) -> Error {
                    Error::analysis_of(AnalysisKind::$variant, span, message)
                }
            )+
        }
    };
}

analysis_kinds! {
    /// A structured semantic error category, independent of diagnostic wording.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AnalysisKind {
        TableNotFound => table_not_found,
        TableValuedFunctionNotFound => table_valued_function_not_found,
        ModelNotFound => model_not_found,
        ConnectionNotFound => connection_not_found,
        ExternalQueryConnection => external_query_connection,
        PropertyGraphNotFound => property_graph_not_found,
        ConstraintTableNotFound => constraint_table_not_found,
        CatalogFailure => catalog_failure,
        NameNotFound => name_not_found,
        NameAmbiguous => name_ambiguous,
        NotGroupedOrAggregated => not_grouped_or_aggregated,
        AggregateOrAnalyticNotAllowed => aggregate_or_analytic_not_allowed,
        DuplicateName => duplicate_name,
        TypeMismatch => type_mismatch,
        NoCommonSupertype => no_common_supertype,
        NoMatchingSignature => no_matching_signature,
        InvalidCast => invalid_cast,
        InvalidLiteral => invalid_literal,
        InvalidClause => invalid_clause,
        InvalidClauseArgument => invalid_clause_argument,
        FeatureNotEnabled => feature_not_enabled,
        TypeNotFound => type_not_found,
        ResourceExhausted => resource_exhausted,
        ParameterNotFound => parameter_not_found,
        ParameterNotAllowed => parameter_not_allowed,
        ProductRestriction => product_restriction,
        InvalidColumnDefault => invalid_column_default,
        InvalidOptionValue => invalid_option_value,
        ScriptStepRestriction => script_step_restriction,
    }
}

/// The frontend stage or unsupported-feature category of an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    Lex,
    Parse,
    Analysis,
    Unsupported,
}

/// Optional metadata retained by an analysis diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AnalysisContext {
    pub object_path: Option<Box<[Box<str>]>>,
    pub catalog_failure: Option<crate::catalog::CatalogFailure>,
    pub names_its_stored_body: bool,
    pub names_a_table_function: bool,
}

/// A lexical, syntactic, semantic, or unsupported-feature diagnostic.
///
/// `Unsupported` identifies a frontend implementation gap, not invalid GoogleSQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Lex {
        span: Span,
        position: Position,
        message: String,
    },
    Parse {
        span: Span,
        position: Position,
        message: String,
        raw_message: Option<Vec<u8>>,
        prefixed: bool,
    },
    Analysis {
        span: Option<Span>,
        position: Option<Position>,
        message: String,
        kind: AnalysisKind,
        context: Option<Box<AnalysisContext>>,
    },
    Unsupported {
        feature: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Lex { span, message, .. } => write!(f, "lex error at {span}: {message}"),
            Error::Parse { span, message, .. } => write!(f, "parse error at {span}: {message}"),
            Error::Analysis {
                span: Some(s),
                message,
                ..
            } => {
                write!(f, "analysis error at {s}: {message}")
            }
            Error::Analysis {
                span: None,
                message,
                ..
            } => write!(f, "analysis error: {message}"),
            Error::Unsupported { feature } => write!(f, "unsupported: {feature}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.catalog_cause().map(|failure| failure as _)
    }
}

/// The result type returned by parsing, analysis, and validation entry points.
pub type Result<T> = std::result::Result<T, Error>;

pub(crate) const fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn lossy_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

impl Error {
    /// Preserves a catalog failure and its caller-owned cause in an analysis diagnostic.
    pub fn from_catalog_failure(
        span: Option<Span>,
        failure: crate::catalog::CatalogFailure,
    ) -> Self {
        Self::Analysis {
            span,
            position: None,
            message: failure.message().to_owned(),
            kind: AnalysisKind::CatalogFailure,
            context: Some(Box::new(AnalysisContext {
                object_path: None,
                catalog_failure: Some(failure),
                names_its_stored_body: false,
                names_a_table_function: false,
            })),
        }
    }

    /// This refusal as a read of the view it came from, as `written` names it. Its position
    /// stays in that view's query, and a body it reached keeps the naming.
    #[must_use]
    pub fn failing_to_parse_view(mut self, written: &str) -> Self {
        self.names_a_stored_body(&format!("failed to parse view '{written}'"));
        self
    }

    /// This refusal as a call of the persistent function it came from, which answers no position.
    /// A body it reached keeps the naming and its position.
    #[must_use]
    pub fn failing_to_parse_function(mut self) -> Self {
        if self.names_a_stored_body("failed to parse CREATE [TEMP] FUNCTION statement")
            && let Self::Analysis { span, position, .. } = &mut self
        {
            *span = None;
            *position = None;
        }
        self
    }

    /// This refusal as a call of the table function it came from, at its position in the function's
    /// statement. A body it reached keeps the naming.
    #[must_use]
    pub fn failing_to_parse_table_function(mut self) -> Self {
        if self.names_a_stored_body("failed to parse CREATE TABLE FUNCTION statement")
            && let Self::Analysis {
                context: Some(context),
                ..
            } = &mut self
        {
            context.names_a_table_function = true;
        }
        self
    }

    /// This refusal with its position replaced, for a stored body whose reported text differs from
    /// the statement it was analyzed in.
    #[must_use]
    pub fn repositioned(mut self, place: impl FnOnce(Position) -> Position) -> Self {
        if let Self::Analysis {
            position: Some(position),
            ..
        } = &mut self
        {
            *position = place(*position);
        }
        self
    }

    /// Whether a script step reading the stored body this refusal names answers it at no position
    /// at all: a table function's always, and a view's past the first line of its body.
    #[must_use]
    pub fn answers_unpositioned_in_a_script(&self) -> bool {
        let Self::Analysis {
            position: Some(position),
            context: Some(context),
            ..
        } = self
        else {
            return false;
        };
        context.names_its_stored_body && (context.names_a_table_function || position.line > 1)
    }

    /// A position in a stored body's text, as a script answers it: counted on from the start of
    /// the statement at `start`.
    #[must_use]
    pub fn read_by_a_script_statement_at(mut self, start: Position) -> Self {
        if self.names_its_stored_body()
            && let Self::Analysis {
                position: Some(position),
                ..
            } = &mut self
        {
            if position.line == 1 {
                position.column += start.column - 1;
            }
            position.line += start.line - 1;
        }
        self
    }

    /// This refusal of a body a script step reads, at `at` when it answers no position of its own.
    #[must_use]
    pub(crate) fn in_a_script_step_at(mut self, at: Span) -> Self {
        if let Self::Analysis {
            span,
            position,
            kind,
            ..
        } = &mut self
            && *kind != AnalysisKind::CatalogFailure
        {
            *kind = AnalysisKind::ScriptStepRestriction;
            if position.is_none() && span.is_none() {
                *span = Some(at);
            }
        }
        self
    }

    /// The refusal of a cycle or of a chain of stored bodies past the service's depth, which
    /// answers ahead of the reading statement's own names.
    #[must_use]
    pub fn too_many_nested_stored_bodies() -> Self {
        Self::Analysis {
            span: None,
            position: None,
            message: crate::service::TOO_MANY_NESTED_STORED_BODIES.to_owned(),
            kind: AnalysisKind::ProductRestriction,
            context: Some(Box::new(AnalysisContext {
                names_its_stored_body: true,
                ..AnalysisContext::default()
            })),
        }
    }

    /// Whether this refusal already names the stored body that gave it.
    #[must_use]
    pub fn names_its_stored_body(&self) -> bool {
        matches!(
            self,
            Self::Analysis { context: Some(context), .. } if context.names_its_stored_body
        )
    }

    fn names_a_stored_body(&mut self, clause: &str) -> bool {
        let Self::Analysis {
            message, context, ..
        } = self
        else {
            return false;
        };
        let context = context.get_or_insert_default();
        if context.names_its_stored_body {
            return false;
        }
        context.names_its_stored_body = true;
        message.push_str("; ");
        message.push_str(clause);
        true
    }

    /// Returns the retained catalog failure independently of diagnostic wording and positioning.
    pub fn catalog_cause(&self) -> Option<&crate::catalog::CatalogFailure> {
        match self {
            Self::Analysis { context, .. } => context.as_ref()?.catalog_failure.as_ref(),
            _ => None,
        }
    }

    /// Returns the broad diagnostic category without interpreting its text.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::Lex { .. } => ErrorKind::Lex,
            Error::Parse { .. } => ErrorKind::Parse,
            Error::Analysis { .. } => ErrorKind::Analysis,
            Error::Unsupported { .. } => ErrorKind::Unsupported,
        }
    }

    /// Reports whether the error identifies an unsupported frontend feature.
    #[must_use]
    pub fn is_unsupported(&self) -> bool {
        matches!(self, Error::Unsupported { .. })
    }

    /// Returns diagnostic text without a category prefix or source position.
    #[must_use]
    pub fn message(&self) -> &str {
        self.labelled_message().1
    }

    /// Renders the diagnostic with its category prefix but without a source position.
    #[must_use]
    pub fn sentence(&self) -> String {
        lossy_string(self.rendered(b"", format_args!("")))
    }

    /// Returns the original message bytes, preserving non-UTF-8 parse diagnostics.
    #[must_use]
    pub fn message_bytes(&self) -> &[u8] {
        match self {
            Error::Parse {
                raw_message: Some(message),
                ..
            } => message,
            _ => self.message().as_bytes(),
        }
    }

    /// Returns the source byte range when the diagnostic has one.
    pub fn span(&self) -> Option<Span> {
        match self {
            Error::Lex { span, .. } | Error::Parse { span, .. } => Some(*span),
            Error::Analysis { span, .. } => *span,
            Error::Unsupported { .. } => None,
        }
    }

    /// Returns the source position when the diagnostic has one.
    pub fn position(&self) -> Option<Position> {
        match self {
            Error::Lex { position, .. } | Error::Parse { position, .. } => Some(*position),
            Error::Analysis { position, .. } => *position,
            Error::Unsupported { .. } => None,
        }
    }

    /// Returns the semantic error category for analysis errors only.
    pub fn analysis_kind(&self) -> Option<AnalysisKind> {
        match self {
            Error::Analysis { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    #[must_use]
    pub fn unresolved_table_path(&self) -> Option<&[Box<str>]> {
        self.object_path_named_by(&[AnalysisKind::TableNotFound, AnalysisKind::CatalogFailure])
    }

    #[must_use]
    pub fn constraint_table_path(&self) -> Option<&[Box<str>]> {
        self.object_path_named_by(&[AnalysisKind::ConstraintTableNotFound])
    }

    #[must_use]
    pub fn unresolved_property_graph_path(&self) -> Option<&[Box<str>]> {
        self.object_path_named_by(&[AnalysisKind::PropertyGraphNotFound])
    }

    #[must_use]
    pub fn schema_mismatch_table_path(&self) -> Option<&[Box<str>]> {
        self.object_path_named_by(&[AnalysisKind::ProductRestriction])
    }

    fn object_path_named_by(&self, kinds: &[AnalysisKind]) -> Option<&[Box<str>]> {
        match self {
            Error::Analysis { kind, context, .. } if kinds.contains(kind) => {
                context.as_ref()?.object_path.as_deref()
            }
            _ => None,
        }
    }

    fn labelled_message(&self) -> (&'static str, &str) {
        match self {
            Error::Lex { message, .. } => ("Syntax error: ", message),
            Error::Parse {
                message,
                prefixed: true,
                ..
            } => ("Syntax error: ", message),
            Error::Parse {
                message,
                prefixed: false,
                ..
            } => ("", message),
            Error::Analysis { message, .. } => ("", message),
            Error::Unsupported { feature } => ("unsupported: ", feature),
        }
    }

    fn message_prefix(&self) -> &'static str {
        self.labelled_message().0
    }

    fn rendered(&self, lead: &[u8], suffix: fmt::Arguments<'_>) -> Vec<u8> {
        let prefix = self.message_prefix();
        let mut rendered = Vec::with_capacity(
            lead.len()
                + prefix.len()
                + self.message_bytes().len()
                + suffix.as_str().map_or(32, str::len),
        );
        rendered.extend_from_slice(lead);
        rendered.extend_from_slice(prefix.as_bytes());
        rendered.extend_from_slice(self.message_bytes());
        rendered
            .write_fmt(suffix)
            .expect("writing to a Vec cannot fail");
        rendered
    }

    /// Renders an upstream-style diagnostic with an `ERROR:` prefix and optional position.
    pub fn upstream_string(&self) -> String {
        lossy_string(self.upstream_bytes())
    }

    /// Renders an upstream-style diagnostic while preserving original message bytes.
    #[must_use]
    pub fn upstream_bytes(&self) -> Vec<u8> {
        match self.position() {
            Some(position) => self.rendered(b"ERROR: ", format_args!(" [at {position}]")),
            None => self.rendered(b"ERROR: ", format_args!("")),
        }
    }

    /// Renders a BigQuery-style diagnostic with an optional `at [line:column]` suffix.
    pub fn bigquery_string(&self) -> String {
        lossy_string(self.bigquery_bytes())
    }

    /// Renders a BigQuery-style diagnostic while preserving original message bytes.
    #[must_use]
    pub fn bigquery_bytes(&self) -> Vec<u8> {
        let mut rendered = match self.position() {
            Some(position) => self.rendered(b"", format_args!(" at [{position}]")),
            None => self.rendered(b"", format_args!("")),
        };
        rendered.extend_from_slice(crate::product::syntax_error_hint(self).as_bytes());
        rendered
    }

    /// Renders a source line and caret when positioned; `src` must be the original SQL.
    #[must_use]
    pub fn caret_string(&self, src: &str) -> String {
        lossy_string(self.caret_bytes(src))
    }

    /// Renders a source caret while preserving message bytes; `src` must be the original SQL.
    #[must_use]
    pub fn caret_bytes(&self, src: &str) -> Vec<u8> {
        let prefix = self.message_prefix();
        let (Some(position), Some(span)) = (self.position(), self.span()) else {
            return self.rendered(b"", format_args!(""));
        };
        caret_render_bytes(prefix.as_bytes(), self.message_bytes(), position, span, src)
    }

    pub(crate) fn parse(src: &str, span: Span, message: impl Into<String>) -> Error {
        Error::Parse {
            span,
            position: Position::in_source(src, span.start),
            message: message.into(),
            raw_message: None,
            prefixed: true,
        }
    }

    pub(crate) fn parse_bytes(src: &str, span: Span, message: Vec<u8>) -> Error {
        match String::from_utf8(message) {
            Ok(message) => Self::parse(src, span, message),
            Err(error) => {
                let message = error.into_bytes();
                Error::Parse {
                    span,
                    position: Position::in_source(src, span.start),
                    message: String::from_utf8_lossy(&message).into_owned(),
                    raw_message: Some(message),
                    prefixed: true,
                }
            }
        }
    }

    pub(crate) fn parse_unprefixed(src: &str, span: Span, message: impl Into<String>) -> Error {
        Error::Parse {
            span,
            position: Position::in_source(src, span.start),
            message: message.into(),
            raw_message: None,
            prefixed: false,
        }
    }

    pub(crate) fn lex(src: &str, span: Span, message: impl Into<String>) -> Error {
        Error::Lex {
            span,
            position: Position::in_source(src, span.start),
            message: message.into(),
        }
    }

    pub(crate) fn analysis_of(
        kind: AnalysisKind,
        span: Option<Span>,
        message: impl Into<String>,
    ) -> Error {
        Error::Analysis {
            span,
            position: None,
            message: message.into(),
            kind,
            context: None,
        }
    }

    #[must_use]
    pub(crate) fn naming_the_unresolved_object_path(self, path: &[&str]) -> Error {
        self.naming_the_object_path(path.iter().map(|segment| (*segment).into()))
    }

    #[must_use]
    pub(crate) fn naming_the_schema_mismatched_table(self, path: &[String]) -> Error {
        self.naming_the_object_path(path.iter().map(|segment| segment.as_str().into()))
    }

    #[must_use]
    fn naming_the_object_path(mut self, path: impl Iterator<Item = Box<str>>) -> Error {
        let Error::Analysis { kind, context, .. } = &mut self else {
            panic!("only analysis errors carry object paths")
        };
        assert!(
            matches!(
                kind,
                AnalysisKind::TableNotFound
                    | AnalysisKind::PropertyGraphNotFound
                    | AnalysisKind::ConstraintTableNotFound
                    | AnalysisKind::CatalogFailure
                    | AnalysisKind::ProductRestriction
            ),
            "this analysis error kind does not support an object path"
        );
        context.get_or_insert_default().object_path = Some(path.collect());
        self
    }

    pub(crate) fn unsupported(feature: impl Into<String>) -> Error {
        Error::Unsupported {
            feature: feature.into(),
        }
    }

    pub(crate) fn with_source(mut self, src: &str) -> Error {
        if let Error::Analysis {
            span: Some(span),
            position: position @ None,
            ..
        } = &mut self
        {
            *position = Some(Position::in_source(src, span.start));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_diagnostic_conversion_reuses_the_rendered_buffer() {
        let bytes = "Syntax error: é".as_bytes().to_vec();
        let original = bytes.as_ptr();
        let rendered = lossy_string(bytes);
        assert_eq!(rendered.as_ptr(), original);
    }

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
            assert_eq!(err.bigquery_string(), bigquery, "{err:?}");
        }
    }

    #[test]
    fn display_names_the_stage_and_the_byte_span() {
        for (err, display) in [
            (
                Error::parse(
                    "select col BETWEEN NOT a AND b",
                    Span::new(19, 22),
                    "Expression in BETWEEN must be parenthesized",
                ),
                "parse error at [19-22]: Expression in BETWEEN must be parenthesized",
            ),
            (
                Error::parse_unprefixed(
                    "select x IN UNNEST(select 1)",
                    Span::new(19, 25),
                    "The argument to UNNEST is …",
                ),
                "parse error at [19-25]: The argument to UNNEST is …",
            ),
        ] {
            assert!(matches!(err, Error::Parse { .. }), "{err:?}");
            assert_eq!(err.to_string(), display);
        }
    }

    #[test]
    fn analysis_errors_carry_their_kind() {
        let err = Error::table_not_found(Some(Span::new(14, 18)), "Table not found: ds.t");
        assert_eq!(err.analysis_kind(), Some(AnalysisKind::TableNotFound));
        let located = err.clone().with_source("SELECT * FROM ds.t");
        assert_eq!(located.analysis_kind(), Some(AnalysisKind::TableNotFound));
        assert_eq!(
            located.upstream_string(),
            "ERROR: Table not found: ds.t [at 1:15]"
        );

        let stated = Error::catalog_failure(Some(Span::new(14, 18)), "Table not found: ds.t");
        assert_eq!(stated.analysis_kind(), Some(AnalysisKind::CatalogFailure));
        assert_eq!(stated.upstream_string(), err.upstream_string());
    }

    #[test]
    fn renderings_are_idempotent_and_independent() {
        let err = Error::name_not_found(Some(Span::new(7, 11)), "Unrecognized name: nope)")
            .with_source("SELECT nope");
        let upstream = err.upstream_string();
        assert_eq!(err.bigquery_string(), err.bigquery_string());
        assert_eq!(err.upstream_string(), upstream);
        assert!(!err.bigquery_string().contains("[at "));
        assert!(!upstream.contains(" at ["));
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
            "Syntax error: boom [at {}]\n",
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
            "Syntax error: boom [at 1:11]\nSELECT 1 +\n          ^"
        );

        let empty = Error::parse("", Span::new(0, 0), "boom");
        assert_eq!(empty.caret_string(""), "Syntax error: boom [at 1:1]\n\n^");

        let multi = "SELECT 1\nFROM t";
        let err = Error::parse(multi, Span::new(7, 12), "boom");
        assert_eq!(
            err.caret_string(multi),
            "Syntax error: boom [at 1:8]\nSELECT 1\n       ^"
        );
        let elsewhere = Error::parse("SELECT 1 + 2", Span::new(11, 12), "boom");
        assert_eq!(
            elsewhere.caret_string("ab"),
            "Syntax error: boom [at 1:12]\nab\n  ^"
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
            let error = Error::Lex {
                span: Span::new(start, 0),
                position: Position { line: 0, column },
                message: "boom".into(),
            };
            let expected = format!("Syntax error: boom [at 0:{column}]\n{body}");
            assert_eq!(error.caret_string(src), expected, "{src:?}");
            assert_eq!(error.caret_bytes(src), expected.as_bytes(), "{src:?}");
        }
    }

    #[test]
    fn the_three_renderings_share_one_sentence() {
        let src = "select col BETWEEN NOT a AND b";
        let err = Error::parse(
            src,
            Span::new(19, 22),
            "Expression in BETWEEN must be parenthesized",
        );
        let caret_head = err.caret_string(src).lines().next().unwrap().to_string();
        assert_eq!(
            caret_head,
            err.upstream_string().strip_prefix("ERROR: ").unwrap()
        );
        for rendered in [
            err.upstream_string(),
            err.bigquery_string(),
            err.caret_string(src),
        ] {
            assert!(rendered.contains(err.message()), "{rendered}");
        }
    }

    #[test]
    fn kind_discriminates_the_stage_and_only_unsupported_is_a_gap() {
        for (err, kind) in [
            (Error::lex("%", Span::new(0, 1), "boom"), ErrorKind::Lex),
            (Error::parse("x", Span::new(0, 1), "boom"), ErrorKind::Parse),
            (
                Error::parse_unprefixed("x", Span::new(0, 1), "boom"),
                ErrorKind::Parse,
            ),
            (Error::type_mismatch(None, "boom"), ErrorKind::Analysis),
            (Error::unsupported("aggregation"), ErrorKind::Unsupported),
        ] {
            assert_eq!(err.kind(), kind, "{err:?}");
            assert_eq!(
                err.is_unsupported(),
                kind == ErrorKind::Unsupported,
                "{err:?}"
            );
            assert_eq!(
                err.analysis_kind().is_some(),
                kind == ErrorKind::Analysis,
                "{err:?}"
            );
        }
        assert_eq!(Error::unsupported("aggregation").position(), None);
    }

    #[test]
    fn message_is_the_sentence_alone() {
        let err = Error::parse("x", Span::new(0, 1), "Unexpected end of statement");
        assert_eq!(err.message(), "Unexpected end of statement");
        assert!(!err.message().contains("Syntax error"));
        assert!(!err.message().contains("[at "));
        assert_eq!(
            err.upstream_string(),
            format!("ERROR: Syntax error: {} [at 1:1]", err.message())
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

    #[test]
    fn spans_sort_into_source_order_and_hash() {
        let mut spans = [Span::new(9, 10), Span::new(0, 5), Span::new(0, 3)];
        spans.sort();
        assert_eq!(spans, [Span::new(0, 3), Span::new(0, 5), Span::new(9, 10)]);

        let mut seen = std::collections::HashSet::new();
        assert!(seen.insert(Span::new(0, 3)));
        assert!(!seen.insert(Span::new(0, 3)));
        assert!(seen.insert(Span::new(0, 4)));
    }
}

#[cfg(test)]
mod end_to_end {
    use super::AnalysisKind;
    use crate::{
        Catalog, Column, Error, SimpleCatalog, SimpleTable, Type, analyze,
        catalog::{CatalogError, Table},
        parse,
    };
    use std::sync::Arc;

    #[test]
    fn public_analysis_errors_are_located() {
        let catalog = SimpleCatalog::new()
            .with_table(SimpleTable::new("t", vec![Column::new("a", Type::Int64)]));
        let err = analyze("SELECT a,\n       nope\nFROM t", &catalog).unwrap_err();
        assert!(matches!(err, Error::Analysis { .. }), "{err:?}");
        assert_eq!(err.position().expect("located").to_string(), "2:8");
        assert_eq!(
            err.upstream_string(),
            "ERROR: Unrecognized name: nope [at 2:8]"
        );
    }

    #[test]
    fn public_parse_errors_are_all_located() {
        let cases = [
            ("SELECT 1 +\nFROM \u{e9}", "2:1"),
            ("SELECT 1,\n   2 \u{e9}", "2:6"),
            ("select col BETWEEN NOT a AND b", "1:20"),
            ("SELECT 1 %%", "1:10"),
            ("SELECT 1 ) extra", "1:10"),
            ("SELECT `\u{e9}` \u{e9}", "1:12"),
        ];
        for (sql, expected) in cases {
            let err = parse(sql).unwrap_err();
            assert!(
                matches!(err, Error::Lex { .. } | Error::Parse { .. }),
                "{sql}: {err:?}"
            );
            let position = err.position().expect("located");
            assert_eq!(position.to_string(), expected, "for {sql:?}");
            assert!(
                err.upstream_string().ends_with(&format!("[at {expected}]")),
                "{}",
                err.upstream_string()
            );
        }
    }

    #[test]
    fn shortened_bytes_literal_errors_preserve_invalid_utf8() {
        let sql = format!("SELECT 1 b'{}'", "é".repeat(26));
        let err = parse(&sql).unwrap_err();

        let mut message = b"Expected end of input but got bytes literal b'".to_vec();
        message.extend_from_slice("é".repeat(23).as_bytes());
        message.push(0xc3);
        message.extend_from_slice(b"...'");
        assert_eq!(err.message_bytes(), message);
        assert!(std::str::from_utf8(err.message_bytes()).is_err());

        let lossy = format!(
            "Expected end of input but got bytes literal b'{}\u{fffd}...'",
            "é".repeat(23)
        );
        assert_eq!(err.message(), lossy);

        let mut upstream = b"ERROR: Syntax error: ".to_vec();
        upstream.extend_from_slice(&message);
        upstream.extend_from_slice(b" [at 1:10]");
        assert_eq!(err.upstream_bytes(), upstream);
        assert_eq!(
            err.upstream_string(),
            format!("ERROR: Syntax error: {lossy} [at 1:10]")
        );

        let mut bigquery = b"Syntax error: ".to_vec();
        bigquery.extend_from_slice(&message);
        bigquery.extend_from_slice(b" at [1:10]");
        assert_eq!(err.bigquery_bytes(), bigquery);

        let mut caret = b"Syntax error: ".to_vec();
        caret.extend_from_slice(&message);
        caret.extend_from_slice(format!(" [at 1:10]\n{sql}\n         ^").as_bytes());
        assert_eq!(err.caret_bytes(&sql), caret);
    }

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

        fn find_model(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn crate::catalog::Model>, CatalogError> {
            self.0.find_model(path)
        }

        fn find_connection(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn crate::catalog::Connection>, CatalogError> {
            self.0.find_connection(path)
        }

        fn find_function(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn crate::UserDefinedFunction>, CatalogError> {
            self.0.find_function(path)
        }

        fn find_procedure(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn crate::catalog::Procedure>, CatalogError> {
            self.0.find_procedure(path)
        }

        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            if path == ["unavailable"] {
                return Err(CatalogError::Failed("Table not found: unavailable".into()));
            }
            self.0.find_table(path)
        }

        fn find_type(&self, path: &[&str]) -> Result<crate::Type, CatalogError> {
            self.0.find_type(path)
        }

        fn find_property_graph(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn crate::catalog::PropertyGraph>, CatalogError> {
            self.0.find_property_graph(path)
        }

        fn find_constant(
            &self,
            path: &[&str],
        ) -> Result<(Arc<dyn crate::catalog::Constant>, usize), CatalogError> {
            self.0.find_constant(path)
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
                    crate::ParsedIn::new(&statement, &sql),
                    &catalog,
                    &crate::AnalyzeOptions::default(),
                )
            } else {
                analyze(&sql, &catalog)
            };
            let err = result.expect_err(&format!("{sql:?} should not analyze"));
            let Error::Analysis {
                kind: raised,
                message: raised_message,
                ..
            } = &err
            else {
                panic!("{sql:?} raised {err:?}, not an analysis error");
            };
            assert_eq!(raised, &kind, "{sql:?} raised the wrong kind");
            assert_eq!(raised_message, message, "{sql:?} raised the wrong message");
        }

        let ((_, missing), (_, failed)) = (
            reach(AnalysisKind::TableNotFound),
            reach(AnalysisKind::CatalogFailure),
        );
        assert!(missing.starts_with("Table not found: "));
        assert!(failed.starts_with("Table not found: "));
    }
}
