use crate::resolved as r;
use crate::types::Type;
use std::mem::{self, ManuallyDrop};

/// A query parameter that the options leave undeclared, with the type analysis inferred from how the
/// statement uses it; see [`QueryParameters`](crate::QueryParameters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeclaredParameter {
    /// The name of a `@name` parameter, in lower case; `None` for a `?`.
    pub name: Option<String>,
    /// The inferred type.
    pub ty: Type,
}

/// The result of analyzing a statement: its resolved tree, with the types inferred for
/// undeclared query parameters.
///
/// [`output_columns`](Self::output_columns) and [`table_scans`](Self::table_scans) answer the
/// common questions directly; [`statement`](Self::statement) is the root of the tree that the
/// [`resolved`](crate::resolved) module describes.
#[derive(Debug, Clone)]
pub struct Analysis {
    /// Dropped in [`Drop::drop`]. A crate that drops an `Analysis` compiles the code to drop its
    /// fields for itself, which for a tree is a lot, but calls the `Drop` that this crate compiles.
    pub(crate) statement: ManuallyDrop<r::Statement>,
    pub(crate) undeclared_parameters: Vec<UndeclaredParameter>,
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
/// with the types inferred for undeclared query parameters.
#[derive(Debug, Clone)]
pub struct ExpressionAnalysis(pub(crate) Analysis);

impl ExpressionAnalysis {
    /// The resolved expression, coerced to the type it is assigned to when one was given.
    pub fn expression(&self) -> &r::Expr {
        match self.0.statement() {
            r::Statement::Query(r::QueryStmt {
                query: r::Scan::Project(project),
                ..
            }) => &project.exprs[0].expr,
            _ => unreachable!("expression analysis builds a query projection"),
        }
    }

    /// The query parameters whose types are inferred, as [`Analysis::undeclared_parameters`]
    /// gives them.
    pub fn undeclared_parameters(&self) -> &[UndeclaredParameter] {
        self.0.undeclared_parameters()
    }

    /// The analysis of `SELECT expression`: a query with one column, computed over one row,
    /// keeping the inferred parameter types.
    pub fn into_query(self) -> Analysis {
        self.0
    }
}

impl Analysis {
    /// The query parameters whose types are inferred, `@name` parameters by name and `?` in the
    /// order of the placeholders. Empty unless the options leave the parameters undeclared.
    pub fn undeclared_parameters(&self) -> &[UndeclaredParameter] {
        &self.undeclared_parameters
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
        match self.statement() {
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
    /// assert_eq!(scans[0].table.name, "orders");
    /// assert_eq!(&*scans[0].path, "shop.orders");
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

    /// The root of the resolved tree, discarding the inferred parameter types.
    pub fn into_statement(mut self) -> r::Statement {
        self.take_statement()
    }

    /// Moves the tree out and leaves a statement that holds nothing.
    fn take_statement(&mut self) -> r::Statement {
        let command = r::TransactionCommand::Commit;
        let empty = r::Statement::Transaction(r::TransactionStmt { command });
        mem::replace(&mut *self.statement, empty)
    }
}

impl Drop for Analysis {
    fn drop(&mut self) {
        drop(self.take_statement());
    }
}
