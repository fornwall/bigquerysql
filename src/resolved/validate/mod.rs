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
use crate::resolved::{
    AggregateBase, Expr, OutputColumn, RecursiveScan, ResolvedColumn, Statement,
};
use crate::types::{Collation, CollationName, Type};
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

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

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct IdSet(Vec<usize>);

impl IdSet {
    fn from_columns(columns: &[ResolvedColumn]) -> IdSet {
        IdSet::of(columns.iter().map(|c| c.id))
    }

    fn of(ids: impl Iterator<Item = usize>) -> IdSet {
        let mut v: Vec<usize> = ids.collect();
        v.sort_unstable();
        v.dedup();
        IdSet(v)
    }

    fn union_of(a: &[ResolvedColumn], b: &[ResolvedColumn]) -> IdSet {
        IdSet::of(a.iter().chain(b).map(|c| c.id))
    }

    fn contains(&self, id: usize) -> bool {
        self.0.binary_search(&id).is_ok()
    }

    fn insert(&mut self, id: usize) {
        match self.0.binary_search(&id) {
            Ok(_) => {}
            Err(at) => self.0.insert(at, id),
        }
    }
}

#[derive(Clone, Default)]
struct Ctx<'a> {
    visible: Rc<IdSet>,
    params: Rc<IdSet>,
    recursive_scan: Option<&'a RecursiveScan>,
    graph_input: Option<&'a [ResolvedColumn]>,
}

impl<'a> Ctx<'a> {
    fn with_visible(&self, visible: IdSet) -> Ctx<'a> {
        self.with_visible_shared(Rc::new(visible))
    }

    fn with_visible_shared(&self, visible: Rc<IdSet>) -> Ctx<'a> {
        Ctx {
            visible,
            params: Rc::clone(&self.params),
            ..*self
        }
    }

    fn with_params(&self, params: IdSet) -> Ctx<'a> {
        Ctx {
            visible: Rc::default(),
            params: Rc::new(params),
            ..*self
        }
    }
}

struct Validator<'stmt> {
    introduced: HashMap<usize, &'stmt ResolvedColumn>,
    with_entries: HashMap<&'stmt str, &'stmt [ResolvedColumn]>,
    catalog_property_positions: Vec<usize>,
    aggregate_positions: Vec<usize>,
    analytic_positions: Vec<usize>,
    out: Vec<Violation>,
    #[cfg(test)]
    walked: Vec<(&'static str, *const ())>,
}

impl<'stmt> Validator<'stmt> {
    fn run(stmt: &'stmt Statement) -> Self {
        let mut v = Validator {
            introduced: HashMap::new(),
            with_entries: HashMap::new(),
            catalog_property_positions: Vec::new(),
            aggregate_positions: Vec::new(),
            analytic_positions: Vec::new(),
            out: Vec::new(),
            #[cfg(test)]
            walked: Vec::new(),
        };
        v.collect_introductions(stmt);
        v.walk(stmt);
        v
    }

    fn report(&mut self, kind: ViolationKind, node: &'static str, detail: impl Into<String>) {
        self.out.push(Violation {
            kind,
            node,
            detail: detail.into(),
        });
    }

    fn report_if<D: Into<String>>(
        &mut self,
        bad: bool,
        kind: ViolationKind,
        node: &'static str,
        detail: impl FnOnce() -> D,
    ) {
        if bad {
            self.report(kind, node, detail());
        }
    }

    fn introduce(&mut self, node: &'static str, columns: &'stmt [ResolvedColumn]) {
        for column in columns {
            self.introduce_one(node, column);
        }
    }

    fn introduce_one(&mut self, node: &'static str, column: &'stmt ResolvedColumn) {
        self.check_collation(node, &column.ty, &column.collation);
        if let Some(previous) = self.introduced.insert(column.id, column) {
            self.report(
                ViolationKind::DuplicateColumnId,
                node,
                format!(
                    "column id #{} minted twice: {}.{} and {}.{}",
                    column.id, previous.table_name, previous.name, column.table_name, column.name,
                ),
            );
        }
    }

    fn check_expr_type(
        &mut self,
        node: &'static str,
        field: &str,
        expr: &Expr,
        expected: &Type,
    ) -> bool {
        if expr.ty().equals(expected) {
            return true;
        }
        self.report(
            ViolationKind::TypeMismatch,
            node,
            format!(
                "{field} has type {}, not {}",
                expr.ty().debug_string(),
                expected.debug_string()
            ),
        );
        false
    }

    fn check_type(&mut self, node: &'static str, column: &ResolvedColumn) {
        let Some(minted) = self.introduced.get(&column.id) else {
            return;
        };
        let disagreeing_type = (minted.ty != column.ty).then(|| {
            format!(
                "column {} was minted as {} and occurs here as {}",
                Named(column),
                minted.ty.debug_string(),
                column.ty.debug_string(),
            )
        });
        let disagreeing_collation = (minted.collation != column.collation).then(|| {
            let (want, got) = (&minted.collation, &column.collation);
            format!(
                "column {} was minted with {want:?} and occurs here with {got:?}",
                Named(column),
            )
        });
        if let Some(detail) = disagreeing_type {
            self.report(ViolationKind::InconsistentColumnType, node, detail);
        }
        if let Some(detail) = disagreeing_collation {
            self.report(ViolationKind::InconsistentColumnCollation, node, detail);
        }
    }

    fn check_collation<A: Annotating>(&mut self, node: &'static str, ty: &Type, annotation: &A) {
        if !annotation.annotates(ty) {
            self.report(
                ViolationKind::TypeMismatch,
                node,
                format!(
                    "{} {annotation:?} cannot annotate type {}",
                    A::NOUN,
                    ty.debug_string()
                ),
            );
        }
    }

    fn check_exposed(&mut self, node: &'static str, column_list: &[ResolvedColumn], from: &IdSet) {
        for c in column_list {
            self.check_type(node, c);
            if !from.contains(c.id) {
                self.report(
                    ViolationKind::ColumnNotProduced,
                    node,
                    format!(
                        "exposes {}, which neither its input produces nor it computes",
                        Named(c),
                    ),
                );
            }
        }
    }

    fn check_output_columns(
        &mut self,
        node: &'static str,
        outputs: &[OutputColumn],
        produced: &IdSet,
    ) {
        for output in outputs {
            self.check_type("OutputColumn", &output.column);
            if !produced.contains(output.column.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    node,
                    format!(
                        "output column {} names {}, which the query does not produce",
                        output.name,
                        Named(&output.column),
                    ),
                );
            }
        }
    }

    fn check_value_table_output(&mut self, node: &'static str, outputs: &[OutputColumn]) {
        let [only] = outputs else {
            self.report(
                ViolationKind::ValueTableShape,
                node,
                format!(
                    "a value table produces exactly one output column; this one has {}",
                    outputs.len()
                ),
            );
            return;
        };
        if !only.name.starts_with('$') {
            self.report(
                ViolationKind::ValueTableShape,
                node,
                format!(
                    "a value table's output column is anonymous; this one is named {}",
                    only.name
                ),
            );
        }
    }

    fn check_len(
        &mut self,
        node: &'static str,
        left: &str,
        left_len: usize,
        right: &str,
        right_len: usize,
    ) {
        self.report_if(
            left_len != right_len,
            ViolationKind::LengthMismatch,
            node,
            || format!("{left} has {left_len} entries and {right} has {right_len}"),
        );
    }
}

fn aggregate_output_ids(base: &AggregateBase) -> IdSet {
    IdSet::of(
        base.group_by_list
            .iter()
            .chain(&base.aggregate_list)
            .map(|cc| cc.column.id)
            .chain(
                base.grouping_call_list
                    .iter()
                    .map(|call| call.output_column.id),
            ),
    )
}

trait Annotating: std::fmt::Debug {
    const NOUN: &'static str;

    fn annotates(&self, ty: &Type) -> bool;
}

impl Annotating for Collation {
    const NOUN: &'static str = "collation";

    fn annotates(&self, ty: &Type) -> bool {
        self.is_compatible_with(ty)
    }
}

impl Annotating for CollationName {
    const NOUN: &'static str = "collation name";

    fn annotates(&self, ty: &Type) -> bool {
        self.is_compatible_with(ty)
    }
}

fn address(expr: &Expr) -> usize {
    std::ptr::from_ref(expr) as usize
}

fn field_path_root(expr: &Expr) -> Option<&ResolvedColumn> {
    match expr {
        Expr::ColumnRef { column, .. } => Some(column),
        Expr::GetStructField { expr, .. }
        | Expr::GetProtoField { expr, .. }
        | Expr::GetJsonField { expr, .. } => field_path_root(expr),
        Expr::Literal { .. }
        | Expr::CatalogColumnRef { .. }
        | Expr::ArgumentRef { .. }
        | Expr::FunctionCall { .. }
        | Expr::AggregateFunctionCall(_)
        | Expr::ArrayAggregate(_)
        | Expr::AnalyticFunctionCall(_)
        | Expr::Parameter { .. }
        | Expr::Constant { .. }
        | Expr::SystemVariable { .. }
        | Expr::Cast { .. }
        | Expr::MakeStruct { .. }
        | Expr::MakeProto { .. }
        | Expr::SubqueryExpr(_)
        | Expr::WithExpr(_)
        | Expr::GraphGetElementProperty(_) => None,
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
                 refuses a non-STRING before a `ColumnAnnotations` exists, so only a perturbation \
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
