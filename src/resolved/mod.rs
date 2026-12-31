//! The resolved tree: the typed, name-resolved output of analysis, whose root is a [`Statement`].
//!
//! A query is a tree of relational [`Scan`]s: a `SELECT` with a `WHERE` clause is a [`ProjectScan`]
//! over a [`FilterScan`] over a [`TableScan`]. Each lists the columns it produces in its
//! [`column_list`](Scan::column_list). A [`ResolvedColumn`] has an id unique within the statement,
//! which it keeps in the scans above the one that produces it, where an [`Expr::ColumnRef`] reads
//! it. A [`ComputedColumn`] pairs a new column with its expression, and
//! [`QueryStmt::output_columns`] names those of the result.
//!
//! Node and field names follow GoogleSQL's resolved AST without the `Resolved` prefix. [`visit`]
//! walks a tree, [`Statement::debug_string`] renders it as text, and
//! [`validate`](validate::validate) checks its structural invariants.

mod create_property_graph;
mod ddl;
mod dump;
mod expressions;
mod graph;
mod scan_base;
mod scans;
mod spine;
mod statements;
mod tree_types;
mod tvf;
pub mod validate;
pub mod visit;

#[cfg(test)]
mod tests;

pub use crate::bigquery::system_procedure::SystemProcedure;
pub use crate::function::{ArgumentCardinality, BuiltinFunction, Function, FunctionKind};
pub use create_property_graph::{
    CreatePropertyGraphStmt, GraphElementLabel, GraphElementTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition,
};
pub use ddl::*;
pub use expressions::*;
pub use graph::{
    GraphCallScan, GraphEdgeScan, GraphGetElementProperty, GraphLabelExpr, GraphLinearScan,
    GraphMakeArrayVariable, GraphNodeScan, GraphPathPatternQuantifier, GraphPathScan,
    GraphPathSearchPrefix, GraphPatternScan, GraphRefScan, GraphTableScan,
};
pub use scans::*;
pub use statements::*;
pub use tvf::{
    GapFillCall, GapFillMethod, GapFillValue, GraphExpandCall, GraphExpandEdge, GraphExpandJoin,
    GraphExpandJoinKey, GraphExpandValue, RangeSessionizeCall, RelationArgument,
    TableValuedFunctionIdentity, TvfArgument, TvfScan,
};

use crate::ast::{
    AlterObject, AssignmentOp, BoundaryType, DeterminismLevel, DropMode, EdgeOrientation,
    FrameUnit, GeneratedMode, GraphLabelOp, GraphPathModeKind, HavingModifierKind,
    LoadInsertionMode, MergeMatchType, ProcedureParameterMode, RowPatternAnchor, RowPatternOp,
    SampleUnit, SchemaObjectKind, SqlSecurity, StoredMode,
};
pub use crate::spine::Spine;
use crate::types::{Collation, Type};
use std::borrow::Cow;
use std::sync::Arc;
use tree_types::tree_types;

/// A column a scan produces or reads. Clones share their metadata, which `DerefMut` copies first.
#[derive(Clone, PartialEq)]
pub struct ResolvedColumn(Arc<ResolvedColumnFields>);

/// Identity and type metadata carried by a resolved column.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedColumnFields {
    /// Column identifier used for definitions and references within a resolved statement.
    pub id: usize,
    /// The table, alias or internal scope, such as `$query`, that the column belongs to.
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
