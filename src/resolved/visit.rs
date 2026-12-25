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
use super::tree_types::{Field, Fields, Visitor, VisitorMut};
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

            fn visit_fields(self, visitor: &mut impl Visitor<'a>) {
                // A table scan is a node of its own only as a statement's target.
                if let Node::Scan(Scan::Table(table)) = self {
                    return table.visit_fields(visitor);
                }
                match self {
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

            fn visit_fields(self, visitor: &mut impl VisitorMut<'a>) {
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

                fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
                    visitor.node(Node::$ty(self));
                }

                fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
                    visitor.node(NodeMut::$ty(self));
                }

                fn visit_slice<'a, V: Visitor<'a>>(slice: &'a [Self], visitor: &mut V) {
                    visitor.nodes(slice.iter().map(Node::$ty));
                }

                fn visit_slice_mut<'a, V: VisitorMut<'a>>(slice: &'a mut [Self], visitor: &mut V) {
                    visitor.nodes(slice.iter_mut().map(NodeMut::$ty));
                }
            }
        )*
    };
}

nodes! {
    Statement, QueryStmt, InsertStmt, DeleteStmt, UpdateStmt, MergeStmt, TruncateStmt,
    MergeWhen, InsertRow, DmlValue, UpdateItem, CreateTableStmt,
    CreateTableAsSelectStmt, CreateExternalTableStmt, WithPartitionColumns, CreateModelStmt,
    CreateModelAliasedQuery, Connection, CreateViewStmt, CreateMaterializedViewStmt,
    CreateSnapshotTableStmt, CreateSchemaStmt, CreateEntityStmt, AlterEntityStmt,
    CreateIndexStmt, IndexItem, AlterIndexStmt, DropIndexStmt, ExportDataStmt, ExportModelStmt,
    LoadDataStmt, CreateConnectionStmt, CreateExternalSchemaStmt, UndropStmt,
    CreateFunctionStmt, CreateTableFunctionStmt, CreateProcedureStmt, CreatePropertyGraphStmt,
    GraphElementTable, GraphNodeTableReference, GraphElementLabel, GraphPropertyDeclaration,
    GraphPropertyDefinition, CreateRowAccessPolicyStmt, DropStmt, DropFunctionStmt,
    DropTableFunctionStmt, DropMaterializedViewStmt, DropSnapshotTableStmt,
    DropRowAccessPolicyStmt, GrantOrRevokeStmt, Privilege, ObjectUnit, AlterObjectStmt,
    AlterTableSetOptionsStmt, AssertStmt, CallStmt, CallArgument, BeginStmt, CommitStmt,
    RollbackStmt, AlterAction, ColumnDefinition, ColumnDefaultValue, ColumnAnnotations,
    PrimaryKey, ForeignKey, ResolvedOption, OutputColumn, Scan, TableScan, TvfArgument,
    WithEntry, SetOperationItem, ComputedColumn, GroupingCall, GroupingSet,
    GroupingSetMultiColumn, PivotColumn, UnpivotArg, OrderByItem, AnalyticFunctionGroup,
    MatchRecognizeVariableDefinition, MeasureGroup, MatchRecognizePatternExpr, Expr,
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

            fn visit<'a, V: Visitor<'a>>(&'a self, visitor: &mut V) {
                self.visit_fields(visitor);
            }

            fn visit_mut<'a, V: VisitorMut<'a>>(&'a mut self, visitor: &mut V) {
                self.visit_fields_mut(visitor);
            }
        }
    )*};
}

node_parts! {
    LikeTable, CastFormat, RelationArgumentScan, AggregateBase, CreateTableBase,
    CreateViewBase, AddConstraintAction, AddColumnAction, AlterColumnSetDataTypeAction,
    AlterColumnSetDefaultAction, IdentityColumn, Constraint, InsertSource, TvfScan, RelationArgument,
    ArrayScan, SampleScan, FilterScan, ProjectScan, AggregateScan,
    PrivacyAggregateScan, PivotScan, PivotExpr,
    PivotForExpr, UnpivotScan, AnalyticScan, MatchRecognizeScan, OrderByScan,
    LimitOffsetScan, JoinScan, SetOperationScan, RecursiveScan, RecursiveRefScan, WithScan,
    WithRefScan, GraphRefScan, GraphPatternScan, GraphNodeScan, GraphEdgeScan, GraphPathScan,
    GraphPathPatternQuantifier, GraphLinearScan, GraphTableScan,
    GraphCallScan, WindowPartitioning, WindowOrdering, AggregateCall, AggregateGrouping,
    AnalyticCall, AggregateHavingModifier, WindowFrame, WindowFrameExpr,
    SubqueryExpr, WithExpr, ArrayAggregate, GraphGetElementProperty, KeyColumnRef,
    GraphLabelExpr, GraphMakeArrayVariable, FunctionSignature,
    FunctionSignatureArgument, ProcedureSignature, ProcedureSignatureArgument,
    TableValuedFunctionIdentity, GraphExpandCall, GraphExpandJoin,
    GraphExpandJoinKey,
}

/// Collects the child nodes.
impl<'a> Visitor<'a> for Vec<Node<'a>> {
    // Out of line: inlined, growing the list takes 60 to 200 bytes at each of the hundreds of
    // fields.
    #[inline(never)]
    fn node(&mut self, node: Node<'a>) {
        self.push(node);
    }

    #[inline(never)]
    fn nodes(&mut self, nodes: impl Iterator<Item = Node<'a>>) {
        self.extend(nodes);
    }
}

/// Passes on the child nodes. One closure type for all, as each takes 20 kB of code.
impl<'a> Visitor<'a> for &mut dyn FnMut(Node<'a>) {
    fn node(&mut self, node: Node<'a>) {
        self(node);
    }
}

/// Collects the child nodes.
impl<'a> VisitorMut<'a> for Vec<NodeMut<'a>> {
    #[inline(never)]
    fn node(&mut self, node: NodeMut<'a>) {
        self.push(node);
    }

    #[inline(never)]
    fn nodes(&mut self, nodes: impl Iterator<Item = NodeMut<'a>>) {
        self.extend(nodes);
    }
}

/// Collects the columns read.
impl<'a> Visitor<'a> for Vec<&'a ResolvedColumn> {
    fn read_column(&mut self, column: &'a ResolvedColumn) {
        self.push(column);
    }
}

/// Collects the child nodes and passes on the columns read.
struct ReadColumns<'a, F> {
    nodes: Vec<Node<'a>>,
    read: F,
}

impl<'a, F: FnMut(&'a ResolvedColumn)> Visitor<'a> for ReadColumns<'a, F> {
    fn node(&mut self, node: Node<'a>) {
        self.nodes.node(node);
    }

    fn nodes(&mut self, nodes: impl Iterator<Item = Node<'a>>) {
        self.nodes.nodes(nodes);
    }

    fn read_column(&mut self, column: &'a ResolvedColumn) {
        (self.read)(column);
    }
}

/// Collects the child nodes and passes on every column, read or produced.
struct ColumnsMut<'a, F> {
    nodes: Vec<NodeMut<'a>>,
    change: F,
}

impl<'a, F: FnMut(&mut ResolvedColumn)> VisitorMut<'a> for ColumnsMut<'a, F> {
    fn node(&mut self, node: NodeMut<'a>) {
        self.nodes.push(node);
    }

    fn column(&mut self, column: &'a mut ResolvedColumn) {
        (self.change)(column);
    }
}

impl<'a> Node<'a> {
    /// Appends this node's direct children to `out`, in field order.
    pub fn children(self, out: &mut Vec<Node<'a>>) {
        self.visit_fields(out);
    }

    /// Pushes what `entry` makes of this node's direct children, so that the first is on top.
    pub(crate) fn push_children<T>(
        self,
        stack: &mut Vec<T>,
        mut entry: impl FnMut(Node<'a>) -> Option<T>,
    ) {
        let from = stack.len();
        let mut push: &mut dyn FnMut(Node<'a>) = &mut |child| stack.extend(entry(child));
        self.visit_fields(&mut push);
        stack[from..].reverse();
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

    /// Appends the columns this node itself reads, not those its child nodes read.
    ///
    /// Call it on each of a tree's [`descendants`](Self::descendants) to
    /// collect every column the tree reads.
    pub fn referenced_columns(self, out: &mut Vec<&'a ResolvedColumn>) {
        self.visit_fields(out);
    }

    /// Calls `read` with each column this node and its descendants read, in no particular order.
    pub(crate) fn for_each_column_read(self, read: impl FnMut(&'a ResolvedColumn)) {
        let nodes = Vec::with_capacity(16);
        let mut visitor = ReadColumns { nodes, read };
        visitor.nodes.push(self);
        while let Some(node) = visitor.nodes.pop() {
            // A grouping set repeats columns that the keys of its GROUP BY read.
            if !matches!(node, Node::GroupingSet(_)) {
                node.visit_fields(&mut visitor);
            }
        }
    }
}

impl<'a> NodeMut<'a> {
    /// Appends this node's direct children to `out`, in field order.
    pub fn children(self, out: &mut Vec<NodeMut<'a>>) {
        self.visit_fields(out);
    }

    /// Visits this node before its children, traversing children after the callback mutates it.
    pub(crate) fn for_each_mut(self, mut f: impl FnMut(&mut NodeMut<'_>)) {
        let mut stack = Vec::with_capacity(16);
        stack.push(self);
        while let Some(mut node) = stack.pop() {
            f(&mut node);
            let from = stack.len();
            node.children(&mut stack);
            stack[from..].reverse();
        }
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
    fn for_each_node_mut(&mut self, f: impl FnMut(&mut NodeMut<'_>))
    where
        Self: Sized,
    {
        self.as_node_mut().for_each_mut(f);
    }

    /// Rewrites column identities throughout a tree, including the definitions and references
    /// in its nested queries. The mapping must be consistent and injective; opaque catalog
    /// function bodies are unchanged.
    fn map_column_ids(&mut self, mut map: impl FnMut(usize) -> usize)
    where
        Self: Sized,
    {
        for_each_column_mut(self.as_node_mut(), |column| column.id = map(column.id));
    }
}

/// Visits the columns in all fields of `root` and its descendants, those of nested queries and
/// those that a node produces included.
pub(crate) fn for_each_column_mut(root: NodeMut<'_>, change: impl FnMut(&mut ResolvedColumn)) {
    let nodes = vec![root];
    let mut visitor = ColumnsMut { nodes, change };
    while let Some(node) = visitor.nodes.pop() {
        let first_child = visitor.nodes.len();
        node.visit_fields(&mut visitor);
        visitor.nodes[first_child..].reverse();
    }
}
