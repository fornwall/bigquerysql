use crate::analysis::{DeprecationKind, WarningSink};
use crate::ast;
use crate::catalog::{Catalog, CatalogError};
use crate::error::{Error, Position, Result, Span};
use crate::options::AnalyzeOptions;
use crate::product::rejection_priority;
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

mod aggregate;
pub(crate) mod alter;
pub(crate) mod analyses;
mod analytic;
mod array;
mod assert;
mod bucket;
mod column_default;
mod connection;
mod constant_value;
mod create_function;
mod create_property_graph;
mod data_movement;
mod ddl;
mod dml;
mod entity;
mod expr;
mod float_images;
pub(crate) mod functions;
mod grant;
mod graph;
mod hint_or_option;
mod index;
mod join;
pub(crate) mod key_before_analysis;
mod limit;
mod match_recognize;
mod model;
mod namespace;
mod order_by;
mod pipe;
mod privacy;
mod procedure_call;
pub(crate) mod procedure_options;
mod prune;
mod query;
mod row_access_policy;
mod scope;
mod select;
mod select_as;
mod select_dot_star;
mod set_op;
pub(crate) mod standalone;
mod star;
mod statement;
pub(crate) mod stored_body_reads;
mod table_op;
pub(crate) mod table_prefetch;
mod table_scan;
mod tablesample;
mod templated_function;
mod time_travel;
mod transaction;
pub(crate) mod tvf;
mod type_parameters;
pub(crate) mod types;
mod undeclared;
mod value;
mod view;
mod with;

pub use aggregate::is_an_unregistered_differential_privacy_function;
pub(crate) use aggregate::reject_struct_group_by_key;
pub(crate) use constant_value::{folded_constant, folded_constant_with_parameters};
pub(crate) use ddl::is_constant_expression;
pub use functions::is_a_report_format_refusal;
pub(crate) use prune::{ColumnIdSet, referenced_column_ids};

use aggregate::{Aggregation, EnclosingQuery, PrivacyMode};
use analytic::AnalyticState;
use limit::LimitOperandClause;
use match_recognize::MatchRecognizeState;
use order_by::{
    ORDER_BY_PRODUCER, SortKey, classify_sort_key, null_order_mode, order_by_item,
    reject_order_by_collate, wrap_in_order_by,
};
use scope::{
    CorrelationScope, Lookup, NameList, NamedColumn, RangeVariable, Scope, SharedNames, TableNames,
    is_internal_alias, lookup_with_pseudo,
};
use select::{
    DistinctSite, SelectFinding, SelectForm, SelectItem, SelectProjects,
    deferred_select_item_findings, output_name,
};
use select_dot_star::DeferredDotStar;
use star::{StarDomain, StarReplacements};
pub(crate) use statement::{analyze, analyze_request};
use with::{NamedSubqueries, RecursiveRefInfo, UniqueWithAliases};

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

    const fn table_option_site(self) -> crate::product::ddl_option::OptionSite {
        use crate::product::ddl_option::OptionSite;
        match self {
            Self::CreateExternalTable => OptionSite::ExternalTable,
            Self::LoadData => OptionSite::LoadDataTable,
            _ => OptionSite::Table,
        }
    }

    const fn column_option_site(self) -> crate::product::ddl_option::OptionSite {
        use crate::product::ddl_option::OptionSite;
        match self {
            Self::LoadData => OptionSite::LoadDataColumn,
            _ => OptionSite::Column,
        }
    }

    #[cfg(test)]
    const fn after(self) -> Option<Self> {
        match self {
            Self::CreateTable => Some(Self::CreateTableAsSelect),
            Self::CreateTableAsSelect => Some(Self::CreateExternalTable),
            Self::CreateExternalTable => Some(Self::CreateSnapshotTable),
            Self::CreateSnapshotTable => Some(Self::LoadData),
            Self::LoadData => Some(Self::CreateModel),
            Self::CreateModel => Some(Self::CreateView),
            Self::CreateView => Some(Self::CreateMaterializedView),
            Self::CreateMaterializedView => Some(Self::CreateSchema),
            Self::CreateSchema => Some(Self::CreateFunction),
            Self::CreateFunction => Some(Self::CreateTableFunction),
            Self::CreateTableFunction => Some(Self::CreateProcedure),
            Self::CreateProcedure => Some(Self::CreatePropertyGraph),
            Self::CreatePropertyGraph => Some(Self::CreateRowAccessPolicy),
            Self::CreateRowAccessPolicy => Some(Self::CreateRowPolicy),
            Self::CreateRowPolicy => Some(Self::Insert),
            Self::Insert => Some(Self::Delete),
            Self::Delete => Some(Self::Update),
            Self::Update => None,
        }
    }

    #[cfg(test)]
    fn all() -> impl Iterator<Item = Self> {
        std::iter::successors(Some(Self::CreateTable), |written| written.after())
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
    next_subquery_id: usize,
    next_unnest_id: usize,
    recorded_column_access: prune::ColumnIdSet,
    named_subqueries: NamedSubqueries,
    recursive_ref_info: Vec<RecursiveRefInfo>,
    unique_with_aliases: UniqueWithAliases,
    expr_depth: usize,
    stack: crate::stack::StackRoom,
    expr_context: ExprContext,
    with_expression_columns: Vec<WithExpressionColumn>,
    aggregation: Option<Aggregation>,
    horizontal_aggregate_input: Option<aggregate::HorizontalAggregateInput>,
    enclosing_queries: Vec<EnclosingQuery>,
    match_recognize: Option<Box<MatchRecognizeState>>,
    match_recognize_subquery: Option<match_recognize::MatchRecognizeSubquery>,
    match_recognize_refusals: Vec<match_recognize::CorrelatedAccessRefusal>,
    collected_rejections: rejection_priority::CollectedRejections,
    correlation: Option<Rc<CorrelationScope>>,
    active_property_graph: Option<std::sync::Arc<dyn crate::catalog::PropertyGraph>>,
    graph_measure: Option<create_property_graph::GraphMeasureContext>,
    graph_anonymous_element_count: usize,
    graph_call_captures: Vec<NamedColumn>,
    group_rows_parent: bool,
    analyzing_partition_by: Option<PartitioningClause>,
    prefetch_root: Option<ast::visit::Node<'a>>,
    prefetch_callers: Vec<ast::visit::Node<'a>>,
    clauses_left_out_of_the_prefetch: Vec<Span>,
    in_a_column_default_expression: bool,
    query_parameters_refused_because: Option<&'static str>,
    resolving_query_snapshot: bool,
    resolving_request_option: bool,
    history_timestamps: r::HistoryBoundsEvaluation,
    script_expression: bool,
    script_function_refusal: Option<Error>,
    reads_a_stored_body: bool,
    with_recursive_placed_before_resolution: bool,
    resolves_the_measure_aggregate: bool,
    defers_a_body: bool,
    reads_a_privacy_policy: bool,
    privacy_policy_entries: Vec<String>,
    analytic: AnalyticState,
    select_findings: Vec<SelectFinding>,
    select_projects: SelectProjects,
    function_arguments: Vec<create_function::FunctionArgument>,
    templated_function_path: Vec<Vec<String>>,
    templated_function_project: Option<&'a str>,
    templated_specializations: Vec<templated_function::TemplatedSpecialization>,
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
    fn new(catalog: &'a dyn Catalog, src: &'a str, analyze_options: &'a AnalyzeOptions) -> Self {
        Analyzer {
            catalog,
            src,
            analyze_options,
            column_ids: ColumnIds(1),
            next_subquery_id: 1,
            next_unnest_id: 1,
            recorded_column_access: prune::ColumnIdSet::default(),
            named_subqueries: NamedSubqueries::default(),
            unique_with_aliases: UniqueWithAliases::default(),
            recursive_ref_info: Vec::new(),
            expr_depth: 0,
            stack: crate::stack::StackRoom::of_this_thread(),
            expr_context: ExprContext::default(),
            with_expression_columns: Vec::new(),
            aggregation: None,
            horizontal_aggregate_input: None,
            enclosing_queries: Vec::new(),
            match_recognize: None,
            match_recognize_subquery: None,
            match_recognize_refusals: Vec::new(),
            collected_rejections: rejection_priority::CollectedRejections::default(),
            correlation: None,
            active_property_graph: None,
            graph_measure: None,
            graph_anonymous_element_count: 0,
            graph_call_captures: Vec::new(),
            group_rows_parent: false,
            analyzing_partition_by: None,
            prefetch_root: None,
            prefetch_callers: Vec::new(),
            clauses_left_out_of_the_prefetch: Vec::new(),
            in_a_column_default_expression: false,
            query_parameters_refused_because: None,
            resolving_query_snapshot: false,
            resolving_request_option: false,
            history_timestamps: r::HistoryBoundsEvaluation::Unmeasured,
            script_expression: false,
            script_function_refusal: None,
            reads_a_stored_body: false,
            with_recursive_placed_before_resolution: false,
            resolves_the_measure_aggregate: false,
            defers_a_body: false,
            reads_a_privacy_policy: false,
            privacy_policy_entries: Vec::new(),
            analytic: AnalyticState::default(),
            select_findings: Vec::new(),
            select_projects: SelectProjects::default(),
            function_arguments: Vec::new(),
            templated_function_path: Vec::new(),
            templated_function_project: None,
            templated_specializations: Vec::new(),
            warnings: WarningSink::default(),
            undeclared: undeclared::UndeclaredParameterLog::default(),
            float_images: float_images::FloatLiteralImages::default(),
            struct_field_spans: std::collections::BTreeMap::new(),
            literal_column_spans: LiteralColumnSpans::default(),
        }
    }

    fn defer_the_body(&mut self) {
        self.defers_a_body =
            self.analyze_options.stored_bodies() == crate::service::StoredBodies::AsCreated;
    }

    fn stored_body_history_timestamps(&self) -> r::HistoryBoundsEvaluation {
        match self.analyze_options.stored_bodies() {
            crate::service::StoredBodies::AsCreated => r::HistoryBoundsEvaluation::Stored,
            crate::service::StoredBodies::AsRead => r::HistoryBoundsEvaluation::AtStatementTime,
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

    fn refusing_clause(&self) -> &'static str {
        debug_assert!(
            !self.clause.is_empty(),
            "an expression context whose clause a refusal names must set one"
        );
        self.clause
    }

    fn ungrouped_reference_clause(&self) -> &'static str {
        if self.is_post_distinct {
            "ORDER BY clause"
        } else {
            self.refusing_clause()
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

const QUERY_PRODUCER: &str = "$query";

const PRE_PROJECT_PRODUCER: &str = "$preproject";

impl Analyzer<'_> {
    fn finish_statement(&mut self, mut stmt: r::Statement) -> r::Statement {
        prune::prune(&mut stmt, std::mem::take(&mut self.recorded_column_access));
        stmt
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
            Some(float_images::WrittenFloats::new(
                self.src,
                &self.float_images,
            )),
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
            "the image upstream caches for a float literal is the very source text the lexer \
             sliced, so a span recovers it and nothing has to copy the digits into the resolved \
             tree"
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
        if self.expr_depth >= MAX_EXPR_RESOLUTION_DEPTH || !self.stack.has_room() {
            return Err(crate::stack::out_of_stack_space_resolving());
        }
        self.expr_depth += 1;
        let out = f(self);
        self.expr_depth -= 1;
        out
    }

    fn in_context<T>(
        &mut self,
        context: ExprContext,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = std::mem::replace(&mut self.expr_context, context);
        let out = f(self);
        self.expr_context = saved;
        out
    }

    fn in_partition_by<T>(
        &mut self,
        clause: PartitioningClause,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = self.analyzing_partition_by.replace(clause);
        let out = f(self);
        self.analyzing_partition_by = saved;
        out
    }

    fn new_subquery_producer(&mut self) -> String {
        let id = self.next_subquery_id;
        self.next_subquery_id += 1;
        format!("$subquery{id}")
    }

    fn new_unnest_alias(&mut self) -> String {
        let id = self.next_unnest_id;
        self.next_unnest_id += 1;
        format!("$unnest{id}")
    }
}

fn output_columns(namelist: &[NamedColumn]) -> Vec<r::OutputColumn> {
    namelist
        .iter()
        .map(|nc| r::OutputColumn {
            name: if select_as::is_value_table(namelist) && !is_internal_alias(&nc.name) {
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
        column_list.sort_by_key(|c| c.id);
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
    fn every_written_statement_reads_the_same_inside_a_sentence_as_at_its_head() {
        for written in WrittenStatement::all() {
            let name = written.name();
            let bytes = name.as_bytes();
            assert!(
                bytes.len() >= 2 && bytes[1].is_ascii_uppercase(),
                "a statement type written mid-sentence is lower-cased on its first character \
                 unless the second is already upper-case, and {name:?} is not spelled so",
            );
        }
    }

    #[test]
    fn the_written_statements_upstream_allows_an_external_source_for() {
        for written in WrittenStatement::all() {
            assert_eq!(
                written.allows_external_source(),
                written.name() == "CREATE EXTERNAL TABLE",
                "AUX LOAD DATA is the second statement type this predicate answers true for \
                 upstream, so porting one owes this arm everything it gates",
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
    fn differential_privacy_advanced_signatures_stay_disabled_in_bigquery() {
        let catalog = SimpleCatalog::new()
            .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
        let prefix = "SELECT WITH DIFFERENTIAL_PRIVACY \
            OPTIONS(epsilon=1.0, delta=0.01, privacy_unit_column=x) ";
        for suffix in [
            "COUNT(*, report_format=>'JSON') FROM t",
            "COUNT(*, epsilon=>0.5) FROM t",
        ] {
            let sql = format!("{prefix}{suffix}");
            let error = crate::analyze(&sql, &catalog).unwrap_err();
            assert!(
                error.message().starts_with(
                    "No matching signature for aggregate operator COUNT(*) in \
                     DIFFERENTIAL_PRIVACY context"
                ),
                "{error:?}"
            );
        }

        let sql = format!("{prefix}COUNT(* WITH REPORT(FORMAT=JSON)) FROM t");
        let error = crate::analyze(&sql, &catalog).unwrap_err();
        assert_eq!(
            error.message(),
            "WITH REPORT is not allowed for function COUNT"
        );
    }

    #[test]
    fn collate_attaches_and_removes_a_typed_value_annotation() {
        for (sql, expected) in [
            ("SELECT COLLATE('a', 'und:ci') AS s", Collation::UndCi),
            (
                "SELECT COLLATE(COLLATE('a', 'und:ci'), '') AS s",
                Collation::Unspecified,
            ),
        ] {
            let analysis = analyze_bigquery(sql);
            let r::Statement::Query(query) = analysis.statement() else {
                panic!("expected a query");
            };
            assert_eq!(query.output_columns[0].column.collation, expected, "{sql}");
            let call = analysis
                .statement()
                .descendants()
                .filter_map(Node::as_expr)
                .find(|expr| {
                    matches!(
                        expr,
                        r::Expr::FunctionCall { function, .. } if function.name() == "collate"
                    )
                })
                .expect("a COLLATE call");
            assert_eq!(call.value_collation(), expected, "{sql}");
        }
    }

    #[test]
    fn collate_preserves_bigquery_argument_and_name_errors() {
        for (sql, span, message) in [
            (
                "SELECT COLLATE('a', 1)",
                Some(Span::new(7, 22)),
                "The second argument of COLLATE() must be a string literal",
            ),
            (
                "SELECT COLLATE('a', 'en:ci')",
                None,
                "Collation 'en:ci' in collate function is not supported.",
            ),
        ] {
            let error = crate::analyze(sql, &SimpleCatalog::new()).unwrap_err();
            assert_eq!(error.span(), span, "{sql}: {error:?}");
            assert_eq!(error.message(), message, "{sql}");
        }
    }

    fn collated_catalog() -> SimpleCatalog {
        SimpleCatalog::new()
            .with_table(SimpleTable::new(
                "t",
                vec![
                    Column::new("u", Type::String).with_collation(Collation::UndCi),
                    Column::new("b", Type::String).with_collation(Collation::named("binary")),
                ],
            ))
            .with_table(SimpleTable::new(
                "tb",
                vec![Column::new("u", Type::String).with_collation(Collation::named("binary"))],
            ))
    }

    fn analyze_collated(sql: &str) -> crate::Analysis {
        crate::analyze(sql, &collated_catalog()).unwrap()
    }

    #[test]
    fn expression_collations_propagate_through_calls_arrays_and_case() {
        #[rustfmt::skip]
        let cases = [
            ("SELECT CONCAT(u, 'x') AS x FROM t", Collation::UndCi),
            ("SELECT [u] AS x FROM t", Collation::Children(vec![Collation::UndCi].into())),
            ("SELECT [u][OFFSET(0)] AS x FROM t", Collation::UndCi),
            ("SELECT CASE WHEN true THEN u ELSE 'x' END AS x FROM t", Collation::UndCi),
            ("SELECT CASE u WHEN 'X' THEN u ELSE 'x' END AS x FROM t", Collation::UndCi),
            ("SELECT MIN(u) AS x FROM t", Collation::UndCi),
            ("SELECT ARRAY_AGG(u) AS x FROM t", Collation::Children(vec![Collation::UndCi].into())),
            ("SELECT MIN(u) OVER () AS x FROM t", Collation::UndCi),
        ];
        for (sql, expected) in cases {
            let analysis = analyze_collated(sql);
            let r::Statement::Query(query) = analysis.statement() else {
                panic!("expected a query");
            };
            assert_eq!(query.output_columns[0].column.collation, expected, "{sql}");
        }
    }

    #[test]
    fn comparisons_and_value_case_carry_operation_collation() {
        for (sql, function) in [
            ("SELECT u = 'X' FROM t", "$equal"),
            (
                "SELECT CASE u WHEN 'X' THEN 1 ELSE 2 END FROM t",
                "$case_with_value",
            ),
        ] {
            let analysis = analyze_collated(sql);
            let call = analysis
                .statement()
                .descendants()
                .filter_map(Node::as_expr)
                .find(|expr| {
                    matches!(
                        expr,
                        r::Expr::FunctionCall { function: found, .. }
                            if found.name() == function
                    )
                })
                .expect("the lowered call");
            let r::Expr::FunctionCall { collation_list, .. } = call else {
                unreachable!("the selected expression is a call")
            };
            assert_eq!(collation_list.operation(), Some(&Collation::UndCi), "{sql}");
        }
    }

    #[test]
    fn expression_collation_conflicts_are_analysis_errors() {
        let sql = "SELECT CONCAT(u, b) FROM t";
        let error = crate::analyze(sql, &collated_catalog()).unwrap_err();
        assert_eq!(error.span(), Some(Span::new(7, 19)));
        assert_eq!(
            error.message(),
            "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 \
             (\"binary\") in function CONCAT is not compatible with other arguments"
        );
    }

    #[test]
    fn a_column_built_from_the_empty_bigquery_spec_conflicts_with_nothing() {
        let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
            "coll_t",
            vec![
                Column::new("b", Type::String).with_collation(Collation::named("")),
                Column::new("u", Type::String).with_collation(Collation::named("und:ci")),
            ],
        ));
        for sql in [
            "SELECT CONCAT(b, u) FROM coll_t",
            "SELECT CONCAT(u, b) FROM coll_t",
            "SELECT b = u FROM coll_t",
            "SELECT 1 FROM coll_t JOIN (SELECT COLLATE('x', 'und:ci') AS b) s USING (b)",
        ] {
            let answer = crate::analyze(sql, &catalog);
            assert!(
                answer.is_ok(),
                "`{sql}` — dry runs of 2026-07-31 accepted every one of these outright against \
                 a real `sq_scratch.coll_t (b STRING COLLATE '', u STRING COLLATE \
                 'und:ci')`. A `COLLATE ''` column carries no collation in BigQuery and \
                 conflicts with nothing, so `Collation::named(\"\")` must not hand the \
                 catalog `Collation::named(\"binary\")`, which does conflict with `und:ci` \
                 and which no BigQuery spec names. Got: {:?}",
                answer.err()
            );
        }
        let expression_keys = "SELECT 1 FROM (SELECT COLLATE('a', 'und:ci') AS k) a \
                               JOIN (SELECT COLLATE('b', '') AS k) b USING (k)";
        assert!(
            crate::analyze(expression_keys, &SimpleCatalog::new()).is_ok(),
            "the same fact through the COLLATE function, which the service also accepted \
             outright on 2026-07-31 — and which it refuses with \
             `Column 'k' in USING has types that do not support equality comparison: STRING` \
             once the right-hand spec is `'binary'` instead"
        );
    }

    #[test]
    fn relational_keys_and_subqueries_carry_value_collations() {
        let grouped = analyze_collated("SELECT u, COUNT(*) FROM t GROUP BY u");
        let aggregate = first!(grouped, Node::Scan(r::Scan::Aggregate(scan)) => scan);
        assert_eq!(
            collations(aggregate.base.key_collations()),
            [Collation::UndCi]
        );
        assert_eq!(
            aggregate.base.group_by_list[0].column.collation,
            Collation::UndCi
        );

        let ordered = analyze_collated("SELECT u FROM t ORDER BY u");
        let order_by = first!(ordered, Node::Scan(r::Scan::OrderBy(scan)) => scan);
        assert_eq!(order_by.items[0].collation, Collation::UndCi);

        let windowed =
            analyze_collated("SELECT ROW_NUMBER() OVER (PARTITION BY u ORDER BY u) FROM t");
        let group = first!(windowed, Node::AnalyticFunctionGroup(group) => group);
        assert_eq!(
            collations(group.partition_by.as_ref().unwrap().key_collations()),
            [Collation::UndCi]
        );
        assert_eq!(
            group.order_by.as_ref().unwrap().order_by_item_list[0].collation,
            Collation::UndCi
        );

        let in_query = analyze_collated("SELECT u IN (SELECT 'x') FROM t");
        let subquery = first!(in_query, Node::Expr(r::Expr::SubqueryExpr(expr)) => expr);
        assert_eq!(subquery.in_collation, Collation::UndCi);
    }

    fn collations<'a>(list: impl Iterator<Item = &'a Collation>) -> Vec<Collation> {
        list.cloned().collect()
    }

    fn only_aggregate_scan(analysis: &crate::Analysis) -> &r::AggregateScan {
        let mut scans = analysis
            .statement()
            .descendants()
            .filter_map(|node| match node {
                Node::Scan(r::Scan::Aggregate(scan)) => Some(scan),
                _ => None,
            });
        let scan = scans
            .next()
            .expect("SELECT DISTINCT lowers to an AggregateScan");
        assert!(scans.next().is_none(), "exactly one aggregate scan");
        scan
    }

    #[test]
    fn select_distinct_carries_collation_onto_the_columns_it_mints() {
        let one = analyze_collated("SELECT DISTINCT u FROM t");
        let scan = only_aggregate_scan(&one);
        assert_eq!(
            scan.base.group_by_list[0].column.collation,
            Collation::UndCi,
            "the minted $distinct column takes the annotated type, so it keeps und:ci"
        );
        assert_eq!(
            collations(scan.base.key_collations()),
            [Collation::UndCi],
            "the collation list is set for a DISTINCT aggregate scan like any other"
        );

        let mixed = analyze_collated("SELECT DISTINCT 'x', u FROM t");
        assert_eq!(
            collations(only_aggregate_scan(&mixed).base.key_collations()),
            [Collation::Unspecified, Collation::UndCi],
            "an unannotated group-by element becomes an empty placeholder once any element \
             carries a collation"
        );

        let uncollated = analyze_collated("SELECT DISTINCT 1, 'abc' FROM t");
        assert!(
            collations(only_aggregate_scan(&uncollated).base.key_collations()).is_empty(),
            "the list stays empty when no group-by element carries a collation"
        );

        let ordered = analyze_collated("SELECT DISTINCT u FROM t ORDER BY u");
        let order_by = first!(ordered, Node::Scan(r::Scan::OrderBy(scan)) => scan);
        assert_eq!(
            order_by.items[0].collation,
            Collation::UndCi,
            "ORDER BY reads its collation off the post-DISTINCT column"
        );
    }

    #[test]
    fn set_operations_and_full_using_joins_propagate_collation() {
        let set = analyze_collated("SELECT u AS x FROM t UNION ALL SELECT 'x'");
        let set_scan = first!(set, Node::Scan(r::Scan::SetOperation(scan)) => scan);
        assert_eq!(set_scan.column_list[0].collation, Collation::UndCi);

        let joined = analyze_collated("SELECT u FROM t AS a FULL JOIN t AS z USING (u)");
        let r::Statement::Query(query) = joined.statement() else {
            panic!("expected a query");
        };
        assert_eq!(query.output_columns[0].column.collation, Collation::UndCi);
    }

    #[test]
    fn relational_collation_conflicts_are_exact_analysis_errors() {
        for (sql, span, message) in [
            (
                "SELECT u AS x FROM t UNION ALL SELECT b FROM t",
                Some(Span::new(0, 46)),
                "Collation conflict: \"binary\" vs. \"und:ci\"; in column 1, item 2 of set operation scan",
            ),
            (
                "SELECT b IN (SELECT u FROM t) FROM t",
                Some(Span::new(13, 28)),
                "Collation conflict: \"binary\" vs. \"und:ci\". Collation for IN operator is \
                 different on input expr (\"binary\") and subquery column (\"und:ci\")",
            ),
        ] {
            let error = crate::analyze(sql, &collated_catalog()).unwrap_err();
            assert_eq!(error.span(), span, "{sql}: {error:?}");
            assert_eq!(error.message(), message, "{sql}");
        }
        #[rustfmt::skip]
        const CONFLICTS: &[(&str, &str)] = &[
            ("SELECT COLLATE('a','en:ci') AS k UNION ALL SELECT COLLATE('b','fr:ci')",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of set operation scan at [1:1]"),
            ("SELECT COLLATE('a','fr:ci') AS k UNION ALL SELECT COLLATE('b','en:ci')",
             "Collation conflict: \"en:ci\" vs. \"fr:ci\"; in column 1, item 2 of set operation scan at [1:1]"),
            ("SELECT COLLATE('a','en:ci') AS k UNION ALL SELECT COLLATE('b','en:ci') UNION ALL SELECT COLLATE('c','fr:ci')",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 3 of set operation scan at [1:1]"),
            ("SELECT COLLATE('a','en:ci') IN (SELECT COLLATE('b','fr:ci'))",
             "Collation conflict: \"en:ci\" vs. \"fr:ci\". Collation for IN operator is different on input expr (\"en:ci\") and subquery column (\"fr:ci\") at [1:33]"),
            ("SELECT COLLATE('a','fr:ci') IN (SELECT COLLATE('b','en:ci'))",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation for IN operator is different on input expr (\"fr:ci\") and subquery column (\"en:ci\") at [1:33]"),
            ("SELECT CONCAT(COLLATE('a','en:ci'), COLLATE('b','fr:ci'))",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function CONCAT is not compatible with other arguments at [1:8]"),
            ("SELECT CONCAT(COLLATE('a','fr:ci'), COLLATE('b','en:ci'))",
             "Collation conflict: \"en:ci\" vs. \"fr:ci\". Collation on argument 2 (\"en:ci\") in function CONCAT is not compatible with other arguments at [1:8]"),
            ("SELECT COLLATE('a','en:ci') IN UNNEST([COLLATE('b','fr:ci')])",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function IN UNNEST is not compatible with other arguments at [1:29]"),
            ("SELECT COLLATE('a','en:ci') LIKE ANY UNNEST([COLLATE('b','fr:ci')])",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function LIKE ANY UNNEST is not compatible with other arguments at [1:29]"),
            ("SELECT COLLATE('a','en:ci') LIKE ALL UNNEST([COLLATE('b','fr:ci')])",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function LIKE ALL UNNEST is not compatible with other arguments at [1:29]"),
            ("SELECT COLLATE('a','en:ci') NOT LIKE ANY UNNEST([COLLATE('b','fr:ci')])",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function NOT LIKE ANY UNNEST is not compatible with other arguments at [1:33]"),
            ("SELECT COLLATE('a','en:ci') NOT LIKE ALL UNNEST([COLLATE('b','fr:ci')])",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function NOT LIKE ALL UNNEST is not compatible with other arguments at [1:33]"),
            ("SELECT RANGE_BUCKET(COLLATE('a','en:ci'), [COLLATE('b','fr:ci')])",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function RANGE_BUCKET is not compatible with other arguments at [1:8]"),
            ("SELECT ARRAY_TO_STRING([COLLATE('a','en:ci')], COLLATE(',','fr:ci'))",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function ARRAY_TO_STRING is not compatible with other arguments at [1:8]"),
            ("SELECT ARRAY_FIRST([COLLATE('a','en:ci')]) = COLLATE('b','fr:ci')",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function = is not compatible with other arguments at [1:8]"),
            ("SELECT [COLLATE('a','en:ci')][OFFSET(0)] = COLLATE('b','fr:ci')",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function = is not compatible with other arguments at [1:8]"),
        ];
        for &(sql, reply) in CONFLICTS {
            let error = crate::analyze(sql, &collated_catalog()).unwrap_err();
            let position = error
                .position()
                .expect("a resolver gate carries a position");
            assert_eq!(
                format!("{} at [{position}]", error.message()),
                reply,
                "`{sql}` — a merge conflict prints the <in> annotation before the <out> one, \
                 and which operand is <in> belongs to the call site: a set operation and a \
                 function call merge each item into the accumulated result and so name the \
                 incoming collation first, while IN hands the subquery column in before the \
                 input expr and so names the input expr first. An argument sentence's \
                 parenthetical is the argument's *merged* annotation, not the expression's, \
                 so `IN UNNEST([COLLATE('b','fr:ci')])` reads `argument 2 (\"fr:ci\")` and \
                 not `(<\"fr:ci\">)` — a shape CONCAT cannot show, which is why the six \
                 signatures whose array argument can be blamed each have a row, and the \
                 ARRAY_FIRST and OFFSET rows show the blame landing on the enclosing call \
                 instead. A recursive scan has a fourth site that never reaches the merge; \
                 recursive_scan_collation_conflicts_are_exact_analysis_errors pins it. Every \
                 row is what bigquerytest-503519 answered to a dry run on 2026-07-31."
            );
        }
    }

    #[test]
    fn recursive_scan_collation_conflicts_are_exact_analysis_errors() {
        #[rustfmt::skip]
        const RECURSIVE_CONFLICTS: &[(&str, &str)] = &[
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:66]"),
            ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT COLLATE(x,'und:ci') FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"null\" vs. \"{Collation:\"und:ci\"}\"; in column 1 of recursive scan at [1:48]"),
            ("WITH RECURSIVE r AS (SELECT 1 AS n, COLLATE('a','und:ci') AS x UNION ALL SELECT n+1, 'b' FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 2 of recursive scan at [1:74]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION DISTINCT SELECT 'b' FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:71]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL (SELECT 'b' FROM r WHERE false)) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:67]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT COLLATE('b','und:ci') UNION ALL SELECT 'c' FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:105]"),
            ("WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT 'b' UNION ALL SELECT COLLATE(x,'und:ci') FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"null\" vs. \"{Collation:\"und:ci\"}\"; in column 1 of recursive scan at [1:69]"),
            ("WITH RECURSIVE r AS (SELECT [COLLATE('a','und:ci')] AS x UNION ALL SELECT ['b'] FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"<{Collation:\"und:ci\"}>\" vs. \"null\"; in column 1 of recursive scan at [1:68]"),
            ("WITH RECURSIVE r AS (SELECT STRUCT(COLLATE('a','und:ci') AS f, 1 AS g) AS x UNION ALL SELECT STRUCT('b' AS f, 2 AS g) FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"<{Collation:\"und:ci\"},_>\" vs. \"null\"; in column 1 of recursive scan at [1:87]"),
            ("WITH RECURSIVE r AS (SELECT STRUCT(COLLATE('a','und:ci') AS f, 'z' AS g) AS x UNION ALL SELECT STRUCT('b' AS f, 'y' AS g) FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"<{Collation:\"und:ci\"},_>\" vs. \"null\"; in column 1 of recursive scan at [1:89]"),
            ("WITH RECURSIVE r AS (SELECT STRUCT('a' AS f, COLLATE('b','und:ci') AS g) AS x UNION ALL SELECT STRUCT(COLLATE('c','und:ci') AS f, 'd' AS g) FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"<_,{Collation:\"und:ci\"}>\" vs. \"<{Collation:\"und:ci\"},_>\"; in column 1 of recursive scan at [1:89]"),
            ("CREATE VIEW sq_scratch.v_collrec AS WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:102]"),
            ("CREATE TABLE sq_scratch.t_collrec AS WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:103]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','en:ci') AS x UNION ALL SELECT COLLATE(x,'fr:ci') FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of recursive scan at [1:22]"),
            ("WITH RECURSIVE r AS (SELECT STRUCT(COLLATE('a','en:ci') AS f) AS x UNION ALL SELECT STRUCT(COLLATE('b','fr:ci') AS f) FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of recursive scan at [1:22]"),
            ("WITH RECURSIVE r AS (SELECT [COLLATE('a','en:ci')] AS x UNION ALL SELECT [COLLATE('b','fr:ci')] FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of recursive scan at [1:22]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS p, COLLATE('b','en:ci') AS q UNION ALL SELECT 'c', COLLATE(q,'fr:ci') FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 2, item 2 of recursive scan at [1:22]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','en:ci') AS x UNION ALL SELECT COLLATE('b','fr:ci') UNION ALL SELECT x FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column 1, item 2 of set operation scan at [1:22]"),
            ("WITH w AS (SELECT COLLATE('a','en:ci') AS x) SELECT CONCAT(x, COLLATE('b','fr:ci')) FROM w",
             "Collation conflict: \"fr:ci\" vs. \"en:ci\". Collation on argument 2 (\"fr:ci\") in function CONCAT is not compatible with other arguments at [1:53]"),
            ("WITH w AS (SELECT COLLATE('a','und:ci') AS x) SELECT CONCAT(x, COLLATE('b','binary')) FROM w",
             "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 (\"binary\") in function CONCAT is not compatible with other arguments at [1:54]"),
        ];
        for &(sql, reply) in RECURSIVE_CONFLICTS {
            let error = crate::analyze(sql, &SimpleCatalog::new()).unwrap_err();
            let position = error
                .position()
                .expect("a resolver gate carries a position");
            assert_eq!(
                format!("{} at [{position}]", error.message()),
                reply,
                "`{sql}` — a recursive scan reaches three conflict sites. Two are the \
                 annotation merge: the seeds are wrapped in an inner set operation whose \
                 propagation raises `… of set operation scan`, and the recursive scan's own \
                 propagation raises `; in column N, item 2 of recursive scan` (only item 2 \
                 can ever be named). Both carry the set operation's position, which starts \
                 at its first input, past any `(`. A merge conflict needs both sides \
                 specified, so an absent map on either side survives the merge and is caught \
                 by the third site instead: a hand-composed HasEqualAnnotations loop with no \
                 <in>/<out> ordering, positioned at the recursive term's query, printing the \
                 raw annotation map — so a leaf reads `{{Collation:\"und:ci\"}}` where the \
                 merge reads `und:ci`, an absent map reads `null` where the merge reads \
                 `<null>`, and a composite reads `<…>` with empty fields already `_`. The two \
                 loops do not interleave: every column is merged before any column is \
                 compared, so a column-2 merge conflict outranks a column-1 inequality. Every \
                 row is what bigquerytest-503519 answered to a dry run on 2026-07-31."
            );
        }
        for sql in [
            "WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT x FROM r WHERE false) SELECT * FROM r",
            "WITH w AS (SELECT COLLATE('a','und:ci') AS x) SELECT x FROM w",
        ] {
            assert!(
                crate::analyze(sql, &SimpleCatalog::new()).is_ok(),
                "`{sql}` — the service accepted this outright on 2026-07-31. A reference to a \
                 named subquery mints fresh columns from the entry's annotated type, so the \
                 collation survives the reference; a recursive self-reference that lost it \
                 would turn this accept into a fabricated conflict"
            );
        }
        let nested = "SELECT (WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL \
                      SELECT 'b' FROM r WHERE false) SELECT x FROM r LIMIT 1)";
        let error = crate::analyze(nested, &SimpleCatalog::new()).unwrap_err();
        assert_eq!(
            error.message(),
            "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS \
             SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            "the service answers the nesting sentence for this, and for the same subquery inside \
             an outer WITH RECURSIVE (dry runs 2026-07-31), ahead of the recursive scan's \
             collation conflict"
        );
    }

    #[test]
    fn an_explicit_cast_ends_its_operands_collation() {
        #[rustfmt::skip]
        const CAST_ENDS_COLLATION: &[(&str, &str)] = &[
            ("SELECT CONCAT(COLLATE('a','und:ci'), COLLATE('b','binary'))",
             "Collation conflict: \"binary\" vs. \"und:ci\". Collation on argument 2 (\"binary\") in function CONCAT is not compatible with other arguments at [1:8]"),
            ("SELECT CONCAT(CAST(COLLATE('a','und:ci') AS STRING), COLLATE('b','binary'))",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CONCAT(SAFE_CAST(COLLATE('a','und:ci') AS STRING), COLLATE('b','binary'))",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CAST(COLLATE('a','und:ci') AS STRING) = COLLATE('b','binary')",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CONCAT(CAST(COLLATE('a','und:ci') AS STRING), CAST(COLLATE('b','binary') AS STRING))",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CONCAT(CAST(CAST(COLLATE('a','en:ci') AS STRING) AS STRING), COLLATE('b','fr:ci'))",
             "Collation 'en:ci' in collate function is not supported."),
            ("SELECT CONCAT(CAST([COLLATE('a','und:ci')][OFFSET(0)] AS STRING), COLLATE('b','binary'))",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CONCAT(COALESCE(CAST(COLLATE('a','und:ci') AS STRING)), COLLATE('b','binary'))",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CONCAT((SELECT CAST(COLLATE('a','und:ci') AS STRING)), COLLATE('b','binary'))",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CAST([COLLATE('a','und:ci')] AS ARRAY<STRING>)[OFFSET(0)] = COLLATE('b','binary')",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CAST(STRUCT(COLLATE('a','und:ci') AS f) AS STRUCT<f STRING>).f = COLLATE('b','binary')",
             "Collation 'binary' in collate function is not supported."),
            ("SELECT CONCAT(CAST(COLLATE('a','en:ci') AS STRING COLLATE 'en:ci'), COLLATE('b','fr:ci'))",
             "Type with collation name is not supported in cast at [1:51]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT CAST(x AS STRING) FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:66]"),
            ("WITH RECURSIVE r AS (SELECT COLLATE('a','und:ci') AS x UNION ALL SELECT COALESCE(CAST(x AS STRING)) FROM r WHERE false) SELECT * FROM r",
             "Collation conflict: \"{Collation:\"und:ci\"}\" vs. \"null\"; in column 1 of recursive scan at [1:66]"),
        ];
        for &(sql, reply) in CAST_ENDS_COLLATION {
            let error = crate::analyze(sql, &SimpleCatalog::new()).unwrap_err();
            let rendered = match error.position() {
                Some(position) => format!("{} at [{position}]", error.message()),
                None => error.message().to_string(),
            };
            assert_eq!(
                rendered, reply,
                "`{sql}` — an explicit CAST is elided only when it changes nothing, and its \
                 operand's *annotations* are part of that: the node is dropped only when the \
                 types are equal and the annotations match. Otherwise a cast is built, and a \
                 cast fills a fresh annotation map from its own type modifiers and never from \
                 the input — so an identity STRING→STRING cast over a collated operand is \
                 kept, and it ends the collation. BigQuery has no collation to put in those \
                 modifiers at all (`CAST(… AS STRING COLLATE 'en:ci')` is the row above), \
                 which is why `Expr::Cast` answers Collation::Unspecified unconditionally in \
                 resolved/mod.rs. The tell that the resolver accepted is the missing \
                 `at [L:C]`: the sentence answering instead is BigQuery's post-resolver \
                 collation-spec rule. Every row is what bigquerytest-503519 answered to a dry \
                 run on 2026-07-31."
            );
        }
        for sql in [
            "WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT CAST(COLLATE('b','und:ci') AS STRING) FROM r WHERE false) SELECT * FROM r",
            "WITH RECURSIVE r AS (SELECT 'a' AS x UNION ALL SELECT SAFE_CAST(COLLATE('b','und:ci') AS STRING) FROM r WHERE false)SELECT * FROM r",
            "WITH RECURSIVE r AS (SELECT CAST(COLLATE('a','und:ci') AS STRING) AS x UNION ALL SELECT 'b' FROM r WHERE false) SELECT * FROM r",
        ] {
            assert!(
                crate::analyze(sql, &SimpleCatalog::new()).is_ok(),
                "`{sql}` — the service accepted this outright on 2026-07-31. Both terms carry \
                 no collation once the cast has ended the operand's, and a port that elides \
                 the cast instead fabricates a recursive-scan conflict"
            );
        }
    }

    #[test]
    fn a_using_collation_conflict_is_worded_as_an_equality_failure() {
        let sql = "SELECT 1 FROM t JOIN tb USING(u)";
        let error = crate::analyze(sql, &collated_catalog()).unwrap_err();
        assert_eq!(error.span(), Some(Span::new(30, 31)), "{error:?}");
        assert_eq!(
            error.message(),
            "Column 'u' in USING has types that do not support equality comparison: STRING",
            "USING never lets the equality's own error out: every failure from the equality \
             comparison is caught and re-worded by type equivalence, and a collation conflict \
             is one of them. Dry runs of 2026-07-31 against bigquerytest-503519 answered this \
             same sentence for `SELECT 1 FROM (SELECT COLLATE('a','und:ci') AS k) a JOIN \
             (SELECT COLLATE('b','binary') AS k) b USING (k)`, for the same query with the \
             right side `UNNEST([COLLATE('b','binary')]) k`, and for the same with \
             `UNNEST([STRUCT(COLLATE('b','binary') AS k)]) u`."
        );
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
            "the DDL keeps the written `COLLATE ''` in the tree and it annotates nothing: a \
             `collation_name` of the empty literal sits on a STRING column carrying no \
             collation at all"
        );

        let schema = analyze_bigquery("CREATE SCHEMA ds DEFAULT COLLATE ''");
        let r::Statement::CreateSchema(schema) = schema.statement() else {
            panic!("expected CREATE SCHEMA");
        };
        assert_eq!(schema.collation_name, CollationName::Empty);
    }

    #[test]
    fn clustering_collation_follows_the_services_shape_precedence() {
        for sql in [
            "CREATE TABLE t (x STRING COLLATE 'und:ci') CLUSTER BY x",
            "CREATE TABLE t (x STRING) DEFAULT COLLATE 'und:ci' CLUSTER BY x",
            "CREATE TABLE t CLUSTER BY x AS SELECT COLLATE('a', 'und:ci') AS x",
        ] {
            let error = crate::analyze(sql, &SimpleCatalog::new()).unwrap_err();
            assert_eq!(error.span(), None);
            assert_eq!(
                error.message(),
                "Fields specified for clustering cannot have collation. Invalid field: x."
            );
        }
        analyze_bigquery("CREATE TABLE t (x STRING COLLATE '') CLUSTER BY x");
        let simple_types = "CLUSTER BY columns may only have simple types, but column x has type ";
        #[rustfmt::skip]
        let cases = [
            ("CREATE TABLE t (x ARRAY<STRING>) CLUSTER BY x", format!("{simple_types}ARRAY<STRING>")),
            ("CREATE TABLE t (x ARRAY<STRING COLLATE ''>) CLUSTER BY x", format!("{simple_types}ARRAY<STRING>")),
            ("CREATE TABLE t (x STRUCT<a STRING COLLATE ''>) CLUSTER BY x", format!("{simple_types}STRUCT<a STRING>")),
            ("CREATE TABLE t (x ARRAY<STRING COLLATE 'und:ci'>) CLUSTER BY x", format!("{simple_types}ARRAY<STRING>")),
            ("CREATE TABLE t (x STRUCT<a STRING COLLATE 'und:ci'>) CLUSTER BY x", format!("{simple_types}STRUCT<a STRING>")),
        ];
        for (sql, service_says) in cases {
            assert_eq!(
                crate::analyze(sql, &SimpleCatalog::new())
                    .unwrap_err()
                    .message(),
                service_says,
                "`{sql}` — a dry run on 2026-08-08 answered `{service_says}`: a nested type \
                 cannot cluster whatever its collation, so the collation rule is never the \
                 service's reason here"
            );
        }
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
            let Error::Analysis { kind: got, .. } = &err else {
                panic!("expected the feature-off analysis error for `{sql}`, got {err:?}");
            };
            assert_eq!(*got, kind, "{sql}");
            assert_eq!(err.upstream_string(), upstream, "{sql}");
        }
    }

    #[test]
    fn the_star_modifiers_resolve_against_the_scan_they_name() {
        let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
            "t",
            vec![Column::new("x", Type::Int64), Column::new("y", Type::Int64)],
        ));
        for sql in [
            "SELECT * EXCEPT (x) FROM t",
            "SELECT * REPLACE (1 AS x) FROM t",
            "SELECT * EXCEPT (x) REPLACE (1 AS y) FROM t",
        ] {
            let stmt = crate::parse(sql).unwrap();
            analyze(&stmt, sql, &catalog, &AnalyzeOptions::default())
                .unwrap_or_else(|e| panic!("`{sql}` must resolve under BigQuery, got {e:?}"));
        }
    }

    #[test]
    fn a_null_order_resolves_and_collate_beside_it_is_refused() {
        let catalog = SimpleCatalog::new()
            .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
        for sql in [
            "SELECT x FROM t ORDER BY x NULLS FIRST",
            "SELECT ROW_NUMBER() OVER (ORDER BY x NULLS LAST) FROM t",
        ] {
            let stmt = crate::parse(sql).unwrap();
            analyze(&stmt, sql, &catalog, &AnalyzeOptions::default())
                .unwrap_or_else(|e| panic!("`{sql}` must resolve under BigQuery, got {e:?}"));
        }

        #[rustfmt::skip]
        let cases = [
            ("SELECT x FROM t ORDER BY x COLLATE 'und:ci' NULLS LAST", "COLLATE is not supported"),
            ("SELECT ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci' NULLS LAST) FROM t", "COLLATE is not supported"),
            ("SELECT x FROM t ORDER BY x COLLATE 'und:ci', missing", "Unrecognized name: missing"),
            ("SELECT ROW_NUMBER() OVER (ORDER BY x COLLATE 'und:ci', missing) FROM t", "Unrecognized name: missing"),
        ];
        for (sql, want) in cases {
            let stmt = crate::parse(sql).unwrap();
            let err = analyze(&stmt, sql, &catalog, &AnalyzeOptions::default()).unwrap_err();
            let Error::Analysis { message, .. } = &err else {
                panic!("expected an analysis error for `{sql}`, got {err:?}");
            };
            assert_eq!(message, want, "{sql}");
        }
    }
}
