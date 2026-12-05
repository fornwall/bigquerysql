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
/// Checks structural, typing, and column-scope invariants of resolved trees.
pub mod validate;
/// Shared traversal of resolved statements, scans, and expressions.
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

/// A resolved column with shared metadata and copy-on-write mutation.
#[derive(Clone, PartialEq)]
pub struct ResolvedColumn(Arc<ResolvedColumnFields>);

/// Identity and type metadata carried by a resolved column.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedColumnFields {
    /// Column identifier used for definitions and references within a resolved statement.
    pub id: usize,
    pub table_name: Arc<str>,
    pub name: Arc<str>,
    pub ty: Type,
    pub collation: Collation,
}

impl ResolvedColumn {
    pub fn new(
        id: usize,
        table_name: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
    ) -> Self {
        Self::new_with_collation(id, table_name, name, ty, Collation::Unspecified)
    }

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
