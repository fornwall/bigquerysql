use crate::resolved as r;
use crate::types::Type;
use std::mem::ManuallyDrop;

/// A query parameter that the options leave undeclared, with the type inferred from its use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeclaredParameter {
    /// The name of a `@name` parameter, in lower case; `None` for a `?`.
    pub name: Option<String>,
    /// The inferred type.
    pub ty: Type,
}

/// The resolved tree of a statement, with the types inferred for undeclared query parameters.
#[derive(Debug, Clone)]
pub struct Analysis {
    /// `None` only after [`Drop::drop`], which this crate compiles: a user of an `Analysis` would
    /// otherwise compile the code to drop a whole tree for itself.
    pub(crate) statement: ManuallyDrop<Option<Box<r::Statement>>>,
    pub(crate) undeclared_parameters: Vec<UndeclaredParameter>,
}

/// A resolved expression, with the types inferred for undeclared query parameters.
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

    /// As [`Analysis::undeclared_parameters`].
    pub fn undeclared_parameters(&self) -> &[UndeclaredParameter] {
        self.0.undeclared_parameters()
    }

    /// The analysis of `SELECT expression`, a query with one column and one row.
    pub fn into_query(self) -> Analysis {
        self.0
    }
}

impl Analysis {
    /// The query parameters whose types are inferred, `?` in the order of the placeholders.
    pub fn undeclared_parameters(&self) -> &[UndeclaredParameter] {
        &self.undeclared_parameters
    }

    /// The root of the resolved tree. [`resolved::visit`](crate::resolved::visit) walks it.
    pub fn statement(&self) -> &r::Statement {
        self.statement.as_ref().expect("only dropped later")
    }

    /// The columns a query returns; `None` if the statement is not a query.
    pub fn output_columns(&self) -> Option<&[r::OutputColumn]> {
        match self.statement() {
            r::Statement::Query(query) => Some(&query.output_columns),
            _ => None,
        }
    }

    /// The scans of the tables that the statement reads or writes, each with the columns that it
    /// uses.
    pub fn table_scans(&self) -> impl Iterator<Item = &r::TableScan> {
        use r::visit::Visitable as _;
        self.statement()
            .descendants()
            .filter_map(r::visit::Node::base_table)
    }

    /// The root of the resolved tree, discarding the inferred parameter types.
    pub fn into_statement(mut self) -> r::Statement {
        *self.statement.take().expect("only dropped later")
    }
}

impl Drop for Analysis {
    fn drop(&mut self) {
        drop(self.statement.take());
    }
}
