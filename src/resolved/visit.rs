//! Generic traversal of the resolved tree.
//!
//! [`Node`] borrows any resolved node and [`NodeMut`] borrows one mutably.
//! [`Visitable::descendants`] walks a tree in depth-first preorder, and
//! [`Descendants::skip_children`] prunes the walk below the node it last
//! yielded. [`VisitableMut::for_each_node_mut`] rewrites a tree in place.
//!
//! ```
//! use bigquerysql::resolved::visit::Visitable as _;
//! use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};
//!
//! let catalog = SimpleCatalog::new()
//!     .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
//! let analysis = analyze("SELECT x + 1 AS y FROM t", &catalog)?;
//! let mut read = Vec::new();
//! for node in analysis.statement().descendants() {
//!     node.referenced_columns(&mut read);
//! }
//! assert!(read.iter().any(|column| &*column.name == "x"));
//! # Ok::<(), bigquerysql::Error>(())
//! ```

pub use crate::descendants::Descendants;

use super::dump::Dumper;
use super::tree_types::{Field, Fields, VisitorMut};
use super::*;

/// Defines [`Node`] and [`NodeMut`] with one variant per listed type.
macro_rules! nodes {
    ($($ty:ident),* $(,)?) => {
        /// A borrowed resolved tree node of any type, for generic traversal.
        ///
        /// A table a query reads arrives as `Node::Scan(Scan::Table(_))`, and a table
        /// a statement targets, such as a DML or `CREATE INDEX` table, as
        /// `Node::TableScan`. [`Node::base_table`] returns the table of both.
        #[derive(Debug, Clone, Copy)]
        pub enum Node<'a> {
            $(
                #[doc = concat!("A [`", stringify!($ty), "`] node.")]
                $ty(&'a $ty),
            )*
        }

        /// A mutably borrowed resolved tree node of any type, for generic rewriting.
        #[derive(Debug)]
        pub enum NodeMut<'a> {
            $(
                #[doc = concat!("A [`", stringify!($ty), "`] node.")]
                $ty(&'a mut $ty),
            )*
        }

        impl<'a> Node<'a> {
            /// Every name [`Node::kind`] can return.
            #[cfg(test)]
            pub(crate) const VARIANTS: &'static [&'static str] = &[$(stringify!($ty)),*];

            /// The node's type name, such as `"Expr"`.
            pub fn kind(self) -> &'static str {
                match self {
                    $( Node::$ty(_) => stringify!($ty), )*
                }
            }

            /// The borrowed node's address, which identifies it within its tree.
            pub fn address(self) -> *const () {
                match self {
                    $( Node::$ty(node) => std::ptr::from_ref(node).cast(), )*
                }
            }

            pub(super) fn variant(self) -> &'static str {
                match self {
                    $( Node::$ty(node) => node.variant(), )*
                }
            }

            pub(super) fn write_fields(self, d: &mut Dumper<'a>) {
                match self {
                    $( Node::$ty(node) => node.write_fields(d), )*
                }
            }

            /// Appends this node's direct children to `out`, in field order.
            pub fn children(self, out: &mut Vec<Node<'a>>) {
                match self {
                    // A table scan is a node of its own only as a statement's target.
                    Node::Scan(Scan::Table(table)) => table.push_children(out),
                    $( Node::$ty(node) => node.push_children(out), )*
                }
            }

            /// Appends the columns this node itself reads, not those its child nodes read.
            ///
            /// Call it on each of a tree's [`descendants`](Self::descendants) to
            /// collect every column the tree reads.
            pub fn referenced_columns(self, out: &mut Vec<&'a ResolvedColumn>) {
                match self {
                    Node::Scan(Scan::Table(table)) => table.push_columns_read(out),
                    $( Node::$ty(node) => node.push_columns_read(out), )*
                }
            }
        }

        impl<'a> NodeMut<'a> {
            /// The node's type name, such as `"Expr"`.
            pub fn kind(&self) -> &'static str {
                match self {
                    $( NodeMut::$ty(_) => stringify!($ty), )*
                }
            }

            fn visit_fields(self, visitor: &mut VisitorMut<'_, 'a>) {
                if let NodeMut::Scan(Scan::Table(table)) = self {
                    return table.visit_fields_mut(visitor);
                }
                match self {
                    $( NodeMut::$ty(node) => node.visit_fields_mut(visitor), )*
                }
            }
        }

        $(
            impl Visitable for $ty {
                fn as_node(&self) -> Node<'_> {
                    Node::$ty(self)
                }
            }

            impl VisitableMut for $ty {
                fn as_node_mut(&mut self) -> NodeMut<'_> {
                    NodeMut::$ty(self)
                }
            }

            impl Field for $ty {
                fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                    // The content of a variant, as in `Scan::Table(TableScan)`.
                    if name.is_empty() && self.variant().is_empty() {
                        self.write_fields(d);
                    } else {
                        d.node(name, d.expected(name), Node::$ty(self), &|d| self.write_fields(d));
                    }
                }

                fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                    d.node(name, name, Node::$ty(self), &|d| self.write_fields(d));
                }

                fn write_slice<'a>(slice: &'a [Self], name: &'static str, d: &mut Dumper<'a>) {
                    d.nodes(name, slice);
                }

                fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
                    out.push(Node::$ty(self));
                }

                fn visit_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>) {
                    visitor.nodes.push(NodeMut::$ty(self));
                }
            }
        )*
    };
}

nodes! {
    AlterAction, AlterEntityStmt, AlterIndexStmt, AlterObjectStmt, AnalyticFunctionGroup,
    AssertStmt, CallArgument, CallStmt, ColumnAnnotations, ColumnDefaultValue, ColumnDefinition,
    ComputedColumn, Connection, CreateConnectionStmt, CreateEntityStmt, CreateExternalSchemaStmt,
    CreateExternalTableStmt, CreateFunctionStmt, CreateIndexStmt, CreateMaterializedViewStmt,
    CreateModelAliasedQuery, CreateModelStmt, CreateProcedureStmt, CreatePropertyGraphStmt,
    CreateRowAccessPolicyStmt, CreateSchemaStmt, CreateSnapshotTableStmt, CreateTableAsSelectStmt,
    CreateTableFunctionStmt, CreateTableStmt, CreateViewStmt, DeleteStmt, DmlValue, DropEntityStmt,
    DropFunctionStmt, DropIndexStmt, DropRowAccessPolicyStmt, DropStmt, ExportDataStmt,
    ExportModelStmt, Expr, ForeignKey, GrantOrRevokeStmt, GraphElementLabel, GraphElementTable,
    GraphNodeTableReference, GraphPropertyDeclaration, GraphPropertyDefinition, GroupingCall,
    GroupingSet, GroupingSetMultiColumn, IndexItem, InsertRow, InsertStmt, LoadDataStmt,
    MatchRecognizePatternExpr, MatchRecognizeVariableDefinition, MeasureGroup, MergeStmt, MergeWhen,
    ObjectUnit, OrderByItem, OutputColumn, PivotColumn, PrimaryKey, Privilege, QueryStmt,
    ResolvedOption, Scan, SetOperationItem, Statement, TableScan, TransactionStmt, TruncateStmt,
    TvfArgument, UndropStmt, UnpivotArg, UpdateItem, UpdateStmt, WithEntry, WithPartitionColumns,
}

/// Lists the tree types whose fields count as those of the node that holds them.
macro_rules! node_parts {
    ($($ty:ident),* $(,)?) => {$(
        impl Field for $ty {
            fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                if self.variant().is_empty() {
                    self.write_fields(d);
                } else {
                    self.write_item(d.expected(name), d);
                }
            }

            fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                d.part(name, self);
            }

            fn push_nodes<'a>(&'a self, out: &mut Vec<Node<'a>>) {
                self.push_children(out);
            }

            fn push_read_by_part<'a>(&'a self, out: &mut Vec<&'a ResolvedColumn>) {
                self.push_columns_read(out);
            }

            fn visit_mut<'a>(&'a mut self, visitor: &mut VisitorMut<'_, 'a>) {
                self.visit_fields_mut(visitor);
            }
        }
    )*};
}

node_parts! {
    AddColumnAction, AddConstraintAction, AggregateBase, AggregateCall, AggregateGrouping,
    AggregateHavingModifier, AggregateScan, AlterColumnAction, AnalyticCall, AnalyticScan, ArrayAggregate, ArrayScan, CastFormat, ColumnChange,
    BuiltinTableValuedFunctionCall, Constraint, CreateTableBase, CreateViewBase, FilterScan, FunctionSignature,
    GapFillCall, GapFillValue, GeneratedColumn, RangeSessionizeCall,
    FunctionSignatureArgument, GraphCallScan, GraphEdgeScan, GraphExpandCall, GraphExpandEdge, GraphExpandJoin,
    GraphExpandJoinKey, GraphExpandValue, GraphGetElementProperty, GraphLabelExpr, GraphLinearScan,
    GraphMakeArrayVariable, GraphNodeScan, GraphPathPatternQuantifier, GraphPathScan,
    GraphPatternScan, GraphRefScan, GraphTableScan, IdentityColumn, InsertSource, JoinScan,
    KeyColumnRef, LikeTable, LimitOffsetScan, LoadedPartitions, MatchRecognizeScan, OrderByScan, PivotExpr,
    PivotForExpr, PivotScan, PrivacyAggregateScan, ProcedureSignature, ProcedureSignatureArgument,
    ProjectScan, RecursiveRefScan, RecursiveScan, RelationArgument, RelationArgumentScan,
    SampleScan, SetOperationScan, SubqueryExpr, TableValuedFunctionIdentity, TvfScan, UnpivotScan,
    WindowFrame, WindowFrameExpr, WindowOrdering, WindowPartitioning, WithExpr, WithRefScan,
    WithScan,
}

impl<'a> Node<'a> {
    /// Walks this node and its descendants in depth-first preorder.
    pub fn descendants(self) -> Descendants<Node<'a>> {
        Descendants::new(self, Node::children)
    }

    /// The scan, if this node is one.
    pub fn as_scan(self) -> Option<&'a Scan> {
        match self {
            Node::Scan(scan) => Some(scan),
            _ => None,
        }
    }

    /// The table read or targeted, if this node is a [`TableScan`] either as a
    /// [`Scan::Table`] or as a statement's target.
    pub fn base_table(self) -> Option<&'a TableScan> {
        match self {
            Node::Scan(Scan::Table(t)) => Some(t),
            Node::TableScan(t) => Some(t),
            _ => None,
        }
    }

    /// The expression, if this node is one.
    pub fn as_expr(self) -> Option<&'a Expr> {
        match self {
            Node::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// The columns this node and its descendants read, in no particular order. A column that several
    /// places read is there several times. `observe` sees each of these nodes.
    pub(crate) fn columns_read(self, mut observe: impl FnMut(Node<'a>)) -> Vec<&'a ResolvedColumn> {
        let mut columns = Vec::with_capacity(16);
        let mut nodes = Vec::with_capacity(16);
        nodes.push(self);
        while let Some(node) = nodes.pop() {
            observe(node);
            // A grouping set repeats columns that the keys of its GROUP BY read.
            if !matches!(node, Node::GroupingSet(_)) {
                node.children(&mut nodes);
                node.referenced_columns(&mut columns);
            }
        }
        columns
    }
}

impl<'a> NodeMut<'a> {
    /// Appends this node's direct children to `out`, in field order.
    pub fn children(self, out: &mut Vec<NodeMut<'a>>) {
        self.visit_fields(&mut VisitorMut {
            nodes: out,
            columns: None,
        });
    }
}

/// Provides shared immutable traversal of resolved nodes.
pub trait Visitable {
    /// Borrows this value as a generic resolved node.
    fn as_node(&self) -> Node<'_>;

    /// Walks this node and its descendants in depth-first preorder.
    fn descendants(&self) -> Descendants<Node<'_>> {
        self.as_node().descendants()
    }
}

/// Provides mutable traversal; callers must preserve resolved-tree invariants.
pub trait VisitableMut {
    /// Mutably borrows this value as a generic resolved node.
    fn as_node_mut(&mut self) -> NodeMut<'_>;

    /// Visits nodes in depth-first preorder, traversing each node after the callback.
    fn for_each_node_mut(&mut self, mut f: impl FnMut(&mut NodeMut<'_>))
    where
        Self: Sized,
    {
        let mut nodes = Vec::with_capacity(16);
        nodes.push(self.as_node_mut());
        while let Some(mut node) = nodes.pop() {
            f(&mut node);
            let first_child = nodes.len();
            node.children(&mut nodes);
            nodes[first_child..].reverse();
        }
    }

    /// Rewrites column identities throughout a tree, including the definitions and references
    /// in its nested queries. The mapping must be consistent and injective; opaque catalog
    /// function bodies are unchanged.
    fn map_column_ids(&mut self, mut map: impl FnMut(usize) -> usize)
    where
        Self: Sized,
    {
        let mut nodes = vec![self.as_node_mut()];
        let mut columns = Vec::new();
        while let Some(node) = nodes.pop() {
            let first_child = nodes.len();
            node.visit_fields(&mut VisitorMut {
                nodes: &mut nodes,
                columns: Some(&mut columns),
            });
            nodes[first_child..].reverse();
            for column in columns.drain(..) {
                column.id = map(column.id);
            }
        }
    }
}
