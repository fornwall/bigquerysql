use super::visit::NodeMut;
use super::*;
use crate::Span;
use crate::catalog::{Column, Table};
use crate::labelled_enum::labelled_enum;
use crate::types::Collation;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct RelationArgumentScan {
    pub hint_list: Vec<ResolvedOption>,
    pub name: String,
    pub is_value_table: bool,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Scan {
    SingleRow,
    Table(Box<TableScan>),
    RelationArgument(RelationArgumentScan),
    Tvf(Box<TvfScan>),
    Array(Box<ArrayScan>),
    Sample(Box<SampleScan>),
    Filter(Box<FilterScan>),
    Project(ProjectScan),
    Aggregate(Box<AggregateScan>),
    DifferentialPrivacyAggregate(Box<DifferentialPrivacyAggregateScan>),
    AggregationThresholdAggregate(Box<AggregationThresholdAggregateScan>),
    Pivot(Box<PivotScan>),
    Unpivot(Box<UnpivotScan>),
    Analytic(AnalyticScan),
    MatchRecognize(Box<MatchRecognizeScan>),
    OrderBy(OrderByScan),
    LimitOffset(Box<LimitOffsetScan>),
    Join(Box<JoinScan>),
    SetOperation(SetOperationScan),
    Recursive(Box<RecursiveScan>),
    RecursiveRef(RecursiveRefScan),
    With(WithScan),
    WithRef(WithRefScan),
    GraphRef(GraphRefScan),
    GraphPattern(Box<GraphPatternScan>),
    GraphNode(Box<GraphNodeScan>),
    GraphEdge(Box<GraphEdgeScan>),
    GraphPath(Box<GraphPathScan>),
    GraphLinear(GraphLinearScan),
    GraphTable(GraphTableScan),
    GraphCall(GraphCallScan),
}

#[derive(Debug)]
pub(crate) enum ColumnLists<'a> {
    Absent,
    Plain(&'a mut Vec<ResolvedColumn>),
    Shared(&'a mut SharedColumns),
    Indexed(&'a mut Vec<ResolvedColumn>, &'a mut Vec<usize>),
}

impl Scan {
    pub(crate) fn set_hint_list(&mut self, hints: Vec<ResolvedOption>) {
        if hints.is_empty() {
            return;
        }
        *self.hinted_mut().expect("scan kind has no hint_list") = hints;
    }
}

pub(super) fn drop_scans(root: &mut Scan) {
    let mut owned = Vec::new();
    let mut spare = detach_scans(root, Vec::new(), &mut owned);
    while let Some(mut scan) = owned.pop() {
        spare = detach_scans(&mut scan, spare, &mut owned);
    }
}

fn detach_scans<'a, 'b>(
    scan: &'a mut Scan,
    mut nodes: Vec<NodeMut<'a>>,
    owned: &mut Vec<Scan>,
) -> Vec<NodeMut<'b>> {
    NodeMut::Scan(scan).children(&mut nodes);
    while let Some(node) = nodes.pop() {
        match node {
            NodeMut::Scan(child) => owned.push(std::mem::replace(child, Scan::SingleRow)),
            node => node.children(&mut nodes),
        }
    }
    nodes.into_iter().map(|_| unreachable!()).collect()
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SampleUnit {
        Rows => "ROWS",
        Percent => "PERCENT",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArrayScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: Option<ScanSpine>,
    pub array_expr_list: Vec<Expr>,
    pub element_column_list: Vec<ResolvedColumn>,
    pub array_offset_column: Option<ResolvedColumn>,
    pub join_expr: Option<Expr>,
    pub is_outer: bool,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SampleScan {
    pub input_scan: ScanSpine,
    pub method: String,
    pub size: Expr,
    pub unit: SampleUnit,
    pub repeatable_argument: Option<Expr>,
    pub weight_column: Option<ResolvedColumn>,
    pub partition_by_list: Vec<Expr>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilterScan {
    pub input: ScanSpine,
    pub predicate: Expr,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone)]
pub struct TableScan {
    pub hint_list: Vec<ResolvedOption>,
    pub table: Arc<dyn Table>,
    pub written_path: Box<str>,
    pub for_system_time_expr: Option<Box<Expr>>,
    pub alias: Option<String>,
    pub column_list: Vec<ResolvedColumn>,
    pub column_index_list: Vec<usize>,
    pub node_source: Option<NodeSource>,
}

impl TableScan {
    pub fn catalog_column(&self, i: usize) -> Option<&Column> {
        self.table.columns().get(*self.column_index_list.get(i)?)
    }
}

impl PartialEq for TableScan {
    fn eq(&self, other: &Self) -> bool {
        let TableScan {
            hint_list: a_hints,
            table: a_table,
            written_path: a_written_path,
            for_system_time_expr: a_for_system_time,
            alias: a_alias,
            column_list: a_columns,
            column_index_list: a_indexes,
            node_source: a_node_source,
        } = self;
        let TableScan {
            hint_list: b_hints,
            table: b_table,
            written_path: b_written_path,
            for_system_time_expr: b_for_system_time,
            alias: b_alias,
            column_list: b_columns,
            column_index_list: b_indexes,
            node_source: b_node_source,
        } = other;
        Arc::ptr_eq(a_table, b_table)
            && a_hints == b_hints
            && a_written_path == b_written_path
            && a_for_system_time == b_for_system_time
            && a_alias == b_alias
            && a_columns == b_columns
            && a_indexes == b_indexes
            && a_node_source == b_node_source
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JoinScan {
    pub hint_list: Vec<ResolvedOption>,
    pub left: ScanSpine,
    pub right: Box<Scan>,
    pub join_type: JoinType,
    pub join_expr: Option<Expr>,
    pub has_using: bool,
    pub column_list: SharedColumns,
}

impl Drop for JoinScan {
    fn drop(&mut self) {
        drop_scans(&mut self.right);
    }
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum JoinType {
        Inner => "INNER",
        Left => "LEFT",
        Right => "RIGHT",
        Full => "FULL",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: ScanSpine,
    pub exprs: Vec<ComputedColumn>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
    pub node_source: Option<NodeSource>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NodeSource {
        SetOperationCorresponding => "resolver_set_operation_corresponding",
        TableClause => "table_clause",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ComputedColumn {
    pub column: ResolvedColumn,
    pub expr: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AggregateBase {
    pub group_by_list: Vec<ComputedColumn>,
    pub aggregate_list: Vec<ComputedColumn>,
    pub grouping_set_list: Vec<GroupingSet>,
    pub grouping_call_list: Vec<GroupingCall>,
    pub column_list: Vec<ResolvedColumn>,
}

impl AggregateBase {
    pub fn key_collations(&self) -> impl ExactSizeIterator<Item = &Collation> {
        collations_unless_all_unspecified(&self.group_by_list, |key| &key.column.collation)
    }
}

fn collations_unless_all_unspecified<T>(
    keys: &[T],
    collation: fn(&T) -> &Collation,
) -> impl ExactSizeIterator<Item = &Collation> {
    let keys = if keys.iter().any(|key| collation(key).is_specified()) {
        keys
    } else {
        &[]
    };
    keys.iter().map(collation)
}

#[derive(Debug, Clone, PartialEq)]
pub struct AggregateScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: ScanSpine,
    pub base: AggregateBase,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DifferentialPrivacyAggregateScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: Box<Scan>,
    pub base: AggregateBase,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AggregationThresholdAggregateScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: Box<Scan>,
    pub base: AggregateBase,
    pub option_list: Vec<ResolvedOption>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotScan {
    pub input: ScanSpine,
    pub group_by_list: Vec<ComputedColumn>,
    pub pivot_expr_list: Vec<PivotExpr>,
    pub for_expr: PivotForExpr,
    pub pivot_value_list: Vec<PivotValueExpr>,
    pub pivot_column_list: Vec<PivotColumn>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotExpr {
    pub expr: Expr,
    pub parse_location: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotForExpr {
    pub expr: Expr,
    pub parse_location: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotValueExpr {
    pub expr: Expr,
    pub preserve_in_literal_remover: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotColumn {
    pub column: ResolvedColumn,
    pub pivot_expr_index: usize,
    pub pivot_value_index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnpivotScan {
    pub input: ScanSpine,
    pub value_column_list: Vec<ResolvedColumn>,
    pub label_column: ResolvedColumn,
    pub label_list: Vec<Expr>,
    pub unpivot_arg_list: Vec<UnpivotArg>,
    pub projected_input_column_list: Vec<ComputedColumn>,
    pub include_nulls: bool,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnpivotArg {
    pub column_list: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupingCall {
    pub group_by_column: ResolvedColumn,
    pub output_column: ResolvedColumn,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GroupingSet {
    Set(Vec<Expr>),
    Rollup(Vec<GroupingSetMultiColumn>),
    Cube(Vec<GroupingSetMultiColumn>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupingSetMultiColumn {
    pub column_list: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnalyticScan {
    pub input: ScanSpine,
    pub function_group_list: Vec<AnalyticFunctionGroup>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnalyticFunctionGroup {
    pub partition_by: Option<WindowPartitioning>,
    pub order_by: Option<WindowOrdering>,
    pub analytic_function_list: Vec<ComputedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchRecognizeScan {
    pub input: ScanSpine,
    pub option_list: Vec<ResolvedOption>,
    pub analytic_function_group_list: Vec<AnalyticFunctionGroup>,
    pub pattern_variable_definition_list: Vec<MatchRecognizeVariableDefinition>,
    pub pattern: MatchRecognizePatternExpr,
    pub after_match_skip_mode: AfterMatchSkipMode,
    pub measure_group_list: Vec<MeasureGroup>,
    pub match_number_column: ResolvedColumn,
    pub match_row_number_column: ResolvedColumn,
    pub classifier_column: ResolvedColumn,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchRecognizeVariableDefinition {
    pub name: String,
    pub predicate: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeasureGroup {
    pub pattern_variable_ref: Option<String>,
    pub aggregate_list: Vec<ComputedColumn>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MatchRecognizePatternExpr {
    Empty,
    Anchor(MatchRecognizePatternAnchor),
    VariableRef(String),
    Operation {
        op_type: MatchRecognizePatternOperationType,
        operand_list: Vec<MatchRecognizePatternExpr>,
    },
    Quantification {
        operand: Box<MatchRecognizePatternExpr>,
        lower_bound: Box<Expr>,
        upper_bound: Option<Box<Expr>>,
        is_reluctant: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchRecognizePatternAnchor {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchRecognizePatternOperationType {
    Concat,
    Alternate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterMatchSkipMode {
    EndOfMatch,
    NextRow,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyColumnRef {
    pub column: ResolvedColumn,
    pub is_correlated: bool,
}

impl KeyColumnRef {
    pub(crate) fn local(column: ResolvedColumn) -> KeyColumnRef {
        KeyColumnRef {
            column,
            is_correlated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowPartitioning {
    pub hint_list: Vec<ResolvedOption>,
    pub partition_by_list: Vec<KeyColumnRef>,
}

impl WindowPartitioning {
    pub fn key_collations(&self) -> impl ExactSizeIterator<Item = &Collation> {
        collations_unless_all_unspecified(&self.partition_by_list, |key| &key.column.collation)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowOrdering {
    pub hint_list: Vec<ResolvedOption>,
    pub order_by_item_list: Vec<OrderByItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowFrame {
    pub unit: FrameUnit,
    pub start: WindowFrameExpr,
    pub end: WindowFrameExpr,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FrameUnit {
        Rows => "ROWS",
        Range => "RANGE",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub enum WindowFrameExpr {
    UnboundedPreceding,
    OffsetPreceding(Expr),
    CurrentRow,
    OffsetFollowing(Expr),
    UnboundedFollowing,
}

impl WindowFrameExpr {
    pub fn boundary_type(&self) -> BoundaryType {
        match self {
            WindowFrameExpr::UnboundedPreceding => BoundaryType::UnboundedPreceding,
            WindowFrameExpr::OffsetPreceding(_) => BoundaryType::OffsetPreceding,
            WindowFrameExpr::CurrentRow => BoundaryType::CurrentRow,
            WindowFrameExpr::OffsetFollowing(_) => BoundaryType::OffsetFollowing,
            WindowFrameExpr::UnboundedFollowing => BoundaryType::UnboundedFollowing,
        }
    }

    pub fn offset(&self) -> Option<&Expr> {
        match self {
            WindowFrameExpr::OffsetPreceding(offset) | WindowFrameExpr::OffsetFollowing(offset) => {
                Some(offset)
            }
            WindowFrameExpr::UnboundedPreceding
            | WindowFrameExpr::CurrentRow
            | WindowFrameExpr::UnboundedFollowing => None,
        }
    }
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum BoundaryType {
        UnboundedPreceding => "UNBOUNDED PRECEDING",
        OffsetPreceding => "OFFSET PRECEDING",
        CurrentRow => "CURRENT ROW",
        OffsetFollowing => "OFFSET FOLLOWING",
        UnboundedFollowing => "UNBOUNDED FOLLOWING",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum NullHandlingModifier {
        #[default]
        DefaultNullHandling => None,
        IgnoreNulls => Some("IGNORE_NULLS"),
        RespectNulls => Some("RESPECT_NULLS"),
    }
    pub fn label(self) -> Option<&'static str>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrderByScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: ScanSpine,
    pub items: Vec<OrderByItem>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrderByItem {
    pub column_ref: KeyColumnRef,
    pub collation: Collation,
    pub is_descending: bool,
    pub null_order: NullOrderMode,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LimitOffsetScan {
    pub input: ScanSpine,
    pub limit: Expr,
    pub offset: Option<Expr>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetOperationScan {
    pub hint_list: Vec<ResolvedOption>,
    pub op_type: SetOperationType,
    pub column_match_mode: SetOperationColumnMatchMode,
    pub column_propagation_mode: SetOperationColumnPropagationMode,
    pub input_item_list: Vec<SetOperationItem>,
    pub column_list: Vec<ResolvedColumn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOperationColumnMatchMode {
    ByPosition,
    Corresponding,
    CorrespondingBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOperationColumnPropagationMode {
    Strict,
    Inner,
    Left,
    Full,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetOperationItem {
    pub scan: ScanSpine,
    pub output_column_list: Vec<ResolvedColumn>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SetOperationType {
        UnionAll => "UNION_ALL",
        UnionDistinct => "UNION_DISTINCT",
        IntersectAll => "INTERSECT_ALL",
        IntersectDistinct => "INTERSECT_DISTINCT",
        ExceptAll => "EXCEPT_ALL",
        ExceptDistinct => "EXCEPT_DISTINCT",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecursiveScan {
    pub hint_list: Vec<ResolvedOption>,
    pub op_type: RecursiveSetOperationType,
    pub non_recursive_term: Box<SetOperationItem>,
    pub recursive_term: Box<SetOperationItem>,
    pub column_list: Vec<ResolvedColumn>,
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RecursiveSetOperationType {
        UnionAll => "UNION_ALL",
        UnionDistinct => "UNION_DISTINCT",
    }
    pub fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecursiveRefScan {
    pub hint_list: Vec<ResolvedOption>,
    pub column_list: Vec<ResolvedColumn>,
    pub node_source: Option<NodeSource>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WithScan {
    pub entries: Vec<WithEntry>,
    pub query: Box<Scan>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
    pub recursive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WithEntry {
    pub name: String,
    pub subquery: Scan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WithRefScan {
    pub hint_list: Vec<ResolvedOption>,
    pub with_query_name: String,
    pub column_list: Vec<ResolvedColumn>,
    pub node_source: Option<NodeSource>,
}
