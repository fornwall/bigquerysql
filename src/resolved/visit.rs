//! Generic traversal of the resolved tree, to read or to rewrite it.

pub use crate::descendants::Descendants;

use super::dump::Dumper;
use super::tree_types::{Field, Fields, Visitor, VisitorMut};
use super::*;

/// Defines [`Node`] and [`NodeMut`] with one variant per listed type.
macro_rules! nodes {
    ($($ty:ident),* $(,)?) => {
        /// A borrowed node of a resolved tree. A table that a query reads is a
        /// `Node::Scan(Scan::Table(_))`, and one that a statement writes a `Node::TableScan`; see
        /// [`Node::base_table`].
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

            fn visit_fields(self, visitor: &mut Visitor<'_, 'a>) {
                match self {
                    // A table scan is a node of its own only as a statement's target.
                    Node::Scan(Scan::Table(table)) => table.visit_fields(visitor),
                    $( Node::$ty(node) => node.visit_fields(visitor), )*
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

                fn visit<'a>(&'a self, visitor: &mut Visitor<'_, 'a>) {
                    if let Some(nodes) = &mut visitor.nodes {
                        nodes.push(Node::$ty(self));
                    }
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
    ComputedColumn, CreateConnectionStmt, CreateEntityStmt, CreateExternalSchemaStmt,
    CreateExternalTableStmt, CreateFunctionStmt, CreateIndexStmt, CreateMaterializedViewStmt,
    CreateModelAliasedQuery, CreateModelStmt, CreateProcedureStmt, CreatePropertyGraphStmt,
    CreateRowAccessPolicyStmt, CreateSchemaStmt, CreateSnapshotTableStmt, CreateTableFunctionStmt,
    CreateTableStmt, CreateViewStmt, DeleteStmt, DmlValue, DropEntityStmt,
    DropIndexStmt, DropRowAccessPolicyStmt, DropStmt, ExportDataStmt,
    ExportModelStmt, Expr, ForeignKey, GrantOrRevokeStmt, GraphElementLabel, GraphElementTable,
    GraphNodeTableReference, GraphPropertyDeclaration, GraphPropertyDefinition, GroupingCall,
    GroupingSet, GroupingSetMultiColumn, IndexItem, InsertRow, InsertStmt, LoadDataStmt,
    MatchRecognizePatternExpr, MatchRecognizeVariableDefinition, MeasureGroup, MergeStmt, MergeWhen,
    OrderByItem, OutputColumn, PivotColumn, PrimaryKey, Privilege, QueryStmt,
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

            fn visit<'a>(&'a self, visitor: &mut Visitor<'_, 'a>) {
                self.visit_fields(visitor);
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
    Constraint, CreateTableBase, CreateTableSource, CreateViewBase, FilterScan, FunctionSignature,
    GapFillCall, GapFillValue, GeneratedColumn, RangeSessionizeCall,
    FunctionSignatureArgument, GraphCallScan, GraphEdgeScan, GraphExpandCall, GraphExpandEdge, GraphExpandJoin,
    GraphExpandJoinKey, GraphExpandValue, GraphGetElementProperty, GraphLabelExpr, GraphLinearScan,
    GraphMakeArrayVariable, GraphNodeScan, GraphPathPatternQuantifier, GraphPathScan,
    GraphPatternScan, GraphRefScan, GraphTableScan, IdentityColumn, InsertSource, JoinScan,
    KeyColumnRef, LikeTable, LimitOffsetScan, LoadedPartitions, MatchRecognizeScan,
    MaterializedViewSource, MergeAction, OrderByScan, PivotExpr, PivotScan, PrivacyAggregateScan,
    ProcedureDefinition, ProcedureSignatureArgument, ProjectScan, RecursiveRefScan, RecursiveScan,
    RelationArgument, RelationArgumentScan, SampleScan, SetOperationScan, SparkProgram,
    SubqueryExpr, TableValuedFunctionIdentity, TvfScan, UnpivotScan, ViewBody, WindowFrame,
    WindowFrameExpr, WindowOrdering, WindowPartitioning, WithExpr, WithRefScan,
    WithScan,
}

impl<'a> Node<'a> {
    /// Appends this node's direct children to `out`, in field order.
    pub fn children(self, out: &mut Vec<Node<'a>>) {
        self.visit_fields(&mut Visitor {
            nodes: Some(out),
            columns: None,
        });
    }

    /// Appends the columns this node itself reads, not those its child nodes read.
    pub fn referenced_columns(self, out: &mut Vec<&'a ResolvedColumn>) {
        self.visit_fields(&mut Visitor {
            nodes: None,
            columns: Some(out),
        });
    }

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

    /// The table read, or targeted by a statement, if this node is a [`TableScan`].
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

    /// The columns this node and its descendants read, as often as they do. `observe` sees each
    /// node.
    pub(crate) fn columns_read(self, mut observe: impl FnMut(Node<'a>)) -> Vec<&'a ResolvedColumn> {
        let mut columns = Vec::with_capacity(16);
        let mut nodes = Vec::with_capacity(16);
        nodes.push(self);
        while let Some(node) = nodes.pop() {
            observe(node);
            // A grouping set repeats columns that the keys of its GROUP BY read.
            if !matches!(node, Node::GroupingSet(_)) {
                node.visit_fields(&mut Visitor {
                    nodes: Some(&mut nodes),
                    columns: Some(&mut columns),
                });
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
        let mut nodes = Vec::new();
        let mut next = Some(self.as_node_mut());
        while let Some(mut node) = next {
            f(&mut node);
            let first_child = nodes.len();
            node.children(&mut nodes);
            nodes[first_child..].reverse();
            next = nodes.pop();
        }
    }

    /// Rewrites the column ids by an injective mapping, but not in the bodies of catalog functions.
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
