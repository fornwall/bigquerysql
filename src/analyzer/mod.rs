use crate::ascii::{AsciiCase as _, NameSet};
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::{self, Before};
use crate::bigquery::post_resolver::StatementUses;
use crate::bigquery::{not_supported, refuse};
use crate::catalog::{Catalog, CatalogError, UserDefinedFunction, path_segments};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::hash::HashMap;
use crate::lexer::keyword::to_identifier_literal;
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use crate::types::{Collation, StructField, Type};
use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

mod aggregate;
pub(crate) mod alter;
mod analytic;
mod array;
mod column_default;
mod connection;
mod constant_value;
mod data_movement;
pub(crate) mod ddl;
mod dml;
mod expr;
mod float_literals;
pub(crate) mod functions;
mod generated_column;
mod graph;
mod hint_or_option;
mod index;
mod join;
mod limit;
mod match_recognize;
mod order_by;
mod pipe;
mod privacy;
mod prune;
mod query;
pub(crate) mod request;
mod scope;
mod select;
mod set_op;
pub(crate) mod standalone;
mod statement;
mod table_op;
pub(crate) mod table_prefetch;
mod table_scan;
mod tablesample;
mod templated_function;
mod time_travel;
pub(crate) mod tvf;
mod type_parameters;
pub(crate) mod types;
mod undeclared;
mod value;
mod with;

pub(crate) use constant_value::known_value;
pub(crate) use ddl::is_constant_expression;
pub(crate) use expr::subquery::free_columns;
pub(crate) use functions::{FPE_KEY_TYPE, collation_debug};
pub(crate) use prune::{ColumnIdSet, referenced_column_ids};
pub(crate) use tvf::check_planned_builtin_tvf;
pub(crate) use types::is_untyped_null;

use aggregate::RowRead;
use aggregate::{Aggregation, PrivacyMode};
use analytic::AnalyticState;
use match_recognize::Navigation;
use order_by::{
    ORDER_BY_PRODUCER, OrderByOrdinals, SortKey, classify_sort_key, order_by_item,
    reject_order_by_collate, wrap_in_order_by,
};
pub(crate) use request::Request;
use scope::{
    CorrelationScope, Lookup, NameList, NamedColumn, RangeVariable, Scope, SharedNames, TableNames,
    columns_of, is_internal_alias, no_columns, numbered_name, shared_names,
};
use select::dot_star::DotStarSource;
use select::star::StarNames;
use select::{
    CallKinds, SelectInput, SelectItem, SelectItemKind, SelectKind, names_itself, output_name,
    unnamed_column,
};
pub(crate) use statement::analyze;
use with::WithClauses;

/// The construct the expression or query being resolved sits in, for checks that reach into
/// its subqueries; [`Analyzer::enclosed`] scopes it.
#[derive(Clone, Copy, Default)]
struct EnclosingConstruct {
    /// A CREATE statement's PARTITION BY or CLUSTER BY, by name, which may not scan a table.
    partitioning: Option<&'static str>,
    /// The error a subquery gives in a column's default or generated expression, but not the
    /// one on the right of `IN`.
    subquery_error: Option<&'static str>,
    /// The error an analytic call gives in a column's default or generated expression.
    analytic_call_error: Option<&'static str>,
    /// The error a query parameter gives in a stored body or a column's expression that may not
    /// read one.
    query_parameter_error: Option<&'static str>,
    /// The condition of a data policy, which finds functions but no table.
    finds_no_table: bool,
    /// The expression of a `STORED` generated column, which may call no volatile function.
    stored_column: bool,
    /// An expression that BigQuery evaluates before it analyzes the statement: the time of a
    /// table, or the value of an option that it sets then. It finds the builtin functions that no
    /// other service answers, the variables of a script and the declared query parameters, even
    /// inside a stored body, but no table, no other function and no system variable.
    evaluated_before_analysis: bool,
    /// An option that an `ALTER` statement sets, where `tags` takes `+=` and `-=`.
    altered_option: bool,
    /// The innermost query that [ends in a projection](ast::Query::ends_in_projection), where
    /// BigQuery positions some errors of a differential privacy query.
    projecting_query: Option<Span>,
}

fn catalog_hit<T>(
    found: std::result::Result<T, CatalogError>,
    at: Option<Span>,
) -> Result<Option<T>> {
    match found {
        Ok(value) => Ok(Some(value)),
        Err(CatalogError::NotFound) => Ok(None),
        Err(CatalogError::Failed(message)) => Err(Error::from_catalog_failure(at, message)),
    }
}

/// What the select list being resolved, and the clauses after it, have computed so far. Empty
/// outside of them, so also while FROM and WHERE resolve.
#[derive(Default)]
struct QueryBlock<'a> {
    aggregation: Option<Box<Aggregation>>,
    horizontal_input: Option<aggregate::HorizontalAggregateInput>,
    analytic: AnalyticState<'a>,
    /// The columns that the scan below the aggregation computes.
    before_aggregation: Vec<r::ComputedColumn>,
    /// The columns that a scan over the aggregation computes.
    after_aggregation: Vec<r::ComputedColumn>,
    /// The columns that a scan over the analytic calls computes.
    after_analytic: Vec<r::ComputedColumn>,
    /// The columns whose expressions call an aggregate, themselves or through a column they read.
    aggregate_columns: ColumnIdSet,
    /// The same of analytic calls.
    analytic_columns: ColumnIdSet,
    /// While an item of the SELECT list resolves, the items before it.
    earlier_items: Vec<select::EarlierItem>,
}

/// A query that an expression subquery sits in.
struct EnclosingQuery<'a> {
    /// What the subquery can read.
    scope: Rc<CorrelationScope>,
    block: QueryBlock<'a>,
    /// The stage at which the subquery is computed.
    stage: Stage,
}

impl EnclosingQuery<'_> {
    /// The query's aggregation, for a subquery after its GROUP BY.
    fn grouping(&self) -> Option<&Aggregation> {
        let aggregation = self.block.aggregation.as_deref();
        aggregation.filter(|_| self.stage.follows_grouping())
    }
}

struct Analyzer<'a> {
    catalog: &'a dyn Catalog,
    src: &'a str,
    /// The statement or expression that the analyzer resolves.
    root: ast::visit::Node<'a>,
    analyze_options: &'a AnalyzeOptions,
    /// Whether an alias went out of scope that BigQuery takes to hide the paths that start with it.
    dropped_an_alias: bool,
    /// The paths of `root` that [find no table](ast::visit::Node::hidden_table_paths).
    hidden_tables: std::cell::OnceCell<Vec<&'a ast::PathExpression>>,
    /// The default time zone of the expression being resolved, if it is not that of the options.
    request_time_zone: Option<crate::TimeZone>,
    next_column_id: usize,
    /// The producer of the last column made, which the next one mostly has too.
    last_producer: Arc<str>,
    num_subquery_producers: usize,
    num_unnest_aliases: usize,
    recorded_column_access: ColumnIdSet,
    /// What the items of the select lists around the resolver, the innermost last, read of rows.
    row_reads: Vec<RowRead>,
    with_clauses: WithClauses,
    recursion: Recursion,
    expr_context: ExprContext,
    block: QueryBlock<'a>,
    enclosing_queries: Vec<EnclosingQuery<'a>>,
    /// The innermost `MEASURES` list being resolved.
    match_measures: Option<match_recognize::Measures>,
    deferred_errors: deferred_errors::DeferredErrors,
    correlation: Option<Rc<CorrelationScope>>,
    graph_measure: Option<ddl::property_graph::GraphMeasureContext>,
    graph: graph::GraphQuery,
    enclosing: EnclosingConstruct,
    function_name_errors: FunctionNameErrors,
    uses: StatementUses,
    defers_body: bool,
    privacy_policy: privacy::PrivacyPolicyReads,
    function_arguments: Vec<ddl::function::FunctionArgument>,
    templated_functions: templated_function::TemplatedFunctions<'a>,
    /// The hints ahead of the statement.
    statement_hints: Vec<r::ResolvedOption>,
    undeclared: undeclared::UndeclaredParameterLog,
    float_literals: float_literals::FloatLiterals,
    struct_field_spans: HashMap<usize, Vec<Span>>,
    /// Where the literal is written that computes a select-list column, by column id.
    literal_column_spans: HashMap<usize, Span>,
}

impl<'a> Analyzer<'a> {
    /// The function that a call of `path` finds: a temporary one of the script, or one of the
    /// catalog.
    fn find_function(
        &self,
        path: &[&str],
    ) -> std::result::Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        match *path_segments(path) {
            [name] if let Some(found) = self.analyze_options.temporary_function(name) => {
                Ok(Arc::clone(found))
            }
            _ => self.catalog.find_function(path),
        }
    }

    /// An analyzer of `root`, the statement or expression written in `src`.
    fn new(
        catalog: &'a dyn Catalog,
        src: &'a str,
        root: ast::visit::Node<'a>,
        analyze_options: &'a AnalyzeOptions,
    ) -> Self {
        Analyzer {
            catalog,
            src,
            root,
            analyze_options,
            dropped_an_alias: false,
            hidden_tables: std::cell::OnceCell::new(),
            request_time_zone: None,
            next_column_id: 1,
            last_producer: Arc::default(),
            num_subquery_producers: 0,
            num_unnest_aliases: 0,
            recorded_column_access: ColumnIdSet::default(),
            row_reads: Vec::new(),
            with_clauses: WithClauses::default(),
            recursion: Recursion::on_this_thread(),
            expr_context: ExprContext::default(),
            block: QueryBlock::default(),
            enclosing_queries: Vec::new(),
            match_measures: None,
            deferred_errors: deferred_errors::DeferredErrors::default(),
            correlation: None,
            graph_measure: None,
            graph: graph::GraphQuery::default(),
            enclosing: EnclosingConstruct::default(),
            function_name_errors: FunctionNameErrors::Immediate,
            uses: StatementUses::default(),
            defers_body: false,
            privacy_policy: privacy::PrivacyPolicyReads::default(),
            function_arguments: Vec::new(),
            templated_functions: templated_function::TemplatedFunctions::default(),
            statement_hints: Vec::new(),
            undeclared: undeclared::UndeclaredParameterLog::default(),
            float_literals: float_literals::FloatLiterals::default(),
            struct_field_spans: HashMap::default(),
            literal_column_spans: HashMap::default(),
        }
    }

    fn defer_body(&mut self) {
        self.defers_body = !self.analyze_options.is_stored_definition;
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum HorizontalAggregationContext {
    #[default]
    Forbidden,
    Allowed,
    InAggregate,
}

/// The step of its query block after which an expression is computed.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    BeforeGrouping,
    /// After a grouping, if there turns out to be one. Until then, the select list reads the rows.
    SelectList,
    AfterGrouping,
    AfterDistinct,
}

impl Stage {
    fn follows_grouping(self) -> bool {
        matches!(self, Stage::AfterGrouping | Stage::AfterDistinct)
    }
}

#[derive(Clone, Default)]
struct ExprContext {
    clause: &'static str,
    is_pipe_aggregate: bool,
    allows_aggregation: bool,
    is_graph_measure: bool,
    horizontal_aggregation: HorizontalAggregationContext,
    allows_analytic: bool,
    navigation: Navigation,
    stage: Stage,
    /// Whether its OVER clauses may not name a window.
    refuses_named_windows: bool,
    /// The expression of the select item being resolved, and the item's name, which a call that is
    /// the whole expression gives its column.
    select_item: Option<(Span, Arc<str>)>,
}

impl From<&'static str> for ExprContext {
    /// The plain context of a clause.
    fn from(clause: &'static str) -> Self {
        ExprContext {
            clause,
            ..ExprContext::default()
        }
    }
}

impl ExprContext {
    /// The context of a clause whose windows are all written in its own OVER clauses.
    fn with_inline_windows(clause: &'static str) -> Self {
        ExprContext {
            clause,
            allows_analytic: true,
            refuses_named_windows: true,
            ..ExprContext::default()
        }
    }

    fn column_alias_for_top_level(
        &self,
        span: Span,
        fallback: impl FnOnce() -> Arc<str>,
    ) -> Arc<str> {
        match &self.select_item {
            Some((at, alias)) if *at == span && !is_internal_alias(alias) => Arc::clone(alias),
            _ => fallback(),
        }
    }

    fn ungrouped_reference_problem(&self) -> &'static str {
        if self.stage == Stage::AfterDistinct {
            "not visible after SELECT DISTINCT"
        } else if self.is_pipe_aggregate {
            "not aggregated"
        } else {
            "neither grouped nor aggregated"
        }
    }

    /// The clause as an error names it that says what is not allowed there.
    fn error_clause(&self) -> String {
        debug_assert!(
            !self.clause.is_empty(),
            "an expression context whose clause an error names must set one"
        );
        let after = if self.stage == Stage::AfterDistinct {
            " after SELECT DISTINCT"
        } else {
            ""
        };
        format!("{}{after}", self.clause)
    }

    fn ungrouped_table_alias(&self, name: &str, at: Span) -> Error {
        let name = to_identifier_literal(name);
        invalid!(
            at,
            "{} expression references table alias {name} which is {}",
            self.clause,
            self.ungrouped_reference_problem()
        )
    }
}

/// The most nested operators that a resolved expression may hold on the required stack, which is
/// about as many as BigQuery resolves in `1 + 1 + ...`.
const MAX_EXPR_DEPTH: usize = 950;

/// The operators that a level of recursion counts for. The left operands of a chain of operators
/// are resolved in a loop, and count for one each.
const DEPTH_OF_A_LEVEL: usize = 6;

#[derive(Clone)]
struct Recursion {
    /// How deep in the resolved expression the resolver is.
    expr_depth: usize,
    max_expr_depth: usize,
    stack: crate::stack::StackRoom,
}

impl Recursion {
    fn on_this_thread() -> Self {
        let stack = crate::stack::StackRoom::of_this_thread();
        Recursion {
            expr_depth: 0,
            max_expr_depth: stack.in_proportion(MAX_EXPR_DEPTH),
            stack,
        }
    }

    fn has_room_at(&self, depth: usize) -> bool {
        depth < self.max_expr_depth && self.stack.has_room()
    }
}

const POSITIONAL_PARAMETERS: &str = "Positional parameters are not supported";

const QUERY_PRODUCER: &str = "$query";

const PRE_PROJECT_PRODUCER: &str = "$preproject";

impl Analyzer<'_> {
    fn fold_env(&self) -> value::FoldEnv<'_> {
        let statement_time_zone = &self.analyze_options.default_time_zone;
        let request_time_zone = self.request_time_zone.as_ref();
        value::FoldEnv::new(
            request_time_zone.unwrap_or(statement_time_zone),
            self.analyze_options.time_zone_offsets.as_deref(),
            Some(&self.undeclared),
            Some((self.src, &self.float_literals)),
        )
        .with_struct_field_spans(&self.struct_field_spans)
    }

    fn new_column_id(&mut self) -> usize {
        let id = self.next_column_id;
        self.next_column_id += 1;
        id
    }

    fn new_column(
        &mut self,
        producer: &str,
        name: impl Into<Arc<str>>,
        ty: Type,
    ) -> r::ResolvedColumn {
        self.new_column_with_collation(producer, name.into(), ty, Collation::Unspecified)
    }

    fn new_column_with_collation(
        &mut self,
        producer: &str,
        name: Arc<str>,
        ty: Type,
        collation: Collation,
    ) -> r::ResolvedColumn {
        if *self.last_producer != *producer {
            self.last_producer = producer.into();
        }
        let producer = Arc::clone(&self.last_producer);
        r::ResolvedColumn::new_with_collation(self.new_column_id(), producer, name, ty, collation)
    }

    /// `expr` as a new column.
    fn compute_column(
        &mut self,
        producer: &str,
        name: Arc<str>,
        expr: r::Expr,
    ) -> r::ComputedColumn {
        let (ty, collation) = (expr.ty().clone(), expr.value_collation());
        let column = self.new_column_with_collation(producer, name, ty, collation);
        r::ComputedColumn { column, expr }
    }

    fn passthrough_or_compute(
        &mut self,
        expr: r::Expr,
        producer: &str,
        name: Arc<str>,
    ) -> (r::ResolvedColumn, Option<r::ComputedColumn>) {
        match expr {
            r::Expr::ColumnRef {
                column,
                is_correlated: false,
            } => (column, None),
            expr => {
                let computed = self.compute_column(producer, name, expr);
                (computed.column.clone(), Some(computed))
            }
        }
    }

    fn one_level_deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if !self.recursion.has_room_at(self.recursion.expr_depth) {
            return Err(crate::stack::out_of_stack_space_resolving());
        }
        self.recursion.expr_depth += DEPTH_OF_A_LEVEL;
        let out = f(self);
        self.recursion.expr_depth -= DEPTH_OF_A_LEVEL;
        out
    }

    fn in_context<T>(
        &mut self,
        context: impl Into<ExprContext>,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = self.enter_context(context.into());
        let out = f(self);
        self.leave_context(saved);
        out
    }

    /// Resolves `expr` in `context`, or in the plain context of the clause it names. Unlike
    /// [`Self::in_context`], it adds no closure frame to the recursion.
    fn resolve_expr_in(
        &mut self,
        context: impl Into<ExprContext>,
        expr: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let saved = self.enter_context(context.into());
        let resolved = self.resolve_expr(expr, scope);
        self.leave_context(saved);
        resolved
    }

    // Out of line, as is leave_context: in_context is compiled at each of its callers, and
    // inlined there, moving the contexts and dropping the replaced one took about 140 bytes.
    #[inline(never)]
    fn enter_context(&mut self, context: ExprContext) -> ExprContext {
        std::mem::replace(&mut self.expr_context, context)
    }

    #[inline(never)]
    fn leave_context(&mut self, saved: ExprContext) {
        self.expr_context = saved;
    }

    /// Runs `f` inside the construct that `enter` records, then restores the current one.
    fn enclosed<T>(
        &mut self,
        enter: impl FnOnce(&mut EnclosingConstruct),
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = self.enclosing;
        enter(&mut self.enclosing);
        let out = f(self);
        self.enclosing = saved;
        out
    }

    /// Runs `f`, which resolves an expression that BigQuery evaluates ahead of the statement, in
    /// the default time zone that [`Catalog::request_option_time_zone`] gives for it.
    fn in_request_time_zone<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let zone = self.catalog.request_option_time_zone();
        let saved = std::mem::replace(&mut self.request_time_zone, zone);
        let out = f(self);
        self.request_time_zone = saved;
        out
    }

    fn new_subquery_producer(&mut self) -> Arc<str> {
        self.num_subquery_producers += 1;
        numbered_name("$subquery", self.num_subquery_producers)
    }

    fn new_unnest_alias(&mut self) -> Arc<str> {
        self.num_unnest_aliases += 1;
        numbered_name("$unnest", self.num_unnest_aliases)
    }
}

/// When the error for a builtin rejected by its name is reported.
enum FunctionNameErrors {
    Immediate,
    /// Once a script expression is known not to fold to a constant; the first error is kept.
    Deferred(Option<Error>),
}

impl FunctionNameErrors {
    fn report(&mut self, error: Error) -> Result<()> {
        match self {
            FunctionNameErrors::Immediate => Err(error),
            FunctionNameErrors::Deferred(first) => {
                first.get_or_insert(error);
                Ok(())
            }
        }
    }

    fn take(&mut self) -> Option<Error> {
        match self {
            FunctionNameErrors::Immediate => None,
            FunctionNameErrors::Deferred(first) => first.take(),
        }
    }
}

/// The query that returns `columns` of the scan `query`.
fn query_stmt(query: r::Scan, columns: &NameList) -> r::QueryStmt {
    let is_value_table = columns.is_value_table();
    let output = |named: &NamedColumn| r::OutputColumn {
        name: if is_value_table && !is_internal_alias(&named.name) {
            "$value".into()
        } else {
            Arc::clone(&named.name)
        },
        column: named.column.clone(),
    };
    r::QueryStmt {
        output_columns: columns.iter().map(output).collect(),
        is_value_table,
        query,
    }
}

fn wrap_in_project(input: r::Scan, exprs: Vec<r::ComputedColumn>) -> r::Scan {
    if exprs.is_empty() {
        return input;
    }
    let mut column_list = input.column_list().to_vec();
    column_list.extend(exprs.iter().map(|computed| computed.column.clone()));
    project_scan(input, exprs, column_list)
}

fn column_producing_expr<'a>(scan: &'a r::Scan, column: &r::ResolvedColumn) -> Option<&'a r::Expr> {
    let r::Scan::Project(project) = scan else {
        return None;
    };
    project
        .exprs
        .iter()
        .find(|computed| computed.column.id == column.id)
        .map(|computed| &computed.expr)
}

fn column_producing_expr_through_projects<'a>(
    scan: &'a r::Scan,
    column: &r::ResolvedColumn,
) -> Option<&'a r::Expr> {
    let mut scan = scan;
    loop {
        if let Some(expr) = column_producing_expr(scan, column) {
            return Some(expr);
        }
        let r::Scan::Project(project) = scan else {
            return None;
        };
        scan = &project.input;
    }
}

fn produces_untyped_literal(scan: &r::Scan, column: &r::ResolvedColumn) -> bool {
    column_producing_expr(scan, column)
        .is_some_and(|expr| is_untyped_null(expr) || types::is_untyped_empty_array(expr))
}

fn wrap_in_filter(input: r::Scan, predicate: r::Expr) -> r::Scan {
    let column_list = input.column_list().to_vec();
    r::Scan::Filter(Box::new(r::FilterScan {
        input: r::Spine::new(input),
        predicate,
        column_list,
    }))
}

pub(crate) fn project_scan(
    input: r::Scan,
    exprs: Vec<r::ComputedColumn>,
    column_list: Vec<r::ResolvedColumn>,
) -> r::Scan {
    r::Scan::Project(r::ProjectScan {
        hint_list: Vec::new(),
        input: r::Spine::new(input),
        exprs,
        column_list,
        node_source: None,
    })
}

/// `query` reading the `entries` that its WITH clause resolved to, if it has any.
fn wrap_in_with(
    query: r::Scan,
    with: Option<&ast::WithClause>,
    entries: Vec<r::WithEntry>,
) -> r::Scan {
    if entries.is_empty() {
        return query;
    }
    r::Scan::With(r::WithScan {
        entries,
        column_list: query.column_list().to_vec(),
        query: r::Spine::new(query),
        recursive: with.is_some_and(|with| with.recursive),
    })
}

/// The name by which a query reads the table at `path`: its alias or the last name of the path.
pub(super) fn range_variable_name(alias: Option<Arc<str>>, path: &ast::PathExpression) -> Arc<str> {
    let last = || path.names.last().map(|name| Arc::clone(&name.name));
    alias
        .or_else(last)
        .expect("a table path always has at least one name")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SimpleCatalog;
    use crate::types::CollationName;

    fn analyze_bigquery(sql: &str) -> crate::Analysis {
        crate::analyze(sql, &SimpleCatalog::new()).unwrap()
    }

    #[test]
    fn ddl_collations_populate_defaults_and_nested_annotations() {
        let analysis = analyze_bigquery(
            "CREATE TABLE t (a ARRAY<STRING COLLATE 'und:ci'>, b STRUCT<x STRING COLLATE '', y \
             INT64>) DEFAULT COLLATE 'und:ci'",
        );
        let r::Statement::CreateTable(table) = analysis.statement() else {
            panic!("expected CREATE TABLE");
        };
        assert_eq!(table.base.collation_name, CollationName::UndCi);
        let a = table.base.column_definition_list[0]
            .annotations
            .as_ref()
            .expect("nested annotation");
        assert_eq!(a.child_list[0].collation_name, CollationName::UndCi);
        assert_eq!(
            table.base.column_definition_list[0].collation(),
            Collation::nested([Collation::UndCi])
        );
        let b = table.base.column_definition_list[1]
            .annotations
            .as_ref()
            .expect("nested annotation");
        assert_eq!(b.child_list[0].collation_name, CollationName::Empty);
        assert_eq!(
            table.base.column_definition_list[1].collation(),
            Collation::Unspecified,
            "a written `COLLATE ''` stays in the tree and annotates nothing"
        );

        let schema = analyze_bigquery("CREATE SCHEMA ds DEFAULT COLLATE ''");
        let r::Statement::CreateSchema(schema) = schema.statement() else {
            panic!("expected CREATE SCHEMA");
        };
        assert_eq!(schema.collation_name, CollationName::Empty);
    }
}
