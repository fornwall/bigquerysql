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

use crate::analyzer::ColumnIdSet;
use crate::hash::{HashMap, HashSet};
use crate::resolved::dump::ColumnName;
use crate::resolved::visit::Node;
use crate::resolved::{Expr, RecursiveScan, ResolvedColumn, Statement};
use crate::types::{Collation, Type};
use std::cell::Cell;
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

mod expressions;
mod scans;
mod statements;
mod traversal;

/// Checks resolved-tree invariants and describes all violations found, each after the kind of
/// node that has it.
///
/// An empty result confirms the checked invariants, not SQL validity or engine support.
/// The checks do not repeat overload resolution, nor what BigQuery's rules allow a statement
/// to say.
pub fn validate(stmt: &Statement) -> Vec<String> {
    Validator::run(stmt).out
}

thread_local! {
    static IS_LEFT_OUT: Cell<bool> = const { Cell::new(false) };
}

/// Calls `measured` without the validation that a debug build makes after each analysis, for what
/// measures the analysis.
pub fn without_validation<T>(measured: impl FnOnce() -> T) -> T {
    let outer = IS_LEFT_OUT.replace(true);
    let result = measured();
    IS_LEFT_OUT.set(outer);
    result
}

/// Panics if the analysis of `sql` broke an invariant, in a debug build.
pub(crate) fn debug_assert_valid(stmt: &Statement, sql: &str) {
    if cfg!(debug_assertions) && !IS_LEFT_OUT.get() {
        assert_eq!(validate(stmt), [""; 0], "{sql}");
    }
}

#[cfg(test)]
pub(crate) fn walked_nodes(stmt: &Statement) -> Vec<(&'static str, *const ())> {
    Validator::run(stmt).walked
}

/// A set of column ids that is cheap to clone.
#[derive(Default, Clone)]
struct IdSet(Rc<ColumnIdSet>);

impl IdSet {
    fn of<'c>(columns: impl IntoIterator<Item = &'c ResolvedColumn>) -> IdSet {
        IdSet::default().with(columns)
    }

    /// The set with `columns` added.
    fn with<'c>(&self, columns: impl IntoIterator<Item = &'c ResolvedColumn>) -> IdSet {
        let mut ids = ColumnIdSet::clone(&self.0);
        ids.extend(columns.into_iter().map(|column| column.id));
        IdSet(Rc::new(ids))
    }

    fn contains(&self, id: usize) -> bool {
        self.0.contains(id)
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
    graph_input: &'a [ResolvedColumn],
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
    /// The aggregate and window function calls in a position that takes one.
    computed_calls: HashSet<*const Expr>,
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

    fn check_collation(&mut self, ty: &Type, collation: &Collation) {
        report! { self,
            if !collation.is_compatible_with(ty) =>
                "collation {collation:?} cannot annotate type {ty}";
        }
    }

    fn check_collation_name(&mut self, ty: &Type, name: Option<&str>) {
        report! { self,
            if name.is_some() && *ty != Type::String =>
                "collation name {name:?} cannot annotate type {ty}";
        }
    }

    /// Checks that a node reads only `columns` that `produced` holds.
    fn check_produced<'c>(
        &mut self,
        verb: &str,
        columns: impl IntoIterator<Item = &'c ResolvedColumn>,
        produced: &IdSet,
    ) {
        for column in columns {
            self.check_type(column);
            report! { self,
                if !produced.contains(column.id) =>
                    "{verb} {}, which is not in scope", ColumnName(column);
            }
        }
    }
}
