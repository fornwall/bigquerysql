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
mod data_movement;
mod ddl;
mod dml;
mod expr;
mod float_images;
pub(crate) mod functions;
mod grant;
mod graph;
mod hint_or_option;
mod join;
pub(crate) mod key_before_analysis;
mod limit;
mod match_recognize;
mod order_by;
mod pipe;
mod privacy;
mod procedure_call;
pub(crate) mod procedure_options;
mod prune;
mod query;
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
    graph_measure: Option<ddl::property_graph::GraphMeasureContext>,
    graph_anonymous_element_count: usize,
    graph_call_captures: Vec<NamedColumn>,
    group_rows_parent: bool,
    analyzing_partition_by: Option<PartitioningClause>,
    prefetch_root: Option<ast::visit::Node<'a>>,
    prefetch_callers: Vec<ast::visit::Node<'a>>,
    clauses_left_out_of_prefetch: Vec<Span>,
    in_column_default: bool,
    query_parameter_refusal_reason: Option<&'static str>,
    resolving_query_snapshot: bool,
    resolving_request_option: bool,
    history_timestamps: r::HistoryBoundsEvaluation,
    script_expression: bool,
    script_function_refusal: Option<Error>,
    reads_stored_body: bool,
    with_recursive_placed_before_resolution: bool,
    resolves_measure_aggregate: bool,
    defers_body: bool,
    reads_privacy_policy: bool,
    privacy_policy_entries: Vec<String>,
    analytic: AnalyticState,
    select_findings: Vec<SelectFinding>,
    select_projects: SelectProjects,
    function_arguments: Vec<ddl::function::FunctionArgument>,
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
            clauses_left_out_of_prefetch: Vec::new(),
            in_column_default: false,
            query_parameter_refusal_reason: None,
            resolving_query_snapshot: false,
            resolving_request_option: false,
            history_timestamps: r::HistoryBoundsEvaluation::Unmeasured,
            script_expression: false,
            script_function_refusal: None,
            reads_stored_body: false,
            with_recursive_placed_before_resolution: false,
            resolves_measure_aggregate: false,
            defers_body: false,
            reads_privacy_policy: false,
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

    fn defer_body(&mut self) {
        self.defers_body =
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
            let Error::Analysis { kind: got, .. } = &err else {
                panic!("expected the feature-off analysis error for `{sql}`, got {err:?}");
            };
            assert_eq!(*got, kind, "{sql}");
            assert_eq!(err.upstream_string(), upstream, "{sql}");
        }
    }
}
