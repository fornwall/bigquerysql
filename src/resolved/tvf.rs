use super::tree_types::tree_types;
use super::{Expr, NodeSource, ResolvedColumn, ResolvedOption, ScanSpine, Value};
use crate::catalog::{
    Column, Connection, GraphEdgeTable, GraphNodeTable, GraphPropertyValue, Model,
    TableValuedFunction, TableValuedFunctionSignature,
};
use crate::labelled_enum::labelled_enum;
use crate::types::Type;
use std::sync::Arc;

tree_types! {
    /// A table argument of a table-valued function call.
    pub struct RelationArgument {
        pub scan: ScanSpine,
        /// The columns of `scan` passed to the function, in argument order.
        pub argument_column_list: Vec<ResolvedColumn> as read,
    }

    /// A `DESCRIPTOR(...)` argument of a table-valued function call.
    pub struct DescriptorArgument {
        /// The columns the names resolve to, when the signature resolves them
        /// against a table argument.
        pub descriptor_column_list: Vec<ResolvedColumn> as read,
        pub descriptor_column_name_list: Vec<String>,
    }

    /// One argument of a table-valued function call.
    ///
    /// Equality compares models and connections by identity (`Arc::ptr_eq`).
    pub enum TvfArgument {
        /// An optional argument the call left out.
        Omitted,
        Expr(Expr),
        Relation(Box<RelationArgument>),
        Model(Arc<dyn Model>),
        Connection(Arc<dyn Connection>),
        Descriptor(Box<DescriptorArgument>),
    }

    /// A call of a table-valued function in `FROM`.
    pub struct TvfScan {
        pub hint_list: Vec<ResolvedOption>,
        pub tvf: TableValuedFunctionIdentity,
        pub signature: ConcreteTvfSignature,
        /// The declared signature the call matched.
        pub function_call_signature: TableValuedFunctionSignature,
        pub argument_list: Vec<TvfArgument>,
        /// For each entry of `column_list`, its index in `signature.result_schema`.
        pub column_index_list: Vec<usize>,
        pub alias: Option<String>,
        pub node_source: Option<NodeSource>,
        /// How an `APPENDS` or `CHANGES` call reads change history.
        pub history_bounds: Option<HistoryBounds>,
        pub column_list: Vec<ResolvedColumn>,
    }
}

/// The table-valued function a [`TvfScan`] calls.
///
/// Equality compares a catalog function by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum TableValuedFunctionIdentity {
    Builtin(super::BuiltinTableValuedFunction),
    /// `GRAPH_EXPAND`, with the expansion it resolved to.
    GraphExpand(GraphExpandCall),
    Catalog(Arc<dyn TableValuedFunction>),
}

/// What a `GRAPH_EXPAND` call expands a property graph to: the rows of one
/// node table, optionally joined over one edge table to a second node table.
///
/// The result columns are `values`, then the `edge_values` and `values` of `joined`.
/// Equality compares element tables by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphExpandCall {
    pub node_table: Arc<GraphNodeTable>,
    pub values: Vec<GraphPropertyValue>,
    pub joined: Option<GraphExpandJoin>,
}

/// The edge a [`GraphExpandCall`] follows from its node table to a second one.
///
/// Equality compares element tables by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphExpandJoin {
    pub edge_table: Arc<GraphEdgeTable>,
    pub edge_values: Vec<GraphPropertyValue>,
    /// The node table the edge leads to.
    pub node_table: Arc<GraphNodeTable>,
    pub values: Vec<GraphPropertyValue>,
    /// The equalities that join the edge to the node table the expansion starts from.
    pub from_keys: Vec<GraphExpandJoinKey>,
    /// The equalities that join the edge to `node_table`.
    pub to_keys: Vec<GraphExpandJoinKey>,
}

/// One equality of a join: a value of a node table against a value of the edge.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GraphExpandJoinKey {
    pub node: GraphPropertyValue,
    pub edge: GraphPropertyValue,
}

/// One argument of a table-valued function call, as its concrete signature records it.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum ConcreteTvfArgument {
    /// An optional argument the call left out.
    Omitted,
    /// A scalar argument; `literal_value` holds the value of a constant argument.
    Scalar {
        ty: Type,
        literal_value: Option<Value>,
    },
    /// A table argument with these columns.
    Relation(Vec<Column>),
    Model,
    Connection,
    Descriptor,
}

impl ConcreteTvfArgument {
    pub(crate) fn slot_name(&self) -> &'static str {
        match self {
            Self::Omitted => "omitted",
            Self::Scalar { .. } => "scalar",
            Self::Relation(_) => "relation",
            Self::Model => "model",
            Self::Connection => "connection",
            Self::Descriptor => "descriptor",
        }
    }
}

/// The concrete signature of a table-valued function call: its argument
/// kinds and its result columns.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ConcreteTvfSignature {
    pub arguments: Vec<ConcreteTvfArgument>,
    pub result_schema: Vec<Column>,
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

    /// The descriptor argument, if it is one.
    pub fn as_descriptor(&self) -> Option<&DescriptorArgument> {
        match self {
            Self::Descriptor(descriptor) => Some(descriptor),
            _ => None,
        }
    }

    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Self::Omitted => "omitted",
            Self::Expr(_) => "scalar",
            Self::Relation(_) => "relation",
            Self::Model(_) => "model",
            Self::Connection(_) => "connection",
            Self::Descriptor(_) => "descriptor",
        }
    }
}

/// What an `APPENDS` or `CHANGES` call reads change history from, and when
/// its start and end timestamps are evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct HistoryBounds {
    pub input: HistoryInput,
    pub evaluation: HistoryBoundsEvaluation,
}

labelled_enum! {
    /// The table argument of a change history function.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HistoryInput {
        /// A base table written as `TABLE t`.
        TableArgument => "table_argument",
        /// A direct read of a base or wildcard table written another way,
        /// such as the input of a pipe `CALL`.
        TableRead => "table_read",
        /// An argument whose rows do not come straight from a base table.
        NotABaseTable => "not_a_base_table",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// When a change history function's timestamp arguments are evaluated.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum HistoryBoundsEvaluation {
        /// When the statement runs.
        AtStatementTime => "at_statement_time",
        /// In a view or table function body, each time a later statement reads it.
        Stored => "stored",
        /// Where the evaluation time is not established, such as in DML.
        Unmeasured => "unmeasured",
    }
    pub fn label(self) -> &'static str;
}
