//! The resolved tree: the typed, name-resolved output of analysis.
//!
//! [`analyze`](crate::analyze) returns an [`Analysis`](crate::Analysis) whose
//! [`statement`](crate::Analysis::statement) is a [`Statement`]. Queries are
//! trees of relational [`Scan`]s whose expressions are [`Expr`]s; every value a
//! scan produces is a [`ResolvedColumn`] with a statement-unique id and a
//! [`Type`].
//!
//! Node and field names follow GoogleSQL's resolved AST without the `Resolved`
//! prefix: `ResolvedFilterScan` is [`FilterScan`], reached through
//! [`Scan::Filter`]. [`visit`] walks a tree, [`Statement::debug_string`] renders
//! it in GoogleSQL's debug format, and [`validate`](validate::validate) checks
//! its structural invariants.
//!
//! ```
//! use bigquerysql::resolved::visit::Visitable as _;
//! use bigquerysql::resolved::{Scan, Statement};
//! use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};
//!
//! let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
//!     "orders",
//!     vec![Column::new("id", Type::Int64), Column::new("total", Type::Float64)],
//! ));
//! let analysis = analyze("SELECT id FROM orders WHERE total > 10", &catalog)?;
//! let Statement::Query(query) = analysis.statement() else {
//!     unreachable!("a SELECT resolves to a query statement");
//! };
//! assert_eq!(&*query.output_columns[0].name, "id");
//!
//! let tables: Vec<&str> = query
//!     .query
//!     .descendants()
//!     .filter_map(|node| node.base_table())
//!     .map(|scan| &*scan.written_path)
//!     .collect();
//! assert_eq!(tables, ["orders"]);
//! assert!(matches!(query.query, Scan::Project(_)));
//! # Ok::<(), bigquerysql::Error>(())
//! ```

mod builtin_tvf;
mod column_ids;
mod create_property_graph;
mod ddl;
mod dump;
mod expressions;
mod graph;
mod scan_base;
mod scans;
mod shared_columns;
mod spine;
mod statements;
mod tvf;
pub mod validate;
pub mod visit;

#[cfg(test)]
mod tests;

pub use crate::function::{ArgumentCardinality, BuiltinFunction, Function, FunctionKind};
pub use crate::product::system_procedure::SystemProcedure;
pub use builtin_tvf::BuiltinTableValuedFunction;
pub use create_property_graph::{
    CreatePropertyGraphStmt, GraphElementLabel, GraphElementTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition,
};
pub use ddl::*;
pub use expressions::*;
pub use graph::{
    GraphCallScan, GraphEdgeOrientation, GraphEdgeScan, GraphGetElementProperty, GraphLabel,
    GraphLabelExpr, GraphLabelLogicalOp, GraphLinearScan, GraphMakeArrayVariable, GraphNodeScan,
    GraphPathCost, GraphPathMode, GraphPathPatternQuantifier, GraphPathScan, GraphPathSearchPrefix,
    GraphPathSearchPrefixType, GraphPatternScan, GraphRefScan, GraphTableScan,
};
pub use scans::*;
pub(crate) use shared_columns::ColumnPruner;
pub use shared_columns::SharedColumns;
pub use spine::ScanSpine;
pub use statements::*;
pub use tvf::{
    ConcreteTvfArgument, ConcreteTvfSignature, DescriptorArgument, GraphEdgeDirection,
    GraphExpandCall, GraphExpandJoin, GraphExpandJoinKey, HistoryBounds, HistoryBoundsEvaluation,
    HistoryInput, RelationArgument, TableValuedFunctionIdentity, TvfArgument, TvfScan,
};

use crate::types::{Collation, Type};
use std::sync::Arc;

/// A column a scan produces or reads, identified by its statement-unique id.
///
/// Clones share their metadata; mutation through `DerefMut` copies it first.
#[derive(Clone, PartialEq)]
pub struct ResolvedColumn(Arc<ResolvedColumnFields>);

/// Identity and type metadata carried by a resolved column.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedColumnFields {
    /// Column identifier used for definitions and references within a resolved statement.
    pub id: usize,
    /// The table, alias or internal scope name the column belongs to, such as
    /// `$query` for computed select-list columns.
    pub table_name: Arc<str>,
    /// The column name; internal columns start with `$`.
    pub name: Arc<str>,
    /// The column's type.
    pub ty: Type,
    /// The column's collation, unspecified unless collation applies.
    pub collation: Collation,
}

impl ResolvedColumn {
    /// Creates a column without a collation.
    pub fn new(
        id: usize,
        table_name: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
    ) -> Self {
        Self::new_with_collation(id, table_name, name, ty, Collation::Unspecified)
    }

    /// Creates a column with a collation.
    pub fn new_with_collation(
        id: usize,
        table_name: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
        collation: Collation,
    ) -> Self {
        Self(Arc::new(ResolvedColumnFields {
            id,
            table_name: table_name.into(),
            name: name.into(),
            ty,
            collation,
        }))
    }
}

impl std::ops::Deref for ResolvedColumn {
    type Target = ResolvedColumnFields;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for ResolvedColumn {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl std::fmt::Debug for ResolvedColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("ResolvedColumn");
        out.field("id", &self.id)
            .field("table_name", &self.table_name)
            .field("name", &self.name)
            .field("ty", &self.ty);
        if self.collation.is_specified() {
            out.field("collation", &self.collation);
        }
        out.finish()
    }
}
