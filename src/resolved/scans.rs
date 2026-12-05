use super::visit::NodeMut;
use super::*;
use crate::Span;
use crate::catalog::{Column, Table};
use crate::labelled_enum::labelled_enum;
use crate::types::Collation;
use std::sync::Arc;

/// A read of a table-valued function's relation argument, by name, inside the
/// function's SQL body.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct RelationArgumentScan {
    pub hint_list: Vec<ResolvedOption>,
    pub name: String,
    pub is_value_table: bool,
    pub column_list: Vec<ResolvedColumn>,
}

/// A relational operator in a resolved query; each produces the columns its
/// [`column_list`](Scan::column_list) names.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum Scan {
    /// One row with no columns, the input of a `SELECT` without `FROM`.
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
    /// The unit of a `TABLESAMPLE` size.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum SampleUnit {
        Rows => "ROWS",
        Percent => "PERCENT",
    }
    pub fn label(self) -> &'static str;
}

/// `UNNEST` of one or more arrays, optionally joined to the rows of an input scan.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ArrayScan {
    pub hint_list: Vec<ResolvedOption>,
    /// The scan each row of which is joined with its unnested arrays; `None`
    /// for an `UNNEST` that starts a `FROM` clause.
    pub input: Option<ScanSpine>,
    pub array_expr_list: Vec<Expr>,
    /// One column per array, holding the current element.
    pub element_column_list: Vec<ResolvedColumn>,
    /// The `WITH OFFSET` column.
    pub array_offset_column: Option<ResolvedColumn>,
    /// The `ON` condition of a join to the unnested arrays.
    pub join_expr: Option<Expr>,
    /// Whether input rows whose arrays are empty or `NULL` survive, as in `LEFT JOIN UNNEST`.
    pub is_outer: bool,
    pub column_list: Vec<ResolvedColumn>,
}

/// `TABLESAMPLE` over an input scan.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct SampleScan {
    pub input_scan: ScanSpine,
    /// The sampling method as written, such as `SYSTEM`.
    pub method: String,
    pub size: Expr,
    pub unit: SampleUnit,
    /// The `REPEATABLE(...)` seed.
    pub repeatable_argument: Option<Expr>,
    /// The `WITH WEIGHT` column.
    pub weight_column: Option<ResolvedColumn>,
    pub partition_by_list: Vec<Expr>,
    pub column_list: Vec<ResolvedColumn>,
}

/// The rows of an input scan for which a predicate is true: `WHERE`, `HAVING`
/// and `QUALIFY`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct FilterScan {
    pub input: ScanSpine,
    pub predicate: Expr,
    pub column_list: Vec<ResolvedColumn>,
}

/// A read of a catalog table.
///
/// Equality compares the table by identity (`Arc::ptr_eq`).
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct TableScan {
    pub hint_list: Vec<ResolvedOption>,
    pub table: Arc<dyn Table>,
    /// The table path as written in the statement, rendered as SQL.
    pub written_path: Box<str>,
    /// The `FOR SYSTEM_TIME AS OF` timestamp.
    pub for_system_time_expr: Option<Box<Expr>>,
    pub alias: Option<String>,
    pub column_list: Vec<ResolvedColumn>,
    /// For each entry of `column_list`, the index of its column in
    /// [`Table::columns`].
    pub column_index_list: Vec<usize>,
    pub node_source: Option<NodeSource>,
}

impl TableScan {
    /// The catalog column behind the `i`th entry of `column_list`.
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

/// A join of two scans; a comma or `CROSS JOIN` is an inner join without a condition.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct JoinScan {
    pub hint_list: Vec<ResolvedOption>,
    pub left: ScanSpine,
    pub right: Box<Scan>,
    pub join_type: JoinType,
    /// The `ON` condition, or the equalities a `USING` clause implies.
    pub join_expr: Option<Expr>,
    /// Whether the join was written with `USING`.
    pub has_using: bool,
    pub column_list: SharedColumns,
}

impl Drop for JoinScan {
    fn drop(&mut self) {
        drop_scans(&mut self.right);
    }
}

labelled_enum! {
    /// The kind of a [`JoinScan`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum JoinType {
        Inner => "INNER",
        Left => "LEFT",
        Right => "RIGHT",
        Full => "FULL",
    }
    pub fn label(self) -> &'static str;
}

/// Computes new columns from each input row; `column_list` selects which input
/// and computed columns it outputs.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ProjectScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: ScanSpine,
    pub exprs: Vec<ComputedColumn>,
    pub column_list: Vec<ResolvedColumn>,
    /// Whether the output preserves an order its input established.
    pub is_ordered: bool,
    pub node_source: Option<NodeSource>,
}

labelled_enum! {
    /// Marks a scan the analyzer synthesized for a construct with no scan of its own.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NodeSource {
        /// Reorders or pads a set operation input for `CORRESPONDING`.
        SetOperationCorresponding => "resolver_set_operation_corresponding",
        /// Reads the table or table-valued function a `TABLE` clause names.
        TableClause => "table_clause",
    }
    pub fn label(self) -> &'static str;
}

/// A column defined by an expression.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ComputedColumn {
    pub column: ResolvedColumn,
    pub expr: Expr,
}

/// The grouping and aggregation shared by the aggregate scans.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AggregateBase {
    pub group_by_list: Vec<ComputedColumn>,
    pub aggregate_list: Vec<ComputedColumn>,
    /// The grouping sets of `ROLLUP`, `CUBE` or `GROUPING SETS`; empty for a plain `GROUP BY`.
    pub grouping_set_list: Vec<GroupingSet>,
    /// The `GROUPING(...)` calls in the query.
    pub grouping_call_list: Vec<GroupingCall>,
    pub column_list: Vec<ResolvedColumn>,
}

impl AggregateBase {
    /// The collation of each grouping key, or nothing when no key has one.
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

/// Aggregation for `GROUP BY`, or for aggregate functions without one.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AggregateScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: ScanSpine,
    pub base: AggregateBase,
}

/// Aggregation under `SELECT WITH DIFFERENTIAL_PRIVACY`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct DifferentialPrivacyAggregateScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: Box<Scan>,
    pub base: AggregateBase,
    /// The `OPTIONS(...)` of the `WITH DIFFERENTIAL_PRIVACY` clause.
    pub option_list: Vec<ResolvedOption>,
}

/// Aggregation under `SELECT WITH AGGREGATION_THRESHOLD`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AggregationThresholdAggregateScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: Box<Scan>,
    pub base: AggregateBase,
    /// The `OPTIONS(...)` of the `WITH AGGREGATION_THRESHOLD` clause.
    pub option_list: Vec<ResolvedOption>,
}

/// `PIVOT`: one output column per pair of pivot expression and `IN` value.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct PivotScan {
    pub input: ScanSpine,
    /// The input columns not referenced by the pivot, which group the output rows.
    pub group_by_list: Vec<ComputedColumn>,
    pub pivot_expr_list: Vec<PivotExpr>,
    pub for_expr: PivotForExpr,
    pub pivot_value_list: Vec<PivotValueExpr>,
    pub pivot_column_list: Vec<PivotColumn>,
    pub column_list: Vec<ResolvedColumn>,
}

/// An aggregate expression of a `PIVOT` clause.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct PivotExpr {
    pub expr: Expr,
    pub parse_location: Span,
}

/// The `FOR` expression of a `PIVOT` clause, compared with each `IN` value.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct PivotForExpr {
    pub expr: Expr,
    pub parse_location: Span,
}

/// A value of a `PIVOT` clause's `IN` list.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct PivotValueExpr {
    pub expr: Expr,
    /// Whether the value is an unaliased literal, whose text names its output columns.
    pub preserve_in_literal_remover: bool,
}

/// An output column of a [`PivotScan`].
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct PivotColumn {
    pub column: ResolvedColumn,
    /// The index of its expression in `pivot_expr_list`.
    pub pivot_expr_index: usize,
    /// The index of its value in `pivot_value_list`.
    pub pivot_value_index: usize,
}

/// `UNPIVOT`: one output row per input row and column group.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct UnpivotScan {
    pub input: ScanSpine,
    /// The columns holding each unpivoted group's values.
    pub value_column_list: Vec<ResolvedColumn>,
    /// The column naming which group a row came from.
    pub label_column: ResolvedColumn,
    /// The label of each group in `unpivot_arg_list`.
    pub label_list: Vec<Expr>,
    pub unpivot_arg_list: Vec<UnpivotArg>,
    /// The input columns passed through unchanged.
    pub projected_input_column_list: Vec<ComputedColumn>,
    /// Whether rows whose values are all `NULL` are kept (`INCLUDE NULLS`).
    pub include_nulls: bool,
    pub column_list: Vec<ResolvedColumn>,
}

/// One column group of an `UNPIVOT` clause's `IN` list.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct UnpivotArg {
    pub column_list: Vec<Expr>,
}

/// A `GROUPING(...)` call over a grouping key.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GroupingCall {
    pub group_by_column: ResolvedColumn,
    pub output_column: ResolvedColumn,
}

/// One item of `GROUPING SETS`, or a `ROLLUP` or `CUBE` that expands into several.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum GroupingSet {
    /// One grouping set, given by references to grouping key columns.
    Set(Vec<Expr>),
    Rollup(Vec<GroupingSetMultiColumn>),
    Cube(Vec<GroupingSetMultiColumn>),
}

/// An item of `ROLLUP` or `CUBE`: one key column or a parenthesized group of them.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct GroupingSetMultiColumn {
    pub column_list: Vec<Expr>,
}

/// Computes window function calls over its input rows.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AnalyticScan {
    pub input: ScanSpine,
    pub function_group_list: Vec<AnalyticFunctionGroup>,
    pub column_list: Vec<ResolvedColumn>,
}

/// Window function calls that share a partitioning and ordering.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AnalyticFunctionGroup {
    pub partition_by: Option<WindowPartitioning>,
    pub order_by: Option<WindowOrdering>,
    pub analytic_function_list: Vec<ComputedColumn>,
}

/// `MATCH_RECOGNIZE`: row pattern matching over an input scan.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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

/// A `DEFINE` entry of `MATCH_RECOGNIZE`: a pattern variable and its predicate.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct MatchRecognizeVariableDefinition {
    pub name: String,
    pub predicate: Expr,
}

/// `MATCH_RECOGNIZE` measures aggregated over the rows of one pattern variable,
/// or over the whole match when `pattern_variable_ref` is `None`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct MeasureGroup {
    pub pattern_variable_ref: Option<String>,
    pub aggregate_list: Vec<ComputedColumn>,
}

/// A `MATCH_RECOGNIZE` row pattern.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum MatchRecognizePatternExpr {
    /// The empty pattern `()`.
    Empty,
    /// `^` or `$`.
    Anchor(MatchRecognizePatternAnchor),
    /// A pattern variable, by name.
    VariableRef(String),
    Operation {
        op_type: MatchRecognizePatternOperationType,
        operand_list: Vec<MatchRecognizePatternExpr>,
    },
    /// A quantified pattern such as `a{2,}` or `a*?`; `upper_bound` is `None`
    /// when unbounded, and `is_reluctant` marks a trailing `?`.
    Quantification {
        operand: Box<MatchRecognizePatternExpr>,
        lower_bound: Box<Expr>,
        upper_bound: Option<Box<Expr>>,
        is_reluctant: bool,
    },
}

/// The `^` (start) and `$` (end) anchors of a row pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum MatchRecognizePatternAnchor {
    Start,
    End,
}

/// How a row pattern combines operands: in sequence or as alternatives (`|`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum MatchRecognizePatternOperationType {
    Concat,
    Alternate,
}

/// `AFTER MATCH SKIP`: where matching resumes after a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterMatchSkipMode {
    /// `PAST LAST ROW`.
    EndOfMatch,
    /// `TO NEXT ROW`.
    NextRow,
}

/// A reference to a column used as a key: a partitioning or ordering column,
/// or a subquery parameter.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct KeyColumnRef {
    pub column: ResolvedColumn,
    /// Whether the column comes from an enclosing query.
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

/// The `PARTITION BY` of a window.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WindowPartitioning {
    pub hint_list: Vec<ResolvedOption>,
    pub partition_by_list: Vec<KeyColumnRef>,
}

impl WindowPartitioning {
    /// The collation of each partitioning key, or nothing when no key has one.
    pub fn key_collations(&self) -> impl ExactSizeIterator<Item = &Collation> {
        collations_unless_all_unspecified(&self.partition_by_list, |key| &key.column.collation)
    }
}

/// The `ORDER BY` of a window.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WindowOrdering {
    pub hint_list: Vec<ResolvedOption>,
    pub order_by_item_list: Vec<OrderByItem>,
}

/// A window frame: `ROWS` or `RANGE` between two boundaries.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WindowFrame {
    pub unit: FrameUnit,
    pub start: WindowFrameExpr,
    pub end: WindowFrameExpr,
}

labelled_enum! {
    /// Whether a window frame counts rows or ranges of ordering-key values.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum FrameUnit {
        Rows => "ROWS",
        Range => "RANGE",
    }
    pub fn label(self) -> &'static str;
}

/// One boundary of a [`WindowFrame`].
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum WindowFrameExpr {
    UnboundedPreceding,
    OffsetPreceding(Expr),
    CurrentRow,
    OffsetFollowing(Expr),
    UnboundedFollowing,
}

impl WindowFrameExpr {
    /// The boundary's kind, without its offset.
    pub fn boundary_type(&self) -> BoundaryType {
        match self {
            WindowFrameExpr::UnboundedPreceding => BoundaryType::UnboundedPreceding,
            WindowFrameExpr::OffsetPreceding(_) => BoundaryType::OffsetPreceding,
            WindowFrameExpr::CurrentRow => BoundaryType::CurrentRow,
            WindowFrameExpr::OffsetFollowing(_) => BoundaryType::OffsetFollowing,
            WindowFrameExpr::UnboundedFollowing => BoundaryType::UnboundedFollowing,
        }
    }

    /// The offset expression of an `n PRECEDING` or `n FOLLOWING` boundary.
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
    /// The kind of a window frame boundary.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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
    /// An aggregate or window call's `IGNORE NULLS` or `RESPECT NULLS`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum NullHandlingModifier {
        /// Neither was written.
        #[default]
        DefaultNullHandling => None,
        IgnoreNulls => Some("IGNORE_NULLS"),
        RespectNulls => Some("RESPECT_NULLS"),
    }
    pub fn label(self) -> Option<&'static str>;
}

/// `ORDER BY` of a query.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct OrderByScan {
    pub hint_list: Vec<ResolvedOption>,
    pub input: ScanSpine,
    pub items: Vec<OrderByItem>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
}

/// One key of an `ORDER BY`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct OrderByItem {
    pub column_ref: KeyColumnRef,
    pub collation: Collation,
    pub is_descending: bool,
    pub null_order: NullOrderMode,
}

/// `LIMIT` and `OFFSET` of a query.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct LimitOffsetScan {
    pub input: ScanSpine,
    pub limit: Expr,
    pub offset: Option<Expr>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
}

/// `UNION`, `INTERSECT` or `EXCEPT` over two or more inputs.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct SetOperationScan {
    pub hint_list: Vec<ResolvedOption>,
    pub op_type: SetOperationType,
    pub column_match_mode: SetOperationColumnMatchMode,
    pub column_propagation_mode: SetOperationColumnPropagationMode,
    pub input_item_list: Vec<SetOperationItem>,
    pub column_list: Vec<ResolvedColumn>,
}

/// How a set operation matches the columns of its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum SetOperationColumnMatchMode {
    ByPosition,
    /// `CORRESPONDING`: by name.
    Corresponding,
    /// `CORRESPONDING BY (...)`: by the listed names.
    CorrespondingBy,
}

/// Which columns a name-matched set operation keeps: `STRICT` requires every
/// input to have the same names; `INNER`, `LEFT` and `FULL` keep the common,
/// first input's or all names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum SetOperationColumnPropagationMode {
    Strict,
    Inner,
    Left,
    Full,
}

/// One input of a set operation or recursive query.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct SetOperationItem {
    pub scan: ScanSpine,
    /// The input's columns, in the order the operation combines them.
    pub output_column_list: Vec<ResolvedColumn>,
}

labelled_enum! {
    /// The operator and quantifier of a [`SetOperationScan`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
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

/// The body of a recursive `WITH` entry or recursive view: a `UNION` whose
/// recursive term reads the rows the previous iteration produced.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct RecursiveScan {
    pub hint_list: Vec<ResolvedOption>,
    pub op_type: RecursiveSetOperationType,
    pub non_recursive_term: Box<SetOperationItem>,
    pub recursive_term: Box<SetOperationItem>,
    pub column_list: Vec<ResolvedColumn>,
}

labelled_enum! {
    /// The `UNION` quantifier of a [`RecursiveScan`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum RecursiveSetOperationType {
        UnionAll => "UNION_ALL",
        UnionDistinct => "UNION_DISTINCT",
    }
    pub fn label(self) -> &'static str;
}

/// A recursive term's read of the rows the previous iteration produced.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct RecursiveRefScan {
    pub hint_list: Vec<ResolvedOption>,
    pub column_list: Vec<ResolvedColumn>,
    pub node_source: Option<NodeSource>,
}

/// A query with a `WITH` clause.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WithScan {
    pub entries: Vec<WithEntry>,
    pub query: Box<Scan>,
    pub column_list: Vec<ResolvedColumn>,
    pub is_ordered: bool,
    /// Whether the clause was written `WITH RECURSIVE`.
    pub recursive: bool,
}

/// A named subquery of a `WITH` clause.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WithEntry {
    pub name: String,
    pub subquery: Scan,
}

/// A read of a `WITH` entry by name; each read has its own columns.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WithRefScan {
    pub hint_list: Vec<ResolvedOption>,
    pub with_query_name: String,
    pub column_list: Vec<ResolvedColumn>,
    pub node_source: Option<NodeSource>,
}
