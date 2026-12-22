use crate::analysis::{DeprecationKind, DeprecationWarning};
use crate::ast;
use crate::bigquery::deferred_errors;
use crate::bigquery::post_resolver::StatementUses;
use crate::catalog::{Catalog, CatalogError};
use crate::error::{Error, Position, Result, Span};
use crate::hash::FastMap;
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use crate::types::Type;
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
mod ddl;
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
pub(crate) mod procedure_options;
mod prune;
mod query;
pub(crate) mod request;
mod scope;
mod select;
mod set_op;
pub(crate) mod standalone;
mod statement;
pub(crate) mod stored_body_reads;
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

pub(crate) use aggregate::reject_struct_group_by_key;
pub(crate) use constant_value::{folded_constant, folded_constant_with_parameters};
pub(crate) use ddl::is_constant_expression;
pub(crate) use expr::subquery::free_columns;
pub(crate) use functions::collation_debug;
pub(crate) use prune::{ColumnIdSet, referenced_column_ids};

use aggregate::{Aggregation, EnclosingQuery, PrivacyMode};
use analytic::{AnalyticState, WindowClauses};
use limit::LimitOperandClause;
use match_recognize::MatchRecognizeContext;
use order_by::{
    ORDER_BY_PRODUCER, OrderByOrdinals, SortKey, classify_sort_key, order_by_item,
    reject_order_by_collate, wrap_in_order_by,
};
pub(crate) use request::Request;
use scope::{
    CorrelationScope, Lookup, NameList, NamedColumn, RangeVariable, Scope, SharedNames, TableNames,
    columns_of, is_internal_alias, no_columns, shared_names,
};
use select::dot_star::DeferredDotStar;
use select::star::{StarNames, StarReplacements};
use select::{
    CallKinds, SelectInput, SelectItem, SelectItemKind, SelectKind, SelectProjects,
    group_by_modifier_calls, names_itself, output_name, unnamed_column,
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
    /// The expression of a `STORED` generated column, which may call no volatile function.
    stored_column: bool,
    /// A FOR SYSTEM_TIME AS OF expression, which may read declared query parameters even inside
    /// a stored body.
    query_snapshot: bool,
    /// A request option's value, where a builtin unavailable to options is not found.
    request_option: bool,
    /// Whether the innermost query is an expression subquery, the only one whose FROM clause
    /// may read GROUP ROWS.
    expression_subquery: bool,
    /// The innermost query that [ends in a projection](ast::Query::ends_in_projection), where
    /// BigQuery positions some errors of a differential privacy query.
    projecting_query: Option<Span>,
}

fn name_parts(path: &ast::PathExpression) -> impl ExactSizeIterator<Item = &str> {
    path.names.iter().map(|name| name.name.as_str())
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

struct Analyzer<'a> {
    catalog: &'a dyn Catalog,
    src: &'a str,
    analyze_options: &'a AnalyzeOptions,
    next_column_id: usize,
    num_subquery_producers: usize,
    num_unnest_aliases: usize,
    recorded_column_access: prune::ColumnIdSet,
    with_clauses: WithClauses,
    recursion: Recursion,
    expr_context: ExprContext,
    with_expression_columns: Vec<WithExpressionColumn>,
    aggregation: Option<Aggregation>,
    horizontal_aggregate_input: Option<aggregate::HorizontalAggregateInput>,
    enclosing_queries: Vec<EnclosingQuery>,
    match_recognize: MatchRecognizeContext,
    deferred_errors: deferred_errors::DeferredErrors,
    correlation: Option<Rc<CorrelationScope>>,
    /// Whether an ungrouped column reference fails without a message, which nobody would read.
    discards_ungrouped_reference_error: bool,
    graph_measure: Option<ddl::property_graph::GraphMeasureContext>,
    graph: graph::GraphQuery,
    enclosing: EnclosingConstruct,
    prefetch: table_prefetch::Prefetch<'a>,
    history_timestamps: r::HistoryBoundsEvaluation,
    function_name_errors: FunctionNameErrors,
    uses: StatementUses,
    defers_body: bool,
    privacy_policy: privacy::PrivacyPolicyReads,
    analytic: AnalyticState<'a>,
    window_clauses: WindowClauses<'a>,
    /// What each select-list column calls, by column id, while the clauses that read the list's
    /// output resolve.
    select_column_calls: Vec<(usize, CallKinds)>,
    select_projects: SelectProjects,
    function_arguments: Vec<ddl::function::FunctionArgument>,
    templated_functions: templated_function::TemplatedFunctions<'a>,
    warnings: Vec<DeprecationWarning>,
    undeclared: undeclared::UndeclaredParameterLog,
    float_literals: float_literals::FloatLiterals,
    struct_field_spans: std::collections::BTreeMap<usize, Vec<Span>>,
    /// Where the literal is written that computes a select-list column, by column id.
    literal_column_spans: FastMap<usize, Span>,
}

impl<'a> Analyzer<'a> {
    /// An analyzer of `tree`, the statement or expression written in `src`.
    fn new(
        catalog: &'a dyn Catalog,
        src: &'a str,
        tree: ast::visit::Node<'a>,
        analyze_options: &'a AnalyzeOptions,
    ) -> Self {
        Analyzer {
            catalog,
            src,
            analyze_options,
            next_column_id: 1,
            num_subquery_producers: 0,
            num_unnest_aliases: 0,
            recorded_column_access: prune::ColumnIdSet::default(),
            with_clauses: WithClauses::default(),
            recursion: Recursion {
                expr_depth: 0,
                stack: crate::stack::StackRoom::of_this_thread(),
            },
            expr_context: ExprContext::default(),
            with_expression_columns: Vec::new(),
            aggregation: None,
            horizontal_aggregate_input: None,
            enclosing_queries: Vec::new(),
            match_recognize: MatchRecognizeContext::default(),
            deferred_errors: deferred_errors::DeferredErrors::default(),
            correlation: None,
            discards_ungrouped_reference_error: false,
            graph_measure: None,
            graph: graph::GraphQuery::default(),
            enclosing: EnclosingConstruct::default(),
            prefetch: table_prefetch::Prefetch::default(),
            history_timestamps: r::HistoryBoundsEvaluation::Unmeasured,
            function_name_errors: FunctionNameErrors::Immediate,
            uses: StatementUses::default(),
            defers_body: false,
            privacy_policy: privacy::PrivacyPolicyReads::default(),
            analytic: AnalyticState::default(),
            window_clauses: WindowClauses::of(tree),
            select_column_calls: Vec::new(),
            select_projects: SelectProjects::default(),
            function_arguments: Vec::new(),
            templated_functions: templated_function::TemplatedFunctions::default(),
            warnings: Vec::new(),
            undeclared: undeclared::UndeclaredParameterLog::default(),
            float_literals: float_literals::FloatLiterals::default(),
            struct_field_spans: std::collections::BTreeMap::new(),
            literal_column_spans: FastMap::default(),
        }
    }

    fn defer_body(&mut self) {
        self.defers_body = self.analyze_options.stored_bodies == crate::StoredBodies::AsCreated;
    }

    fn stored_body_history_timestamps(&self) -> r::HistoryBoundsEvaluation {
        match self.analyze_options.stored_bodies {
            crate::StoredBodies::AsCreated => r::HistoryBoundsEvaluation::Stored,
            crate::StoredBodies::AsRead => r::HistoryBoundsEvaluation::AtStatementTime,
        }
    }
}

struct WithExpressionColumn {
    id: usize,
    name: Arc<str>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum HorizontalAggregationContext {
    #[default]
    Forbidden,
    Allowed,
    InAggregate,
}

#[derive(Clone, Default)]
struct ExprContext {
    clause: &'static str,
    is_pipe_aggregate: bool,
    allows_aggregation: bool,
    is_graph_measure: bool,
    horizontal_aggregation: HorizontalAggregationContext,
    analytic: AnalyticContext,
    post_group_by: bool,
    is_post_distinct: bool,
    top_level_alias: Option<Arc<str>>,
    top_level_expr: Option<crate::Span>,
    with_expression_columns_forbidden_below: usize,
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
    fn column_alias_for_top_level(
        &self,
        span: Span,
        fallback: impl FnOnce() -> String,
    ) -> Arc<str> {
        match &self.top_level_alias {
            Some(alias) if self.top_level_expr == Some(span) && !is_internal_alias(alias) => {
                Arc::clone(alias)
            }
            _ => fallback().into(),
        }
    }

    fn ungrouped_reference_problem(&self) -> &'static str {
        if self.is_post_distinct {
            "not visible after SELECT DISTINCT"
        } else if self.is_pipe_aggregate {
            "not aggregated"
        } else {
            "neither grouped nor aggregated"
        }
    }

    fn error_clause(&self) -> &'static str {
        debug_assert!(
            !self.clause.is_empty(),
            "an expression context whose clause an error names must set one"
        );
        self.clause
    }

    fn ungrouped_reference_clause(&self) -> &'static str {
        if self.is_post_distinct {
            "ORDER BY clause"
        } else {
            self.error_clause()
        }
    }

    fn ungrouped_table_alias(&self, name: &str, at: Span) -> Error {
        let name = crate::lexer::keyword::to_identifier_literal(name);
        Error::not_grouped_or_aggregated(
            Some(at),
            format!(
                "{} expression references table alias {name} which is {}",
                self.ungrouped_reference_clause(),
                self.ungrouped_reference_problem()
            ),
        )
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum AnalyticContext {
    Allowed,
    #[default]
    Forbidden,
    InAnalyticArgument(crate::Span),
}

const MAX_EXPR_RESOLUTION_DEPTH: usize = 150;

/// How deep expression resolution has recursed.
#[derive(Clone)]
struct Recursion {
    expr_depth: usize,
    stack: crate::stack::StackRoom,
}

impl Recursion {
    fn has_room_at(&self, depth: usize) -> bool {
        depth < MAX_EXPR_RESOLUTION_DEPTH && self.stack.has_room()
    }
}

const QUERY_PRODUCER: &str = "$query";

const PRE_PROJECT_PRODUCER: &str = "$preproject";

impl Analyzer<'_> {
    /// Drops the scan columns that neither `root` nor a recorded column access references.
    fn prune_columns<T>(&mut self, root: &mut T)
    where
        T: r::visit::Visitable + r::visit::VisitableMut,
    {
        prune::prune(root, std::mem::take(&mut self.recorded_column_access));
    }

    /// Warns of the first use of each deprecated construct.
    fn add_deprecation_warning(&mut self, span: Span, kind: DeprecationKind, message: &str) {
        let is_same =
            |warning: &DeprecationWarning| (warning.kind, &*warning.message) == (kind, message);
        if !self.warnings.iter().any(is_same) {
            self.warnings.push(DeprecationWarning {
                kind,
                span,
                position: Position::in_source(self.src, span.start),
                message: message.to_owned(),
            });
        }
    }

    fn fold_env(&self) -> value::FoldEnv<'_> {
        value::FoldEnv::new(
            self.analyze_options.default_time_zone(),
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
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
    ) -> r::ResolvedColumn {
        r::ResolvedColumn::new(self.new_column_id(), producer, name, ty)
    }

    fn new_column_with_collation(
        &mut self,
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
        collation: crate::types::Collation,
    ) -> r::ResolvedColumn {
        r::ResolvedColumn::new_with_collation(self.new_column_id(), producer, name, ty, collation)
    }

    fn new_column_for_expr(
        &mut self,
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        expr: &r::Expr,
    ) -> r::ResolvedColumn {
        self.new_column_with_collation(producer, name, expr.ty().clone(), expr.value_collation())
    }

    fn passthrough_or_compute(
        &mut self,
        expr: r::Expr,
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
    ) -> (r::ResolvedColumn, Option<r::ComputedColumn>) {
        match expr {
            r::Expr::ColumnRef {
                column,
                is_correlated: false,
            } => (column, None),
            expr => {
                let column = self.new_column_for_expr(producer, name, &expr);
                let computed = r::ComputedColumn {
                    column: column.clone(),
                    expr,
                };
                (column, Some(computed))
            }
        }
    }

    fn one_level_deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if !self.recursion.has_room_at(self.recursion.expr_depth) {
            return Err(crate::stack::out_of_stack_space_resolving());
        }
        self.recursion.expr_depth += 1;
        let out = f(self);
        self.recursion.expr_depth -= 1;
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

    fn new_subquery_producer(&mut self) -> String {
        self.num_subquery_producers += 1;
        format!("$subquery{}", self.num_subquery_producers)
    }

    fn new_unnest_alias(&mut self) -> String {
        self.num_unnest_aliases += 1;
        format!("$unnest{}", self.num_unnest_aliases)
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

fn output_columns(namelist: &NameList) -> Vec<r::OutputColumn> {
    namelist
        .iter()
        .map(|nc| r::OutputColumn {
            name: if namelist.is_value_table() && !is_internal_alias(&nc.name) {
                "$value".into()
            } else {
                Arc::clone(&nc.name)
            },
            column: nc.column.clone(),
        })
        .collect()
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
        .is_some_and(|expr| types::is_untyped_null(expr) || types::is_untyped_empty_array(expr))
}

fn wrap_in_filter(input: r::Scan, predicate: r::Expr) -> r::Scan {
    let column_list = input.column_list().to_vec();
    r::Scan::Filter(Box::new(r::FilterScan {
        input: r::ScanSpine::new(input),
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
        is_ordered: input.is_ordered(),
        input: r::ScanSpine::new(input),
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
        is_ordered: query.is_ordered(),
        column_list: query.column_list().to_vec(),
        query: Box::new(query),
        recursive: with.is_some_and(|with| with.recursive),
    })
}

pub(super) fn range_variable_name(alias: Option<String>, implicit: Option<&str>) -> String {
    alias
        .or_else(|| implicit.map(str::to_string))
        .expect("a table path always has at least one name")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Column, SimpleCatalog, SimpleTable};
    use crate::error::AnalysisKind;
    use crate::resolved::visit::{Node, Visitable};
    use crate::types::{Collation, CollationName};

    macro_rules! first {
        ($analysis:expr, $pat:pat => $out:expr) => {
            $analysis
                .statement()
                .descendants()
                .find_map(|node| match node {
                    $pat => Some($out),
                    _ => None,
                })
                .expect(concat!("the query under test contains ", stringify!($pat)))
        };
    }

    #[test]
    fn ungrouped_reference_messages_are_independent_of_the_clause_label() {
        for (context, expected) in [
            (
                ExprContext {
                    clause: "AGGREGATE list",
                    is_pipe_aggregate: false,
                    ..ExprContext::default()
                },
                "neither grouped nor aggregated",
            ),
            (
                ExprContext {
                    clause: "SELECT list",
                    is_pipe_aggregate: true,
                    ..ExprContext::default()
                },
                "not aggregated",
            ),
        ] {
            assert_eq!(context.ungrouped_reference_problem(), expected);
            assert_eq!(
                context
                    .ungrouped_table_alias("t", Span::new(0, 1))
                    .message(),
                format!(
                    "{} expression references table alias t which is {expected}",
                    context.clause
                )
            );
        }
    }

    #[test]
    fn a_catalog_columns_collation_reaches_the_resolved_column() {
        let column = Column::new("s", Type::String).with_collation(Collation::UndCi);
        let catalog_name = Arc::clone(&column.name);
        let catalog = SimpleCatalog::new().with_table(SimpleTable::new("t", vec![column]));
        let sql = "SELECT s FROM t";
        let stmt = crate::parse(sql).unwrap();
        let analysis = analyze(&stmt, sql, &catalog, &AnalyzeOptions::default()).unwrap();
        let table_scan = first!(analysis, Node::Scan(r::Scan::Table(scan)) => scan);
        assert_eq!(table_scan.column_list[0].collation, Collation::UndCi);
        assert!(
            Arc::ptr_eq(&table_scan.column_list[0].name, &catalog_name),
            "a table scan reuses its catalog column's name allocation rather than copying it"
        );
    }

    fn analyze_bigquery(sql: &str) -> crate::Analysis {
        crate::analyze(sql, &SimpleCatalog::new()).unwrap()
    }

    #[test]
    fn ddl_collations_populate_defaults_and_nested_annotations() {
        let analysis = analyze_bigquery(
            "CREATE TABLE t (a ARRAY<STRING COLLATE 'und:ci'>, \
             b STRUCT<x STRING COLLATE '', y INT64>) DEFAULT COLLATE 'und:ci'",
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
            ddl::column_annotations_collation(Some(a), &table.base.column_definition_list[0].ty,),
            Collation::Children(vec![Collation::UndCi].into())
        );
        let b = table.base.column_definition_list[1]
            .annotations
            .as_ref()
            .expect("nested annotation");
        assert_eq!(b.child_list[0].collation_name, CollationName::Empty);
        assert_eq!(
            ddl::column_annotations_collation(Some(b), &table.base.column_definition_list[1].ty),
            Collation::Unspecified,
            "a written `COLLATE ''` stays in the tree and annotates nothing"
        );

        let schema = analyze_bigquery("CREATE SCHEMA ds DEFAULT COLLATE ''");
        let r::Statement::CreateSchema(schema) = schema.statement() else {
            panic!("expected CREATE SCHEMA");
        };
        assert_eq!(schema.collation_name, CollationName::Empty);
    }

    #[test]
    fn the_gates_a_disabled_feature_closes_name_their_kind_and_upstream_sentence() {
        for (sql, kind, upstream) in [
            (
                "SELECT 'a' LIKE ANY (SELECT 'a')",
                AnalysisKind::FeatureNotEnabled,
                "The LIKE ANY|SOME|ALL operator does not support subquery expression as \
                 patterns. Patterns must be string or bytes; did you mean LIKE ANY (pattern1, \
                 pattern2, ...)? at [1:22]",
            ),
            (
                "CREATE TABLE test.t (x INT64, CHECK (x > 0))",
                AnalysisKind::FeatureNotEnabled,
                "CHECK constraints are not supported at [1:31]",
            ),
            (
                "SELECT 1 LIMIT 1+1",
                AnalysisKind::InvalidClauseArgument,
                "LIMIT expects an integer literal or parameter at [1:16]",
            ),
        ] {
            let stmt = crate::parse(sql).unwrap();
            let err = analyze(
                &stmt,
                sql,
                &SimpleCatalog::new(),
                &AnalyzeOptions::default(),
            )
            .unwrap_err();
            assert_eq!(err.analysis_kind(), Some(kind), "{sql}: {err:?}");
            assert_eq!(err.to_string(), upstream, "{sql}");
        }
    }
}
