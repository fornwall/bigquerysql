//! Structural checks of a resolved tree.
//!
//! [`validate`] walks a [`Statement`] and describes each broken invariant: a column read outside
//! its scope, an expression whose type disagrees with its context, parallel lists of different
//! lengths, and similar.
//!
//! ```
//! use bigquerysql::resolved::validate::validate;
//! use bigquerysql::{SimpleCatalog, analyze};
//!
//! let analysis = analyze("SELECT 1 AS x", &SimpleCatalog::new())?;
//! assert!(validate(analysis.statement()).is_empty());
//! # Ok::<(), bigquerysql::Error>(())
//! ```

use crate::hash::{FastMap, FastSet};
use crate::resolved::dump::ColumnName;
use crate::resolved::visit::Node;
use crate::resolved::{Expr, OutputColumn, RecursiveScan, ResolvedColumn, Statement};
use crate::types::{Collation, CollationName, Type};
use std::fmt;
use std::rc::Rc;

/// Reports what is wrong for each listed condition that holds:
/// `report! { self, if condition => "what is wrong: {}", argument }`.
macro_rules! report {
    ($validator:ident, $( $(if $broken:expr =>)? $detail:literal $(, $arg:expr)* );+ $(;)?) => {{
        $( report!(@one [$($broken)?] $validator.report(format_args!($detail $(, $arg)*))); )+
    }};
    (@one [] $report:expr) => { $report };
    (@one [$broken:expr] $report:expr) => { if $broken { $report } };
}

/// Reports two parallel lists of different lengths:
/// `check_len! { self, "first_list": first, "second_list": second }`.
macro_rules! check_len {
    ($validator:ident, $left_name:literal: $left:expr, $right_name:literal: $right:expr) => {{
        let (left, right) = ($left.len(), $right.len());
        report! { $validator, if left != right =>
            "{} has {left} entries and {} has {right}",
            format_args!($left_name), format_args!($right_name);
        }
    }};
}

mod calls;
mod ddl;
mod expressions;
mod graph;
mod scans;
mod statements;
mod subquery;
mod traversal;

/// Checks resolved-tree invariants and describes all violations found, each after the kind of
/// node that has it.
///
/// An empty result confirms the checked invariants, not SQL validity or engine support.
/// Function calls are checked for argument counts, unambiguous argument types and the
/// fixed required arguments of builtin signatures, except `ERROR` calls typed by their
/// context. The checks do not repeat overload resolution or BigQuery's semantic rules.
pub fn validate(stmt: &Statement) -> Vec<String> {
    Validator::run(stmt).out
}

#[cfg(test)]
pub(crate) fn walked_nodes(stmt: &Statement) -> Vec<(&'static str, *const ())> {
    Validator::run(stmt).walked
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
    defined: FastMap<usize, &'stmt ResolvedColumn>,
    with_entries: FastMap<&'stmt str, &'stmt [ResolvedColumn]>,
    /// The expressions in a position that takes one of the kind.
    measure_properties: FastSet<*const Expr>,
    aggregate_calls: FastSet<*const Expr>,
    analytic_calls: FastSet<*const Expr>,
    /// The node being checked.
    node: Option<Node<'stmt>>,
    out: Vec<String>,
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

    fn report(&mut self, detail: fmt::Arguments<'_>) {
        let (kind, suffix) = self.node.map_or_default(Node::label);
        self.out.push(format!("{kind}{suffix}: {detail}"));
    }

    /// Records the columns `node` defines.
    fn define(&mut self, columns: impl IntoIterator<Item = &'stmt ResolvedColumn>) {
        for column in columns {
            self.check_collation(&column.ty, &column.collation);
            if let Some(previous) = self.defined.insert(column.id, column) {
                report! { self,
                    "{} was already defined as {}", ColumnName(column), ColumnName(previous);
                }
            }
        }
    }

    fn check_expr_type(&mut self, field: &str, expr: &Expr, expected: &Type) {
        report! { self,
            if !expr.ty().equals(expected) => "{field} has type {}, not {expected}", expr.ty();
        }
    }

    fn check_column_type(&mut self, field: &str, column: &ResolvedColumn, expected: &Type) {
        self.check_type(column);
        report! { self,
            if column.ty != *expected =>
                "{field} {} has type {}, not {expected}", ColumnName(column), column.ty;
        }
    }

    /// Checks an occurrence of a column against its definition.
    fn check_type(&mut self, column: &ResolvedColumn) {
        let Some(defined) = self.defined.get(&column.id) else {
            return;
        };
        let (ty, collation) = (&defined.ty, &defined.collation);
        report! { self,
            if *ty != column.ty =>
                "column {} is defined as {ty} and occurs here as {}", ColumnName(column), column.ty;
            if *collation != column.collation =>
                "column {} is defined with {collation:?} and occurs here with {:?}",
                ColumnName(column), column.collation;
        }
    }

    fn check_types(&mut self, columns: &[ResolvedColumn]) {
        for column in columns {
            self.check_type(column);
        }
    }

    fn check_collation(&mut self, ty: &Type, collation: &Collation) {
        report! { self,
            if !collation.is_compatible_with(ty) =>
                "collation {collation:?} cannot annotate type {ty}";
        }
    }

    fn check_collation_name(&mut self, ty: &Type, name: &CollationName) {
        report! { self,
            if !name.is_compatible_with(ty) => "collation name {name:?} cannot annotate type {ty}";
        }
    }

    fn check_exposed(&mut self, column_list: &[ResolvedColumn], from: &IdSet) {
        for column in column_list {
            self.check_type(column);
            report! { self,
                if !from.contains(column.id) =>
                    "exposes {}, which neither its input produces nor it computes", ColumnName(column);
            }
        }
    }

    fn check_output_columns(&mut self, outputs: &[OutputColumn], produced: &IdSet) {
        for OutputColumn { name, column } in outputs {
            self.check_type(column);
            report! { self,
                if !produced.contains(column.id) =>
                    "output column {name} names {}, which the query does not produce", ColumnName(column);
            }
        }
    }

    fn check_value_table_output(&mut self, outputs: &[OutputColumn]) {
        match outputs {
            [OutputColumn { name, .. }] => report! { self,
                if !name.starts_with('$') =>
                    "a value table's output column is anonymous; this one is named {name}";
            },
            _ => report! { self,
                "a value table produces exactly one output column; this one has {}", outputs.len();
            },
        }
    }
}

/// The column a chain of field accesses starts from.
fn field_path_root(mut expr: &Expr) -> Option<&ResolvedColumn> {
    while let Expr::GetStructField { expr: input, .. } | Expr::GetJsonField { expr: input, .. } =
        expr
    {
        expr = input;
    }
    match expr {
        Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}
