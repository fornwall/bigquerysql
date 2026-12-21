use crate::analysis::{DeprecationKind, WarningSink};
use crate::ast;
use crate::bigquery::rejection_priority;
use crate::catalog::{Catalog, CatalogError};
use crate::error::{Error, Position, Result, Span};
use crate::options::AnalyzeOptions;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

mod aggregate;
pub(crate) mod alter;
pub(crate) mod analyses;
mod analytic;
mod array;
mod bucket;
mod column_default;
mod connection;
mod constant_value;
mod data_movement;
mod ddl;
mod dml;
mod expr;
mod float_images;
pub(crate) mod functions;
mod graph;
mod hint_or_option;
mod join;
pub(crate) mod key_before_analysis;
mod limit;
mod match_recognize;
mod order_by;
mod pipe;
mod privacy;
pub(crate) mod procedure_options;
mod prune;
mod query;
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

pub use aggregate::is_unregistered_differential_privacy_function;
pub(crate) use aggregate::reject_struct_group_by_key;
pub(crate) use constant_value::{folded_constant, folded_constant_with_parameters};
pub(crate) use ddl::is_constant_expression;
pub(crate) use functions::collation_debug;
pub use functions::is_report_format_error;
pub(crate) use prune::{ColumnIdSet, referenced_column_ids};

use aggregate::{Aggregation, EnclosingQuery, PrivacyMode};
use analytic::{AnalyticState, WindowClauses};
use limit::LimitOperandClause;
use match_recognize::MatchRecognizeContext;
use order_by::{
    ORDER_BY_PRODUCER, OrderByOrdinals, SortKey, classify_sort_key, null_order_mode, order_by_item,
    reject_order_by_collate, wrap_in_order_by,
};
use scope::{
    CorrelationScope, Lookup, NameList, NamedColumn, RangeVariable, Scope, SharedNames, TableNames,
    is_internal_alias, lookup_with_pseudo,
};
use select::dot_star::DeferredDotStar;
use select::star::{StarDomain, StarReplacements};
use select::{
    DistinctSite, Findings, SelectForm, SelectItem, SelectItemKind, SelectProjects,
    group_by_modifier_findings, names_itself, output_name, unnamed_column,
};
pub(crate) use statement::{analyze, analyze_request};
use with::WithClauses;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PartitioningClause {
    PartitionBy,
    ClusterBy,
}

impl PartitioningClause {
    const fn name(self) -> &'static str {
        match self {
            Self::PartitionBy => "PARTITION BY",
            Self::ClusterBy => "CLUSTER BY",
        }
    }
}

/// The construct the expression or query being resolved sits in, for checks that reach into
/// its subqueries; [`Analyzer::enclosed`] scopes it.
#[derive(Clone, Copy, Default)]
struct Enclosure {
    /// A CREATE statement's PARTITION BY or CLUSTER BY, which may not scan a table.
    partitioning: Option<PartitioningClause>,
    /// A stored body that may not read query parameters.
    parameterless_body: Option<ParameterlessBody>,
    /// A FOR SYSTEM_TIME AS OF expression, which may read declared query parameters even inside
    /// a parameterless body.
    query_snapshot: bool,
    /// A request option's value, where a builtin unavailable to options is not found.
    request_option: bool,
    /// Whether the innermost query is an expression subquery, the only one whose FROM clause
    /// may read GROUP ROWS.
    expression_subquery: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterlessBody {
    ColumnDefault,
    View,
}

impl ParameterlessBody {
    const fn query_parameter_error(self) -> &'static str {
        match self {
            ParameterlessBody::ColumnDefault => {
                "Query parameters cannot be used inside a column default expression"
            }
            ParameterlessBody::View => "Query parameters cannot be used inside SQL view bodies",
        }
    }
}

#[derive(Clone, Copy)]
enum WrittenStatement {
    CreateTable,
    CreateTableAsSelect,
    CreateExternalTable,
    CreateSnapshotTable,
    LoadData,
    CreateModel,
    CreateView,
    CreateMaterializedView,
    CreateSchema,
    CreateFunction,
    CreateTableFunction,
    CreateProcedure,
    CreatePropertyGraph,
    CreateRowAccessPolicy,
    CreateRowPolicy,
    Insert,
    Delete,
    Update,
}

impl WrittenStatement {
    const fn name(self) -> &'static str {
        match self {
            Self::CreateTable => "CREATE TABLE",
            Self::CreateTableAsSelect => "CREATE TABLE AS SELECT",
            Self::CreateExternalTable => "CREATE EXTERNAL TABLE",
            Self::CreateSnapshotTable => "CREATE SNAPSHOT TABLE",
            Self::LoadData => "LOAD DATA",
            Self::CreateModel => "CREATE MODEL",
            Self::CreateView => "CREATE VIEW",
            Self::CreateMaterializedView => "CREATE MATERIALIZED VIEW",
            Self::CreateSchema => "CREATE SCHEMA",
            Self::CreateFunction => "CREATE FUNCTION",
            Self::CreateTableFunction => "CREATE TABLE FUNCTION",
            Self::CreateProcedure => "CREATE PROCEDURE",
            Self::CreatePropertyGraph => "CREATE PROPERTY GRAPH",
            Self::CreateRowAccessPolicy => "CREATE ROW ACCESS POLICY",
            Self::CreateRowPolicy => "CREATE ROW POLICY",
            Self::Insert => "INSERT",
            Self::Delete => "DELETE",
            Self::Update => "UPDATE",
        }
    }

    const fn allows_external_source(self) -> bool {
        matches!(self, Self::CreateExternalTable)
    }

    const fn table_option_site(self) -> crate::bigquery::ddl_option::OptionSite {
        use crate::bigquery::ddl_option::OptionSite;
        match self {
            Self::CreateExternalTable => OptionSite::ExternalTable,
            Self::LoadData => OptionSite::LoadDataTable,
            _ => OptionSite::Table,
        }
    }

    const fn column_option_site(self) -> crate::bigquery::ddl_option::OptionSite {
        use crate::bigquery::ddl_option::OptionSite;
        match self {
            Self::CreateExternalTable => OptionSite::ExternalTableColumn,
            Self::LoadData => OptionSite::LoadDataColumn,
            _ => OptionSite::Column,
        }
    }
}

fn name_parts(path: &ast::PathExpression) -> impl ExactSizeIterator<Item = &str> {
    path.names.iter().map(|name| name.name.as_str())
}

fn name_strs(path: &ast::PathExpression) -> Vec<&str> {
    name_parts(path).collect()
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
    column_ids: ColumnIds,
    generated_aliases: GeneratedAliases,
    recorded_column_access: prune::ColumnIdSet,
    with_clauses: WithClauses,
    recursion: Recursion,
    expr_context: ExprContext,
    with_expression_columns: Vec<WithExpressionColumn>,
    aggregation: Option<Aggregation>,
    horizontal_aggregate_input: Option<aggregate::HorizontalAggregateInput>,
    enclosing_queries: Vec<EnclosingQuery>,
    match_recognize: MatchRecognizeContext,
    collected_rejections: rejection_priority::CollectedRejections,
    correlation: Option<Rc<CorrelationScope>>,
    // Set while second_pass_item resolves a select item that a GROUP BY expression stands in
    // for: an ungrouped column reference then fails the resolution unreported.
    ungrouped_reference_unreported: bool,
    graph_measure: Option<ddl::property_graph::GraphMeasureContext>,
    graph: graph::GraphQuery,
    enclosure: Enclosure,
    prefetch: table_prefetch::Prefetch<'a>,
    history_timestamps: r::HistoryBoundsEvaluation,
    function_name_errors: FunctionNameErrors,
    facts: StatementFacts,
    defers_body: bool,
    privacy_policy: privacy::PrivacyPolicyReads,
    analytic: AnalyticState<'a>,
    window_clauses: WindowClauses<'a>,
    /// The findings of each select-list column, by column id, while the clauses that read the
    /// list's output resolve.
    select_findings: Vec<(usize, Findings)>,
    select_projects: SelectProjects,
    function_arguments: Vec<ddl::function::FunctionArgument>,
    templated_functions: templated_function::TemplatedFunctions<'a>,
    warnings: WarningSink,
    undeclared: undeclared::UndeclaredParameterLog,
    float_images: float_images::FloatLiteralImages,
    struct_field_spans: std::collections::BTreeMap<usize, Vec<Span>>,
    literal_column_spans: LiteralColumnSpans,
}

#[derive(Default)]
struct LiteralColumnSpans {
    first: Option<(usize, Span)>,
    additional: std::collections::BTreeMap<usize, Span>,
}

impl LiteralColumnSpans {
    fn insert(&mut self, column: usize, span: Span) {
        match &mut self.first {
            None => self.first = Some((column, span)),
            Some((first_column, first_span)) if *first_column == column => *first_span = span,
            Some(_) => {
                self.additional.insert(column, span);
            }
        }
    }

    fn get(&self, column: usize) -> Option<Span> {
        match self.first {
            Some((first_column, span)) if first_column == column => Some(span),
            _ => self.additional.get(&column).copied(),
        }
    }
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
            column_ids: ColumnIds(1),
            generated_aliases: GeneratedAliases::default(),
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
            collected_rejections: rejection_priority::CollectedRejections::default(),
            correlation: None,
            ungrouped_reference_unreported: false,
            graph_measure: None,
            graph: graph::GraphQuery::default(),
            enclosure: Enclosure::default(),
            prefetch: table_prefetch::Prefetch::default(),
            history_timestamps: r::HistoryBoundsEvaluation::Unmeasured,
            function_name_errors: FunctionNameErrors::Immediate,
            facts: StatementFacts::default(),
            defers_body: false,
            privacy_policy: privacy::PrivacyPolicyReads::default(),
            analytic: AnalyticState::default(),
            window_clauses: WindowClauses::of(tree),
            select_findings: Vec::new(),
            select_projects: SelectProjects::default(),
            function_arguments: Vec::new(),
            templated_functions: templated_function::TemplatedFunctions::default(),
            warnings: WarningSink::default(),
            undeclared: undeclared::UndeclaredParameterLog::default(),
            float_images: float_images::FloatLiteralImages::default(),
            struct_field_spans: std::collections::BTreeMap::new(),
            literal_column_spans: LiteralColumnSpans::default(),
        }
    }

    fn defer_body(&mut self) {
        self.defers_body = self.analyze_options.stored_bodies() == crate::StoredBodies::AsCreated;
    }

    fn stored_body_history_timestamps(&self) -> r::HistoryBoundsEvaluation {
        match self.analyze_options.stored_bodies() {
            crate::StoredBodies::AsCreated => r::HistoryBoundsEvaluation::Stored,
            crate::StoredBodies::AsRead => r::HistoryBoundsEvaluation::AtStatementTime,
        }
    }
}

struct ColumnIds(usize);

impl ColumnIds {
    fn new_column_id(&mut self) -> usize {
        let id = self.0;
        self.0 += 1;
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
        r::ResolvedColumn::new_with_collation(
            self.new_column_id(),
            producer,
            name,
            expr.ty().clone(),
            expr.value_collation(),
        )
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

impl ExprContext {
    fn clause(clause: &'static str) -> Self {
        ExprContext {
            clause,
            ..ExprContext::default()
        }
    }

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
            "an expression context whose clause a rejection names must set one"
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

    fn add_deprecation_warning(&mut self, span: Span, kind: DeprecationKind, message: &str) {
        self.warnings.add(kind, span, message, || {
            Position::in_source(self.src, span.start)
        });
    }

    fn fold_env(&self) -> value::FoldEnv<'_> {
        value::FoldEnv::new(
            self.analyze_options.default_time_zone(),
            self.analyze_options.time_zone_offsets(),
            Some(&self.undeclared),
            Some((self.src, &self.float_images)),
        )
        .with_struct_field_spans(&self.struct_field_spans)
    }

    fn record_float_literal_image(
        &mut self,
        digits: Span,
        negated: bool,
        text: &str,
    ) -> r::FloatLiteralId {
        debug_assert_eq!(
            digits.text(self.src),
            text,
            "a float literal's image is its source text"
        );
        self.float_images.record(digits, negated)
    }

    fn new_column_id(&mut self) -> usize {
        self.column_ids.new_column_id()
    }

    fn new_column(
        &mut self,
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
    ) -> r::ResolvedColumn {
        self.column_ids.new_column(producer, name, ty)
    }

    fn new_column_with_collation(
        &mut self,
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        ty: Type,
        collation: crate::types::Collation,
    ) -> r::ResolvedColumn {
        self.column_ids
            .new_column_with_collation(producer, name, ty, collation)
    }

    fn new_column_for_expr(
        &mut self,
        producer: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        expr: &r::Expr,
    ) -> r::ResolvedColumn {
        self.column_ids.new_column_for_expr(producer, name, expr)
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
        context: ExprContext,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = self.enter_context(context);
        let out = f(self);
        self.leave_context(saved);
        out
    }

    /// Resolves `expr` in the plain context of `clause`, as [`ExprContext::clause`] builds it.
    /// Unlike [`Self::in_context`], it adds no closure frame to the recursion.
    fn resolve_expr_in_clause(
        &mut self,
        clause: &'static str,
        expr: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let saved = self.enter_context(ExprContext::clause(clause));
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

    /// Runs `f` with the enclosure `enter` sets, restoring the current one afterwards.
    fn enclosed<T>(
        &mut self,
        enter: impl FnOnce(&mut Enclosure),
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = self.enclosure;
        enter(&mut self.enclosure);
        let out = f(self);
        self.enclosure = saved;
        out
    }

    fn new_subquery_producer(&mut self) -> String {
        self.generated_aliases.subqueries += 1;
        format!("$subquery{}", self.generated_aliases.subqueries)
    }

    fn new_unnest_alias(&mut self) -> String {
        self.generated_aliases.unnests += 1;
        format!("$unnest{}", self.generated_aliases.unnests)
    }
}

/// How many `$subquery` producers and `$unnest` aliases a statement has named.
#[derive(Default)]
struct GeneratedAliases {
    subqueries: usize,
    unnests: usize,
}

/// What resolution learns about a statement that post-resolver rules read.
#[derive(Default)]
struct StatementFacts {
    reads_stored_body: bool,
    with_recursive_placed_before_resolution: bool,
    resolves_measure_aggregate: bool,
}

/// When a builtin rejected by its name is reported.
enum FunctionNameErrors {
    Immediate,
    /// Held, the first one kept, until a script expression is known not to
    /// fold to a constant.
    Deferred(Option<Error>),
}

impl FunctionNameErrors {
    fn reject(&mut self, rejection: Error) -> Result<()> {
        match self {
            FunctionNameErrors::Immediate => Err(rejection),
            FunctionNameErrors::Deferred(held) => {
                held.get_or_insert(rejection);
                Ok(())
            }
        }
    }

    fn take(&mut self) -> Option<Error> {
        match self {
            FunctionNameErrors::Immediate => None,
            FunctionNameErrors::Deferred(held) => held.take(),
        }
    }
}

fn output_columns(namelist: &[NamedColumn]) -> Vec<r::OutputColumn> {
    namelist
        .iter()
        .map(|nc| r::OutputColumn {
            name: if select::select_as::is_value_table(namelist) && !is_internal_alias(&nc.name) {
                "$value".into()
            } else {
                Arc::clone(&nc.name)
            },
            column: nc.column.clone(),
        })
        .collect()
}

fn wrap_in_project(input: r::Scan, exprs: Vec<r::ComputedColumn>) -> r::Scan {
    project(input, exprs, false)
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

fn wrap_in_sorted_project(input: r::Scan, exprs: Vec<r::ComputedColumn>) -> r::Scan {
    project(input, exprs, true)
}

fn wrap_in_filter(input: r::Scan, predicate: r::Expr) -> r::Scan {
    let column_list = input.column_list().to_vec();
    r::Scan::Filter(Box::new(r::FilterScan {
        input: r::ScanSpine::new(input),
        predicate,
        column_list,
    }))
}

fn project(input: r::Scan, exprs: Vec<r::ComputedColumn>, sorted: bool) -> r::Scan {
    if exprs.is_empty() {
        return input;
    }
    let mut column_list = input.column_list().to_vec();
    column_list.extend(exprs.iter().map(|c| c.column.clone()));
    if sorted {
        stable_sort::sort_by_key(&mut column_list, |c| c.id);
    }
    project_scan(input, exprs, column_list)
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

fn wrap_in_with(query: r::Scan, entries: Vec<r::WithEntry>, recursive: bool) -> r::Scan {
    let column_list = query.column_list().to_vec();
    r::Scan::With(r::WithScan {
        entries,
        is_ordered: query.is_ordered(),
        query: Box::new(query),
        column_list,
        recursive,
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
    use crate::dialect::ErrorExt as _;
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
                "ERROR: The LIKE ANY|SOME|ALL operator does not support subquery expression as \
                 patterns. Patterns must be string or bytes; did you mean LIKE ANY (pattern1, \
                 pattern2, ...)? [at 1:22]",
            ),
            (
                "CREATE TABLE test.t (x INT64, CHECK (x > 0))",
                AnalysisKind::FeatureNotEnabled,
                "ERROR: CHECK constraints are not supported [at 1:31]",
            ),
            (
                "SELECT 1 LIMIT 1+1",
                AnalysisKind::InvalidClauseArgument,
                "ERROR: LIMIT expects an integer literal or parameter [at 1:16]",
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
            assert_eq!(err.upstream_string(), upstream, "{sql}");
        }
    }
}
