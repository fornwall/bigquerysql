//! The text of a resolved tree, made from the fields [`tree_types!`] lists.
//!
//! A node has a line: the field that holds it, its kind, and its own fields as `name=value`.
//! The nodes it holds follow on indented lines. An expression has no line of its own but
//! stands in that of its holder as `Kind(value, name=value)`, where a field that is always
//! present goes unnamed. A field left out holds its default, such as `false` or an empty list.
//!
//! [`tree_types!`]: super::tree_types::tree_types

use super::tree_types::{Field, Fields};
use super::visit::{Node, Visitable};
use super::*;
use crate::analyzer::tvf::{relation_schema_text, signature_text};
use crate::catalog::{self, TableValuedFunctionResult, TableValuedFunctionSignature};
use crate::{stable_sort, types};
use std::fmt::{self, Write as _};
use std::mem;

impl Statement {
    /// Renders the tree as indented text, with a line for each node but expressions.
    pub fn debug_string(&self) -> String {
        let mut dumper = Dumper {
            out: String::new(),
            depth: 0,
            pending: vec![(0, "", self.as_node())],
            is_enclosed: false,
        };
        while let Some((depth, name, node)) = dumper.pending.pop() {
            dumper.line(depth, name, node);
        }
        dumper.out
    }
}

impl Node<'_> {
    /// What the text of a tree calls the node, in two parts.
    pub(super) fn label(self) -> (&'static str, &'static str) {
        match self {
            Node::Statement(statement) => (statement.node_name(), ""),
            Node::Scan(_) => (self.variant(), "Scan"),
            Node::Expr(_) => (self.variant(), ""),
            _ => (self.kind(), ""),
        }
    }
}

/// Writes a tree. Every type of the tree calls these methods for each of its fields, so those
/// that are not generic stay out of line, which makes the code of a type a list of calls.
pub(super) struct Dumper<'a> {
    out: String,
    /// The depth of the line being written.
    depth: usize,
    /// The nodes still to be written, last first, each with its depth and the field holding it.
    pending: Vec<(usize, &'static str, Node<'a>)>,
    /// Whether the fields being written are between brackets.
    is_enclosed: bool,
}

impl<'a> Dumper<'a> {
    fn line(&mut self, depth: usize, name: &str, node: Node<'a>) {
        self.depth = depth;
        let (kind, suffix) = match node {
            Node::Scan(_) => node.label(),
            _ if name.is_empty() => node.label(),
            _ => (node.variant(), ""),
        };
        let _ = write!(self.out, "{:1$}", "", depth * 2);
        if !name.is_empty() {
            let separator = if kind.is_empty() { ":" } else { ": " };
            let _ = write!(self.out, "{name}{separator}");
        }
        let _ = write!(self.out, "{kind}{suffix}");
        let first_child = self.pending.len();
        node.write_fields(self);
        self.out.push('\n');
        // What a node computes comes before the scans it reads.
        let children = &mut self.pending[first_child..];
        children.reverse();
        stable_sort::sort_by_key(children, |(.., node)| !matches!(node, Node::Scan(_)));
    }

    /// The name to write for a field that is always present: none between brackets.
    pub(super) fn expected(&self, name: &'static str) -> &'static str {
        if self.is_enclosed { "" } else { name }
    }

    #[inline(never)]
    fn start_field(&mut self, name: &str) {
        if !self.is_enclosed {
            self.out.push(' ');
        } else if !self.out.ends_with(['(', '[']) {
            self.out.push_str(", ");
        }
        self.out.push_str(name);
        if !name.is_empty() {
            self.out.push('=');
        }
    }

    #[inline(never)]
    fn text(&mut self, name: &str, text: fmt::Arguments<'_>) {
        self.start_field(name);
        let _ = self.out.write_fmt(text);
    }

    /// Writes `kind` and, between brackets, what `write` does; a kind without content goes
    /// without brackets.
    fn enclose(&mut self, name: &str, kind: &str, write: impl FnOnce(&mut Self)) {
        let was_enclosed = self.open(name, kind, '(');
        write(self);
        if !kind.is_empty() && self.out.ends_with('(') {
            self.out.pop();
            self.is_enclosed = was_enclosed;
        } else {
            self.close(')', was_enclosed);
        }
    }

    #[inline(never)]
    fn open(&mut self, name: &str, kind: &str, bracket: char) -> bool {
        self.start_field(name);
        self.out.push_str(kind);
        self.out.push(bracket);
        mem::replace(&mut self.is_enclosed, true)
    }

    #[inline(never)]
    fn close(&mut self, bracket: char, was_enclosed: bool) {
        self.out.push(bracket);
        self.is_enclosed = was_enclosed;
    }

    #[inline(never)]
    pub(super) fn list<T: Field>(&mut self, name: &str, items: &'a [T]) {
        let was_enclosed = self.open(name, "", '[');
        items.iter().for_each(|item| item.write_item("", self));
        self.close(']', was_enclosed);
    }

    /// Writes a value that is neither a node nor a leaf.
    #[inline(never)]
    pub(super) fn part(&mut self, name: &str, value: &'a impl Fields) {
        if self.is_enclosed || value.variant().is_empty() {
            self.enclose(name, value.variant(), |d| value.write_fields(d));
        } else {
            self.text(name, format_args!("{}", value.variant()));
            value.write_fields(self);
        }
    }

    /// Writes a node named `inline_name` here, by calling `write_fields`, or `name` on a line of
    /// its own. Expressions nest without bound, and [`Node::write_fields`] would add a large
    /// frame for each.
    #[inline(never)]
    pub(super) fn node(
        &mut self,
        name: &'static str,
        inline_name: &str,
        node: Node<'a>,
        write_fields: &dyn Fn(&mut Self),
    ) {
        if self.has_line(node) {
            self.pending.push((self.depth + 1, name, node));
        } else {
            self.enclose(inline_name, node.variant(), write_fields);
        }
    }

    #[inline(never)]
    pub(super) fn nodes<T: Visitable + Field>(&mut self, name: &'static str, nodes: &'a [T]) {
        if nodes
            .first()
            .is_some_and(|node| self.has_line(node.as_node()))
        {
            nodes.iter().for_each(|node| node.write_item(name, self));
        } else {
            self.list(name, nodes);
        }
    }

    /// Whether a node has a line of its own here.
    fn has_line(&self, node: Node<'a>) -> bool {
        match node {
            Node::Scan(_) | Node::TableScan(_) => true,
            Node::Expr(_) | Node::GroupingSet(_) | Node::MatchRecognizePatternExpr(_) => false,
            _ => !self.is_enclosed,
        }
    }

    #[inline(never)]
    pub(super) fn column(&mut self, name: &str, column: &'a ResolvedColumn) {
        self.text(name, format_args!("{} {}", ColumnName(column), column.ty));
        column.collation.write("collation", self);
    }

    #[inline(never)]
    pub(super) fn columns(&mut self, name: &str, columns: &[ResolvedColumn]) {
        let was_enclosed = self.open(name, "", '[');
        for column in columns {
            self.text("", format_args!("{}", ColumnName(column)));
        }
        self.close(']', was_enclosed);
    }
}

/// Lists the field types that hold neither nodes nor columns, and the text of each. A field
/// that holds the value after `unless` is left out.
macro_rules! leaves {
    ($($ty:ty $(, unless $default:expr)? => |$value:ident| ($($text:tt)*);)*) => {$(
        impl Field for $ty {
            $(
                fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                    if *self != $default {
                        self.write_item(name, d);
                    }
                }
            )?

            fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
                let $value = self;
                d.text(name, format_args!($($text)*));
            }
        }
    )*};
}

/// Lists the enums written as the name of their variant. A field that holds the variant after
/// `unless` is left out.
macro_rules! enums {
    ($($ty:ident $(unless $default:ident)?),* $(,)?) => {
        leaves! { $( $ty $(, unless $ty::$default)? => |variant| ("{variant:?}"); )* }
    };
}

leaves! {
    u8 => |value| ("{value}");
    usize => |value| ("{value}");
    i64 => |value| ("{value}");
    crate::Span => |span| ("{span}");
    str => |text| ("{}", Quoted(text));
    String, unless "" => |text| ("{}", Quoted(text));
    Arc<str> => |text| ("{}", Quoted(text));
    &'static str => |name| ("{name}");
    Type => |ty| ("{ty}");
    types::TypeParameters, unless Self::Unspecified => |parameters| ("{}", parameters.to_sql());
    types::TypeParameterTree, unless Self::default() => |tree| ("{}", parameters_text(tree));
    Collation, unless Self::Unspecified => |collation| ("{}", collation_text(collation));
    types::CollationName, unless Self::Unspecified => |name| ("{:?}", name.spec().unwrap_or_default());
    types::CollationNameTree, unless Self::default() => |names| ("{}", collation_text(&names.collation()));
    OperationCollation, unless Self::default() => |collation| (
        "{}->{}",
        collation.operation().map_or_else(|| "_".to_owned(), collation_text),
        collation_text(collation.result()),
    );
    Function => |function| ("{function}");
    Value => |value| ("{value:?}");
    ParameterBinding => |binding| ("{}", match binding {
        ParameterBinding::Name(name) => format!("@{name}"),
        ParameterBinding::Position(position) => format!("?{position}"),
    });
    ParameterDeclaration, unless Self::Declared => |declaration| ("{declaration:?}");
    GraphPathCost => |cost| ("{}", cost.cost_supertype);
    Arc<dyn catalog::Table> => |table| ("{}", Quoted(&table.name));
    Arc<catalog::Constant> => |constant| ("{}", constant.name);
    Arc<catalog::PropertyGraph> => |graph| ("{}", graph.full_name());
    Arc<catalog::GraphElementTable> => |table| ("{}", table.full_name());
    Arc<catalog::GraphEdgeTable> => |table| ("{}", table.element.full_name());
    Arc<catalog::GraphElementLabel> => |label| ("{}", label.name);
    Arc<catalog::GraphPropertyDeclaration> => |property| ("{}", property.name);
    BuiltinTableValuedFunction => |function| ("{}", function.name());
    Arc<dyn catalog::TableValuedFunction> => |function| ("{}", function.name_path.join("."));
    TableValuedFunctionSignature => |signature| (
        "{} -> {}",
        signature_text("", &signature.arguments, true),
        match &signature.result {
            TableValuedFunctionResult::AnyRelation => "ANY TABLE".to_owned(),
            TableValuedFunctionResult::RelationWithSchema(columns) => relation_schema_text(columns),
        }
    );
}

enums! {
    AfterMatchSkipMode, AlterObject, ArgumentKind unless Scalar, AssignmentOp unless Assign,
    CreateMode unless CreateDefault,
    DeterminismLevel unless Unspecified, DropMode unless Unspecified, EdgeOrientation,
    ErrorMode unless DefaultErrorMode, FrameUnit, GeneratedMode unless Always, GraphLabelOp, GraphPathModeKind,
    GraphPathSearchPrefix, HavingModifierKind, IndexType, JoinType, LoadInsertionMode,
    MergeActionType, MergeMatchType, NodeSource, NullHandlingModifier unless DefaultNullHandling,
    NullOrderMode unless Unspecified, PrivacyMode, ProcedureParameterMode unless NotSet,
    RecursiveSetOperationType, RowPatternAnchor, RowPatternOp, SampleUnit,
    SchemaObjectKind,
    SetOperationColumnMatchMode unless ByPosition, SetOperationType,
    SqlSecurity unless Unspecified, SubqueryType, SystemProcedure, TransactionCommand,
}

// The dump leaves these out: they repeat the arguments and columns of their call or, as for
// `FloatLiteralId`, are equal in all trees.
impl Field for CallSignature {}
impl Field for FloatLiteralId {}
impl Field for catalog::Column {
    fn write_slice<'a>(_: &'a [Self], _: &'static str, _: &mut Dumper<'a>) {}
}

impl Field for catalog::GraphPropertyValue {
    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        match self {
            Self::InputColumn(index) => d.text(name, format_args!("InputColumn({index})")),
            Self::Expression(expr) => expr.write_item(name, d),
            Self::Measure(expr) => expr.write_item(name, d),
        }
    }
}

impl Field for bool {
    fn write<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        if *self {
            d.text("", format_args!("{name}"));
        }
    }

    fn write_item<'a>(&'a self, name: &'static str, d: &mut Dumper<'a>) {
        d.text(name, format_args!("{self}"));
    }
}

/// The parameters as SQL, or in brackets those of the element or fields.
fn parameters_text(tree: &types::TypeParameterTree) -> String {
    if tree.children.is_empty() {
        tree.parameters.to_sql()
    } else {
        list_text(tree.children.iter().map(parameters_text))
    }
}

/// The collation's name, or in brackets those of the element or fields.
fn collation_text(collation: &Collation) -> String {
    match collation {
        Collation::Children(children) => list_text(children.iter().map(collation_text)),
        _ => collation.scalar_name().unwrap_or("_").to_owned(),
    }
}

fn list_text(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

pub(super) struct ColumnName<'a>(pub(super) &'a ResolvedColumn);

impl fmt::Display for ColumnName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let column = self.0;
        write!(f, "{}.{}#{}", column.table_name, column.name, column.id)
    }
}

/// A name as it is, and any other text in quotes.
struct Quoted<'a>(&'a str);

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '-');
        if !self.0.is_empty() && self.0.chars().all(is_plain) {
            f.write_str(self.0)
        } else {
            write!(f, "{:?}", self.0)
        }
    }
}
