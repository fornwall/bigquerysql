use crate::error::{Position, Span, with_caret_line};
use crate::resolved as r;
use crate::types::Type;
use std::collections::BTreeMap;
use std::fmt;

/// The types analysis inferred for query parameters the options leave undeclared; see
/// [`QueryParameters`](crate::QueryParameters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndeclaredParameters {
    /// The types of `@name` parameters, by lowercase name.
    Named(BTreeMap<String, Type>),
    /// The types of `?` parameters, in placeholder order.
    Positional(Vec<Type>),
}

/// The result of analyzing a statement: its resolved tree, with the types inferred for
/// undeclared query parameters and any deprecation warnings.
///
/// [`output_columns`](Self::output_columns) and [`table_scans`](Self::table_scans) answer the
/// common questions directly; [`statement`](Self::statement) is the root of the tree that the
/// [`resolved`](crate::resolved) module describes.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    statement: r::Statement,
    deprecation_warnings: Vec<DeprecationWarning>,
    undeclared_parameters: Option<UndeclaredParameters>,
}

/// Selects the rules used when resolving an expression outside a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExpressionContext {
    /// An expression analyzed on its own, as [`crate::analyze_expression`] does.
    Standalone,
    /// An expression a script statement evaluates, as [`crate::service::script`] does.
    Script,
}

/// The result of [`analyze_expression`](crate::analyze_expression): the resolved expression,
/// with the types inferred for undeclared query parameters and any deprecation warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionAnalysis {
    expression: r::ComputedColumn,
    deprecation_warnings: Vec<DeprecationWarning>,
    undeclared_parameters: Option<UndeclaredParameters>,
}

impl ExpressionAnalysis {
    pub(crate) fn new(expression: r::ComputedColumn) -> Self {
        Self {
            expression,
            deprecation_warnings: Vec::new(),
            undeclared_parameters: None,
        }
    }

    pub(crate) fn from_analysis(analysis: Analysis) -> Self {
        let r::Statement::Query(query) = analysis.statement else {
            unreachable!("expression analysis builds a query projection")
        };
        let r::Scan::Project(mut project) = query.query else {
            unreachable!("expression analysis builds a query projection")
        };
        assert_eq!(project.exprs.len(), 1);
        Self {
            expression: project.exprs.pop().expect("one projected expression"),
            deprecation_warnings: analysis.deprecation_warnings,
            undeclared_parameters: analysis.undeclared_parameters,
        }
    }

    /// The resolved expression, coerced to the type it is assigned to when one was given.
    pub fn expression(&self) -> &r::Expr {
        &self.expression.expr
    }

    /// The types inferred for query parameters the options leave undeclared; `None` unless
    /// the options allow undeclared parameters.
    pub fn undeclared_parameters(&self) -> Option<&UndeclaredParameters> {
        self.undeclared_parameters.as_ref()
    }

    /// The deprecated constructs the expression uses.
    pub fn deprecation_warnings(&self) -> &[DeprecationWarning] {
        &self.deprecation_warnings
    }

    /// The analysis of `SELECT expression`: a query with one column, computed over one row,
    /// keeping the warnings and inferred parameter types.
    pub fn into_query(self) -> Analysis {
        let column = self.expression.column.clone();
        Analysis::new(
            r::Statement::Query(r::QueryStmt {
                hint_list: Vec::new(),
                output_columns: vec![r::OutputColumn {
                    name: column.name.clone(),
                    column: column.clone(),
                }],
                is_value_table: false,
                query: crate::analyzer::project_scan(
                    r::Scan::SingleRow,
                    vec![self.expression],
                    vec![column],
                ),
            }),
            self.deprecation_warnings,
            self.undeclared_parameters,
        )
    }
}

impl Analysis {
    pub(crate) fn new(
        statement: r::Statement,
        deprecation_warnings: Vec<DeprecationWarning>,
        undeclared_parameters: Option<UndeclaredParameters>,
    ) -> Self {
        Analysis {
            statement,
            deprecation_warnings,
            undeclared_parameters,
        }
    }

    /// The types inferred for query parameters the options leave undeclared; `None` unless
    /// the options allow undeclared parameters.
    pub fn undeclared_parameters(&self) -> Option<&UndeclaredParameters> {
        self.undeclared_parameters.as_ref()
    }

    /// The root of the resolved tree. [`resolved::visit`](crate::resolved::visit) walks it.
    pub fn statement(&self) -> &r::Statement {
        &self.statement
    }

    /// The columns a query returns, in order, each with its name and type; `None` if the
    /// statement is not a query.
    ///
    /// ```
    /// use bigquerysql::{SimpleCatalog, Type, analyze};
    ///
    /// let analysis = analyze("SELECT 1 AS one, 'a'", &SimpleCatalog::new())?;
    /// let columns = analysis.output_columns().unwrap();
    /// assert_eq!(&*columns[0].name, "one");
    /// assert_eq!(columns[1].column.ty, Type::String);
    /// # Ok::<(), bigquerysql::Error>(())
    /// ```
    pub fn output_columns(&self) -> Option<&[r::OutputColumn]> {
        match &self.statement {
            r::Statement::Query(query) => Some(&query.output_columns),
            _ => None,
        }
    }

    /// Every catalog table the statement reads or writes, as the scans of it in the resolved
    /// tree, in tree order. A table the statement reads twice, as in a self-join, appears twice.
    ///
    /// Each scan lists only the columns the statement uses:
    ///
    /// ```
    /// use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};
    ///
    /// let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
    ///     "orders",
    ///     vec![
    ///         Column::new("id", Type::Int64),
    ///         Column::new("total", Type::Numeric),
    ///         Column::new("note", Type::String),
    ///     ],
    /// ));
    /// let analysis = analyze("SELECT SUM(total) FROM shop.orders WHERE id > 10", &catalog)?;
    /// let scans: Vec<_> = analysis.table_scans().collect();
    /// assert_eq!(scans.len(), 1);
    /// assert_eq!(scans[0].table.name(), "orders");
    /// assert_eq!(&*scans[0].written_path, "shop.orders");
    /// let read: Vec<&str> = scans[0].column_list.iter().map(|c| &*c.name).collect();
    /// assert_eq!(read, ["id", "total"]);
    /// # Ok::<(), bigquerysql::Error>(())
    /// ```
    pub fn table_scans(&self) -> impl Iterator<Item = &r::TableScan> {
        use r::visit::Visitable as _;
        self.statement
            .descendants()
            .filter_map(r::visit::Node::base_table)
    }

    /// The root of the resolved tree, discarding the warnings and inferred parameter types.
    pub fn into_statement(self) -> r::Statement {
        self.statement
    }

    /// The deprecated constructs the statement uses.
    pub fn deprecation_warnings(&self) -> &[DeprecationWarning] {
        &self.deprecation_warnings
    }
}

/// A construct the statement uses that BigQuery accepts but has deprecated, such as an
/// ordinal in a window's `ORDER BY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeprecationWarning {
    kind: DeprecationKind,
    span: Span,
    position: Position,
    message: String,
}

impl DeprecationWarning {
    pub(crate) fn new(
        kind: DeprecationKind,
        span: Span,
        position: Position,
        message: &str,
    ) -> Self {
        DeprecationWarning {
            kind,
            span,
            position,
            message: message.to_string(),
        }
    }

    /// What is deprecated.
    pub fn kind(&self) -> DeprecationKind {
        self.kind
    }

    /// The warning's message, without the position.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The byte range of the deprecated construct in the analyzed SQL.
    pub fn span(&self) -> Span {
        self.span
    }

    /// The line and column of the deprecated construct.
    pub fn position(&self) -> Position {
        self.position
    }

    /// The warning as [`Display`](fmt::Display) renders it, followed by the line of `sql` the
    /// warning is on and a caret under its column. `sql` must be the text that was analyzed.
    #[must_use]
    pub fn caret_string(&self, sql: &str) -> String {
        with_caret_line(self.to_string(), self.position.column, self.span, sql)
    }
}

/// Renders the warning as a positioned [`Error`](crate::Error) renders: its message followed
/// by ` at [line:column]`.
impl fmt::Display for DeprecationWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at [{}]", self.message, self.position)
    }
}

/// The deprecated construct responsible for a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeprecationKind {
    /// An ordinal such as `1` in a window's `ORDER BY`.
    OrdinalsInOverClause,
    /// The pipe `WINDOW` operator, superseded by `EXTEND`.
    PipeWindow,
    /// A `PIVOT` or `UNPIVOT` on an `UNNEST` or array path joined to earlier tables,
    /// which BigQuery ignores.
    PivotOrUnpivotOnArrayScan,
}

#[derive(Debug, Default)]
pub(crate) struct WarningSink {
    warnings: Vec<DeprecationWarning>,
}

impl WarningSink {
    pub(crate) fn add(
        &mut self,
        kind: DeprecationKind,
        span: Span,
        message: &str,
        position: impl FnOnce() -> Position,
    ) {
        if self
            .warnings
            .iter()
            .any(|w| w.kind == kind && w.message == message)
        {
            return;
        }
        self.warnings
            .push(DeprecationWarning::new(kind, span, position(), message));
    }

    pub(crate) fn into_warnings(self) -> Vec<DeprecationWarning> {
        self.warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sink_computes_positions_only_for_distinct_kind_and_message_pairs() {
        let positions = std::cell::Cell::new(0);
        let mut sink = WarningSink::default();
        let src = "-- α\r\n\tβ 1\n\t2";
        let first = src.find('1').unwrap();
        let later = src.find('2').unwrap();
        for (kind, at, message) in [
            (DeprecationKind::OrdinalsInOverClause, first, "same"),
            (DeprecationKind::OrdinalsInOverClause, later, "same"),
            (DeprecationKind::OrdinalsInOverClause, later, "other"),
            (DeprecationKind::PipeWindow, later, "same"),
        ] {
            sink.add(kind, Span::new(at, at + 1), message, || {
                positions.set(positions.get() + 1);
                Position::in_source(src, at)
            });
        }
        let kept = sink.into_warnings();
        assert_eq!(positions.get(), 3);
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert_eq!(kept[0].span(), Span::new(first, first + 1));
        assert_eq!(
            kept[0].position(),
            Position {
                line: 2,
                column: 11
            }
        );
        assert_eq!(kept[1].position(), Position { line: 3, column: 9 });
        assert_eq!(kept[1].message(), "other");
        assert_eq!(kept[2].kind(), DeprecationKind::PipeWindow);
    }
}
