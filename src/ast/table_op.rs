use super::dump::{Dump, Dumper};
use super::node::node;
use super::{Alias, Expr, Identifier, MatchRecognizeClause, PartitionBy, PathExpression};
use crate::error::Span;

node!(
    /// A `PIVOT` or `UNPIVOT` after a table in `FROM`.
    enum PivotOrUnpivot {
        Pivot(PivotClause),
        Unpivot(UnpivotClause),
    }
);

/// `PIVOT (aggregate [AS alias], ... FOR expression IN (value [AS alias], ...)) [AS alias]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct PivotClause {
    pub exprs: Vec<PivotExpression>,
    pub exprs_span: Span,
    pub for_expr: Expr,
    pub values: Vec<PivotValue>,
    pub values_span: Span,
    pub alias: Option<Alias>,
    pub span: Span,
}

impl Dump for PivotClause {
    fn dump(&self, d: &mut Dumper) {
        d.line("PivotClause", self.span);
        d.child(|d| {
            d.list_node("PivotExpressionList", self.exprs_span, &self.exprs);
            self.for_expr.dump(d);
            d.list_node("PivotValueList", self.values_span, &self.values);
            d.opt(self.alias.as_ref());
        });
    }
}

node! {
    /// One `aggregate [AS alias]` of a `PIVOT`.
    PivotExpression { !expr: Expr, ?alias: Alias },
    /// One `value [AS alias]` in a `PIVOT`'s `IN` list.
    PivotValue { !expr: Expr, ?alias: Alias },
}

/// `UNPIVOT [{INCLUDE | EXCLUDE} NULLS] (values FOR name IN (columns [AS label], ...))
/// [AS alias]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct UnpivotClause {
    pub null_filter: UnpivotNullFilter,
    pub value_columns: UnpivotColumnList,
    pub for_expr: PathExpression,
    pub in_items: Vec<UnpivotInItem>,
    pub in_items_span: Span,
    pub alias: Option<Alias>,
    pub span: Span,
}

impl Dump for UnpivotClause {
    fn dump(&self, d: &mut Dumper) {
        let label = match self.null_filter {
            UnpivotNullFilter::Unspecified => "UnpivotClause",
            UnpivotNullFilter::Include => "UnpivotClause(INCLUDE NULLS)",
            UnpivotNullFilter::Exclude => "UnpivotClause(EXCLUDE NULLS)",
        };
        d.line(label, self.span);
        d.child(|d| {
            self.value_columns.dump(d);
            self.for_expr.dump(d);
            d.list_node("UnpivotInItemList", self.in_items_span, &self.in_items);
            d.opt(self.alias.as_ref());
        });
    }
}

/// Whether an [`UnpivotClause`] keeps rows whose values are all `NULL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnpivotNullFilter {
    /// Neither `INCLUDE NULLS` nor `EXCLUDE NULLS`.
    Unspecified,
    /// `INCLUDE NULLS`
    Include,
    /// `EXCLUDE NULLS`
    Exclude,
}

node! {
    /// The value column or parenthesized columns of an `UNPIVOT` or of one of its `IN` items.
    UnpivotColumnList as "ExpressionList" { ..columns: Expr },
    /// One `column [AS label]` or `(column, ...) [AS label]` in an `UNPIVOT`'s `IN` list.
    UnpivotInItem { !columns: UnpivotColumnList, ?label: UnpivotInItemLabel },
    /// The `AS label` of an `UNPIVOT` `IN` item.
    UnpivotInItemLabel { !value: Expr },
}

node!(
    /// An operator after a table in `FROM`: `TABLESAMPLE` or `MATCH_RECOGNIZE`.
    enum PostfixTableOperator {
        Sample(Box<SampleClause>),
        MatchRecognize(Box<MatchRecognizeClause>),
    }
);

node! {
    /// `TABLESAMPLE method (size) [WITH WEIGHT ...] [REPEATABLE (seed)]`.
    SampleClause { !method: Identifier, !size: SampleSize, ?suffix: SampleSuffix },
    /// `size {ROWS | PERCENT} [PARTITION BY ...]` of a `TABLESAMPLE`.
    SampleSize { !value: Expr, -unit: SampleUnit, ?partition_by: PartitionBy },
}

/// What a [`SampleSize`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleUnit {
    /// `ROWS`
    Rows,
    /// `PERCENT`
    Percent,
}

node! {
    /// The `WITH WEIGHT` and `REPEATABLE` clauses after a `TABLESAMPLE` size.
    SampleSuffix { ?with_weight: WithWeight, ?repeatable: RepeatableClause },
    /// `WITH WEIGHT [[AS] alias]`.
    WithWeight { ?alias: Alias },
    /// `REPEATABLE (seed)`.
    RepeatableClause { !value: Expr },
}
