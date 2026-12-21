//! Structural checks of a resolved tree.
//!
//! [`validate`] walks a [`Statement`] and reports each broken invariant as a
//! [`Violation`]: a column read outside its scope, an expression whose type
//! disagrees with its context, parallel lists of different lengths, and
//! similar.
//!
//! ```
//! use bigquerysql::resolved::validate::validate;
//! use bigquerysql::{SimpleCatalog, analyze};
//!
//! let analysis = analyze("SELECT 1 AS x", &SimpleCatalog::new())?;
//! assert_eq!(validate(analysis.statement()), []);
//! # Ok::<(), bigquerysql::Error>(())
//! ```

use crate::labelled_enum::labelled_enum;
use crate::resolved::{Expr, OutputColumn, RecursiveScan, ResolvedColumn, Statement};
use crate::types::{Collation, CollationName, Type};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

/// Reports each listed violation whose condition holds:
/// `report! { self, "NodeName", Kind if condition => "what is wrong: {}", arg; }`.
macro_rules! report {
    ($validator:ident, $node:expr, $( $kind:ident $(if $broken:expr)? => $detail:literal $(, $arg:expr)* );+ $(;)?) => {{
        $( report!(@one [$($broken)?] $validator.report(ViolationKind::$kind, $node, format!($detail $(, $arg)*))); )+
    }};
    (@one [] $report:expr) => { $report };
    (@one [$broken:expr] $report:expr) => { if $broken { $report } };
}

/// Reports two parallel lists of different lengths:
/// `check_len! { self, "NodeName", "first_list": first, "second_list": second }`.
macro_rules! check_len {
    ($validator:ident, $node:expr, $left_name:literal: $left:expr, $right_name:literal: $right:expr) => {{
        let (left, right) = ($left.len(), $right.len());
        report! { $validator, $node,
            LengthMismatch if left != right =>
                "{} has {left} entries and {} has {right}", format_args!($left_name), format_args!($right_name);
        }
    }};
}

#[cfg(test)]
mod array_aggregate_tests;
mod calls;
mod ddl;
mod expressions;
mod graph;
mod scans;
mod statements;
mod subquery;
#[cfg(test)]
pub(super) mod test_support;
mod traversal;

/// Checks resolved-tree invariants and returns all violations found.
///
/// An empty result confirms the checked invariants, not SQL validity or engine support.
/// Function calls are checked for argument counts, unambiguous argument types and the
/// fixed required arguments of builtin signatures, except `ERROR` calls typed by their
/// context. The checks do not repeat overload resolution or BigQuery's semantic rules.
pub fn validate(stmt: &Statement) -> Vec<Violation> {
    Validator::run(stmt).out
}

#[cfg(test)]
pub(crate) fn walked_nodes(stmt: &Statement) -> Vec<(&'static str, *const ())> {
    Validator::run(stmt).walked
}

/// A resolved-tree invariant violation and the node where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The invariant broken.
    pub kind: ViolationKind,
    /// The kind of node where it was found, such as `FilterScan`.
    pub node: &'static str,
    /// What is wrong, in prose.
    pub detail: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}: {}", self.kind.label(), self.node, self.detail)
    }
}

labelled_enum! {
    /// The structural or semantic invariant violated by a resolved node.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum ViolationKind {
        /// A column read where no input or enclosing scope provides it.
        ColumnNotVisible => "column not visible",
        /// A column a node outputs or uses that its input does not produce.
        ColumnNotProduced => "column not produced",
        /// Two columns defined with the same id.
        DuplicateColumnId => "duplicate column id",
        /// A table definition that names the same column twice.
        DuplicateColumnName => "duplicate column name",
        /// A column whose type disagrees with what defines or consumes it.
        InconsistentColumnType => "inconsistent column type",
        /// A column whose collation disagrees with what defines or consumes it.
        InconsistentColumnCollation => "inconsistent column collation",
        /// An expression whose type disagrees with its context.
        TypeMismatch => "type mismatch",
        /// A literal whose value does not match its type.
        LiteralValueMismatch => "literal value mismatch",
        /// Parallel lists of different lengths.
        LengthMismatch => "length mismatch",
        /// A table or table-valued function column index that is out of range
        /// or disagrees with the column it selects.
        TableIndexMismatch => "table index mismatch",
        /// A `WITH` entry or reference that disagrees with its definition.
        BadWithReference => "bad WITH reference",
        /// A recursive reference that disagrees with its recursive scan.
        BadRecursiveReference => "bad recursive reference",
        /// A property graph element, label or property that is missing or
        /// inconsistent.
        BadGraphReference => "bad graph reference",
        /// An aggregate call or aggregate argument outside an aggregation.
        MisplacedAggregate => "misplaced aggregate call",
        /// An analytic call outside an analytic scan's function list.
        MisplacedAnalytic => "misplaced analytic call",
        /// A malformed option or hint.
        InvalidOption => "invalid option",
        /// A window frame whose bounds are out of order or of the wrong kind.
        BadWindowFrame => "bad window frame",
        /// A subquery's correlated columns out of id order.
        UnorderedParameterList => "unordered parameter list",
        /// A value table query without exactly one anonymous output column.
        ValueTableShape => "value table shape",
        /// An `ALTER` action the object kind does not admit, or one that
        /// conflicts with another action.
        MalformedAlterAction => "malformed alter action",
        /// A field path or index key that does not reference a column.
        MalformedFieldPath => "malformed field path",
        /// Fields whose presence or values contradict each other.
        ContradictoryStatementModifiers => "contradictory statement modifiers",
        /// A `CLONE` or `COPY` source that is not a table read.
        MalformedCloneSource => "malformed clone source",
        /// A body or expression whose written SQL text is missing.
        UnrecordedWrittenSql => "unrecorded written SQL",
        /// A node whose source position is missing or unexpected.
        MissingParseLocation => "missing parse location",
        /// An entity or object type BigQuery does not have.
        UnknownEntityType => "unknown entity type",
        /// A `FOR SYSTEM_TIME AS OF` expression that is not constant.
        NonConstantSnapshot => "non-constant snapshot",
        /// Change history bounds on a call that does not read change history,
        /// or missing from one that does.
        MisplacedHistoryBounds => "misplaced history bounds",
    }
    pub fn label(self) -> &'static str;
}

struct Named<'a>(&'a ResolvedColumn);

impl fmt::Display for Named<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{} ({}.{})", self.0.id, self.0.table_name, self.0.name)
    }
}

/// A sorted set of column ids, cheap to clone.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct IdSet(Rc<Vec<usize>>);

impl IdSet {
    fn of<'c>(columns: impl IntoIterator<Item = &'c ResolvedColumn>) -> IdSet {
        IdSet::default().with(columns)
    }

    /// The set with `columns` added.
    fn with<'c>(&self, columns: impl IntoIterator<Item = &'c ResolvedColumn>) -> IdSet {
        let mut ids = self.0.to_vec();
        ids.extend(columns.into_iter().map(|column| column.id));
        ids.sort_unstable();
        ids.dedup();
        IdSet(Rc::new(ids))
    }

    fn contains(&self, id: usize) -> bool {
        self.0.binary_search(&id).is_ok()
    }

    /// Adds `id` and returns whether it is new.
    fn insert(&mut self, id: usize) -> bool {
        let position = self.0.binary_search(&id);
        if let Err(at) = position {
            Rc::make_mut(&mut self.0).insert(at, id);
        }
        position.is_err()
    }
}

/// What the expressions of a node can refer to.
#[derive(Clone, Default)]
struct Scope<'a> {
    /// The columns the node's inputs produce.
    visible: IdSet,
    /// The columns the enclosing queries pass down.
    params: IdSet,
    recursive_scan: Option<&'a RecursiveScan>,
    /// The columns of the preceding operator of a linear graph query.
    graph_input: Option<&'a [ResolvedColumn]>,
}

impl Scope<'_> {
    fn with_visible(&self, visible: IdSet) -> Self {
        Scope {
            visible,
            ..self.clone()
        }
    }

    /// The scope inside a subquery that these columns are passed to.
    fn with_params(&self, params: IdSet) -> Self {
        Scope {
            visible: IdSet::default(),
            params,
            ..self.clone()
        }
    }
}

#[derive(Default)]
struct Validator<'stmt> {
    /// Each column by id, as its definition has it.
    defined: HashMap<usize, &'stmt ResolvedColumn>,
    with_entries: HashMap<&'stmt str, &'stmt [ResolvedColumn]>,
    /// The expressions in a position that takes one of the kind.
    measure_properties: HashSet<*const Expr>,
    aggregate_calls: HashSet<*const Expr>,
    analytic_calls: HashSet<*const Expr>,
    out: Vec<Violation>,
    #[cfg(test)]
    walked: Vec<(&'static str, *const ())>,
}

impl<'stmt> Validator<'stmt> {
    fn run(stmt: &'stmt Statement) -> Self {
        let mut validator = Validator::default();
        validator.collect_definitions(stmt);
        validator.walk(stmt);
        validator
    }

    fn report(&mut self, kind: ViolationKind, node: &'static str, detail: String) {
        self.out.push(Violation { kind, node, detail });
    }

    /// Records the columns `node` defines.
    fn define(
        &mut self,
        node: &'static str,
        columns: impl IntoIterator<Item = &'stmt ResolvedColumn>,
    ) {
        for column in columns {
            self.check_collation(node, &column.ty, &column.collation);
            if let Some(previous) = self.defined.insert(column.id, column) {
                report! { self, node,
                    DuplicateColumnId => "{} was already defined as {}",
                        Named(column), Named(previous);
                }
            }
        }
    }

    fn check_expr_type(&mut self, node: &'static str, field: &str, expr: &Expr, expected: &Type) {
        report! { self, node,
            TypeMismatch if !expr.ty().equals(expected) =>
                "{field} has type {}, not {expected}", expr.ty();
        }
    }

    fn check_column_type(
        &mut self,
        node: &'static str,
        field: &str,
        column: &ResolvedColumn,
        expected: &Type,
    ) {
        self.check_type(node, column);
        report! { self, node,
            TypeMismatch if column.ty != *expected =>
                "{field} {} has type {}, not {expected}", Named(column), column.ty;
        }
    }

    /// Checks an occurrence of a column against its definition.
    fn check_type(&mut self, node: &'static str, column: &ResolvedColumn) {
        let Some(defined) = self.defined.get(&column.id) else {
            return;
        };
        let (ty, collation) = (&defined.ty, &defined.collation);
        report! { self, node,
            InconsistentColumnType if *ty != column.ty =>
                "column {} was minted as {ty} and occurs here as {}", Named(column), column.ty;
            InconsistentColumnCollation if *collation != column.collation =>
                "column {} was minted with {collation:?} and occurs here with {:?}",
                Named(column), column.collation;
        }
    }

    fn check_types(&mut self, node: &'static str, columns: &[ResolvedColumn]) {
        for column in columns {
            self.check_type(node, column);
        }
    }

    fn check_collation(&mut self, node: &'static str, ty: &Type, collation: &Collation) {
        report! { self, node,
            TypeMismatch if !collation.is_compatible_with(ty) =>
                "collation {collation:?} cannot annotate type {ty}";
        }
    }

    fn check_collation_name(&mut self, node: &'static str, ty: &Type, name: &CollationName) {
        report! { self, node,
            TypeMismatch if !name.is_compatible_with(ty) =>
                "collation name {name:?} cannot annotate type {ty}";
        }
    }

    fn check_exposed(&mut self, node: &'static str, column_list: &[ResolvedColumn], from: &IdSet) {
        for column in column_list {
            self.check_type(node, column);
            report! { self, node,
                ColumnNotProduced if !from.contains(column.id) =>
                    "exposes {}, which neither its input produces nor it computes", Named(column);
            }
        }
    }

    fn check_output_columns(
        &mut self,
        node: &'static str,
        outputs: &[OutputColumn],
        produced: &IdSet,
    ) {
        for OutputColumn { name, column } in outputs {
            self.check_type("OutputColumn", column);
            report! { self, node,
                ColumnNotVisible if !produced.contains(column.id) =>
                    "output column {name} names {}, which the query does not produce", Named(column);
            }
        }
    }

    fn check_value_table_output(&mut self, node: &'static str, outputs: &[OutputColumn]) {
        match outputs {
            [OutputColumn { name, .. }] => report! { self, node,
                ValueTableShape if !name.starts_with('$') =>
                    "a value table's output column is anonymous; this one is named {name}";
            },
            _ => report! { self, node,
                ValueTableShape => "a value table produces exactly one output column; this one has {}",
                    outputs.len();
            },
        }
    }
}

/// The column a chain of field accesses starts from.
fn field_path_root(mut expr: &Expr) -> Option<&ResolvedColumn> {
    while let Expr::GetStructField { expr: input, .. }
    | Expr::GetProtoField { expr: input, .. }
    | Expr::GetJsonField { expr: input, .. } = expr
    {
        expr = input;
    }
    match expr {
        Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::{Named, ViolationKind, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{Expr, ProjectScan, QueryStmt, ResolvedColumn, Scan, Statement};
    use crate::types::{Collation, CollationName, Type};

    #[test]
    fn a_scan_exposing_a_column_it_cannot_produce_is_reported() {
        let stmt = perturbed!(
            "SELECT x FROM t",
            NodeMut::Scan(Scan::Project(p)) => p.column_list.push(fabricated(NOWHERE, Type::Int64))
        );
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotProduced));
    }

    #[test]
    fn a_column_occurrence_cannot_change_its_collation() {
        let stmt = perturbed!("SELECT label FROM t WHERE label = 'a'",
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => column.collation = Collation::UndCi);
        assert!(kinds(&stmt).contains(&ViolationKind::InconsistentColumnCollation));
    }

    #[test]
    fn a_written_collation_name_must_annotate_a_string() {
        for name in [CollationName::Empty, CollationName::UndCi] {
            let stmt = perturbed!(
                "CREATE TABLE ct (x INT64 NOT NULL)",
                NodeMut::ColumnAnnotations(annotations) => {
                    annotations.collation_name = name.clone();
                }
            );
            assert!(
                kinds(&stmt).contains(&ViolationKind::TypeMismatch),
                "a `COLLATE` written on an INT64 column is malformed for {name:?} too, even \
                 though the empty spec resolves to no collation at all; `resolve_column_collation` \
                 rejects a non-STRING before a `ColumnAnnotations` exists, so only a perturbation \
                 or an embedder reaches this arm"
            );
        }
    }

    #[test]
    fn one_id_minted_at_two_positions_is_reported() {
        let mut stmt = analyzed("SELECT 1 AS a, 2 AS b");
        let Statement::Query(QueryStmt {
            query: Scan::Project(ProjectScan { exprs, .. }),
            ..
        }) = &mut stmt
        else {
            panic!("expected a projection under a query");
        };
        exprs[1].column.id = exprs[0].column.id;
        assert!(kinds(&stmt).contains(&ViolationKind::DuplicateColumnId));
    }

    #[test]
    fn a_named_column_renders_its_id_then_its_table_then_its_name() {
        assert_eq!(
            Named(&ResolvedColumn::new(7, "orders", "total", Type::Int64)).to_string(),
            "#7 (orders.total)",
            "`Named`'s two string fields are adjacent and interchangeable to the compiler",
        );

        let stmt = perturbed!("SELECT x + 1 FROM t",
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => column.ty = Type::String);
        assert!(
            validate(&stmt).iter().any(|violation| violation.detail
                == "column #1 (t.x) was minted as INT64 and occurs here as STRING"),
            "the one call site read end to end, so a site handed the wrong column is visible",
        );
    }
}
