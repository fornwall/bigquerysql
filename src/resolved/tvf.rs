use super::tree_types::tree_types;
use super::{Expr, NodeSource, ResolvedColumn, ResolvedOption, Scan, Spine};
use crate::ascii::AsciiCase as _;
use crate::catalog::{
    Column, GraphEdgeTable, GraphElementTable, GraphPropertyValue, TableValuedFunction,
};
use std::sync::Arc;

tree_types! {
    /// A table argument of a table-valued function call.
    pub struct RelationArgument {
        pub scan: Spine<Scan>,
        /// The columns of `scan` passed to the function, in argument order.
        pub argument_column_list: Vec<ResolvedColumn> as read,
        /// The names and types that the function sees `argument_column_list` by.
        pub schema: Vec<Column>,
    }

    /// One argument of a table-valued function call.
    pub enum TvfArgument {
        /// An optional argument the call left out.
        Omitted,
        Expr(Expr),
        Relation(Box<RelationArgument>),
    }

    /// A call of a table-valued function in `FROM`.
    pub struct TvfScan {
        pub hint_list: Vec<ResolvedOption>,
        pub tvf: TableValuedFunctionIdentity,
        pub argument_list: Vec<TvfArgument>,
        /// The columns that the call returns; a value table has one without a name.
        pub result_schema: Vec<Column>,
        /// For each entry of `column_list`, its index in `result_schema`.
        pub column_index_list: Vec<usize>,
        pub alias: Option<Arc<str>>,
        pub node_source: Option<NodeSource>,
        pub column_list: Vec<ResolvedColumn>,
    }

    /// The table-valued function a [`TvfScan`] calls.
    pub enum TableValuedFunctionIdentity {
        Builtin(BuiltinTableValuedFunctionCall),
        /// `GRAPH_EXPAND`, with the expansion it resolved to.
        GraphExpand(GraphExpandCall),
        Catalog(Arc<dyn TableValuedFunction>),
    }

    /// A call of one of BigQuery's own table-valued functions, with the columns that its
    /// arguments name. A column is given by its position in the table argument.
    pub enum BuiltinTableValuedFunctionCall {
        RangeSessionize(RangeSessionizeCall),
        GapFill(GapFillCall),
        VectorSearch,
        Appends,
        Changes,
        ExternalQuery,
        ExternalObjectTransform,
    }

    /// The result columns are `kept`, then the session.
    #[derive(Default)]
    pub struct RangeSessionizeCall {
        pub range: usize,
        pub partitions: Vec<usize>,
        /// Whether the ranges of a session overlap; otherwise it is enough that they meet.
        pub needs_overlap: bool,
        pub kept: Vec<usize>,
    }

    /// The result columns are `time`, `partitions`, then those of `values`.
    #[derive(Default)]
    pub struct GapFillCall {
        pub time: usize,
        pub partitions: Vec<usize>,
        pub values: Vec<GapFillValue>,
        pub ignore_null_values: bool,
    }

    /// A column that [`GapFillCall`] fills.
    pub struct GapFillValue {
        pub column: usize,
        pub method: GapFillMethod,
    }

    /// What a `GRAPH_EXPAND` call expands a property graph to: the rows of one
    /// node table, left joined to those of the node tables that its edges lead to.
    ///
    /// The result columns are `values`, then those of the edge and the `values` of each join.
    pub struct GraphExpandCall {
        pub node_table: Arc<GraphElementTable>,
        pub values: Vec<GraphExpandValue>,
        pub joins: Vec<GraphExpandJoin>,
    }

    /// A column of the result of a [`GraphExpandCall`], computed from a row of one of its tables.
    pub enum GraphExpandValue {
        /// NULL where a join finds no row.
        Property(GraphPropertyValue),
        /// The fields of the [`value_type`](crate::types::MeasureDefinition::value_type) of a
        /// measure. The STRUCT of them is not NULL, even where a join finds no row.
        Measure(Vec<GraphPropertyValue>),
    }

    /// An edge that a [`GraphExpandCall`] follows from one of its node tables to another.
    pub struct GraphExpandJoin {
        /// The join whose node table the edge starts from, an earlier one; `None` for the
        /// node table of the call.
        pub from: Option<usize>,
        /// The table of the edge, or `None` where each row that it starts from is itself the
        /// edge.
        pub edge: Option<GraphExpandEdge>,
        /// The node table the edge leads to.
        pub node_table: Arc<GraphElementTable>,
        pub values: Vec<GraphExpandValue>,
        /// The equalities that join `node_table` to the edge.
        pub keys: Vec<GraphExpandJoinKey>,
    }

    /// An edge table that a [`GraphExpandJoin`] reads.
    pub struct GraphExpandEdge {
        pub table: Arc<GraphEdgeTable>,
        pub values: Vec<GraphExpandValue>,
        /// The equalities that join it to the node table it starts from.
        pub keys: Vec<GraphExpandJoinKey>,
    }

    /// One equality of a join: a value of a node table against a value of the edge.
    pub struct GraphExpandJoinKey {
        pub node: GraphPropertyValue,
        pub edge: GraphPropertyValue,
    }
}

/// What fills a gap in a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapFillMethod {
    /// `null`: nothing.
    Null,
    /// `locf`: the last value before the gap.
    LastObserved,
    /// `linear`: the values on the line between those around the gap.
    Linear,
}

impl BuiltinTableValuedFunctionCall {
    /// A call of the function with this name, in any case, that names no columns yet.
    pub(crate) fn unresolved(name: &str) -> Option<Self> {
        let functions = [
            Self::RangeSessionize(RangeSessionizeCall::default()),
            Self::GapFill(GapFillCall::default()),
            Self::VectorSearch,
            Self::Appends,
            Self::Changes,
            Self::ExternalQuery,
            Self::ExternalObjectTransform,
        ];
        (functions.into_iter()).find(|function| name.eq_ignore_case(function.name()))
    }

    /// The function's SQL name, in upper case.
    pub fn name(&self) -> &'static str {
        match self {
            Self::RangeSessionize(_) => "RANGE_SESSIONIZE",
            Self::GapFill(_) => "GAP_FILL",
            Self::VectorSearch => "VECTOR_SEARCH",
            Self::Appends => "APPENDS",
            Self::Changes => "CHANGES",
            Self::ExternalQuery => "EXTERNAL_QUERY",
            Self::ExternalObjectTransform => "EXTERNAL_OBJECT_TRANSFORM",
        }
    }
}

impl RangeSessionizeCall {
    /// The columns of the table argument that the call names or returns.
    pub(super) fn positions(&self) -> impl Iterator<Item = usize> {
        let named = [self.range]
            .into_iter()
            .chain(self.partitions.iter().copied());
        named.chain(self.kept.iter().copied())
    }
}

impl GapFillCall {
    /// The columns of the table argument that the result has, in its order.
    pub fn positions(&self) -> impl Iterator<Item = usize> {
        let keys = [self.time]
            .into_iter()
            .chain(self.partitions.iter().copied());
        keys.chain(self.values.iter().map(|value| value.column))
    }
}

impl TvfArgument {
    /// The scalar argument's expression, if it is one.
    pub fn as_expr(&self) -> Option<&Expr> {
        match self {
            Self::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// The table argument, if it is one.
    pub fn as_relation(&self) -> Option<&RelationArgument> {
        match self {
            Self::Relation(relation) => Some(relation),
            _ => None,
        }
    }
}
