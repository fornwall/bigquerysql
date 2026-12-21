use super::node::node;
use super::{Alias, Expr, Identifier, MatchRecognizeClause, PartitionBy, PathExpression};
use crate::labelled_enum::labelled_enum;

node! {
    /// A `PIVOT` or `UNPIVOT` after a table in `FROM`.
    enum PivotOrUnpivot {
        Pivot(PivotClause),
        Unpivot(UnpivotClause),
    },
    /// `PIVOT (aggregate [AS alias], ... FOR expression IN (value [AS alias], ...)) [AS alias]`.
    PivotClause {
        exprs: PivotExpressionList, for_expr: Expr, values: PivotValueList, alias: Option<Alias>,
    },
    /// The aggregates of a `PIVOT`.
    list PivotExpressionList { PivotExpression },
    /// One `aggregate [AS alias]` of a `PIVOT`.
    PivotExpression { expr: Expr, alias: Option<Alias> },
    /// The values of a `PIVOT`'s `IN` list.
    list PivotValueList { PivotValue },
    /// One `value [AS alias]` in a `PIVOT`'s `IN` list.
    PivotValue { expr: Expr, alias: Option<Alias> },
    /// `UNPIVOT [{INCLUDE | EXCLUDE} NULLS] (values FOR name IN (columns [AS label], ...))
    /// [AS alias]`.
    UnpivotClause {
        +null_filter: UnpivotNullFilter, value_columns: UnpivotColumnList,
        for_expr: PathExpression, in_items: UnpivotInItemList, alias: Option<Alias>,
    },
}

labelled_enum! {
    /// Whether an [`UnpivotClause`] keeps rows whose values are all `NULL`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum UnpivotNullFilter {
        /// Neither `INCLUDE NULLS` nor `EXCLUDE NULLS`.
        Unspecified => None,
        /// `INCLUDE NULLS`
        Include => Some("INCLUDE NULLS"),
        /// `EXCLUDE NULLS`
        Exclude => Some("EXCLUDE NULLS"),
    }
    pub(super) fn label(self) -> Option<&'static str>;
}

node! {
    /// The value column or parenthesized columns of an `UNPIVOT` or of one of its `IN` items.
    list UnpivotColumnList { Expr } as "ExpressionList",
    /// The items of an `UNPIVOT`'s `IN` list.
    list UnpivotInItemList { UnpivotInItem },
    /// One `column [AS label]` or `(column, ...) [AS label]` in an `UNPIVOT`'s `IN` list.
    UnpivotInItem { columns: UnpivotColumnList, label: Option<UnpivotInItemLabel> },
    /// The `AS label` of an `UNPIVOT` `IN` item.
    UnpivotInItemLabel { value: Expr },
    /// An operator after a table in `FROM`: `TABLESAMPLE` or `MATCH_RECOGNIZE`.
    enum PostfixTableOperator {
        Sample(Box<SampleClause>),
        MatchRecognize(Box<MatchRecognizeClause>),
    },
    /// `TABLESAMPLE method (size) [WITH WEIGHT ...] [REPEATABLE (seed)]`.
    SampleClause { method: Identifier, size: SampleSize, suffix: Option<SampleSuffix> },
    /// `size {ROWS | PERCENT} [PARTITION BY ...]` of a `TABLESAMPLE`.
    SampleSize { value: Expr, -unit: SampleUnit, partition_by: Option<PartitionBy> },
}

labelled_enum! {
    /// What a [`SampleSize`] counts.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum SampleUnit {
        /// `ROWS`
        Rows => "ROWS",
        /// `PERCENT`
        Percent => "PERCENT",
    }
    pub fn label(self) -> &'static str;
}

node! {
    /// The `WITH WEIGHT` and `REPEATABLE` clauses after a `TABLESAMPLE` size.
    SampleSuffix { with_weight: Option<WithWeight>, repeatable: Option<RepeatableClause> },
    /// `WITH WEIGHT [[AS] alias]`.
    WithWeight { alias: Option<Alias> },
    /// `REPEATABLE (seed)`.
    RepeatableClause { value: Expr },
}
