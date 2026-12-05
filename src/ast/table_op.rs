use super::dump::{Dump, Dumper, node};
use super::{Alias, Expr, Identifier, MatchRecognizeClause, PartitionBy, PathExpression};
use crate::error::Span;

node!(
    enum PivotOrUnpivot {
        Pivot(PivotClause),
        Unpivot(UnpivotClause),
    }
);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    PivotExpression { !expr: Expr, ?alias: Alias },
    PivotValue { !expr: Expr, ?alias: Alias },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnpivotNullFilter {
    Unspecified,
    Include,
    Exclude,
}

node! {
    UnpivotColumnList as "ExpressionList" { ..columns: Expr },
    UnpivotInItem { !columns: UnpivotColumnList, ?label: UnpivotInItemLabel },
    UnpivotInItemLabel { !value: Expr },
}

node!(
    enum PostfixTableOperator {
        Sample(Box<SampleClause>),
        MatchRecognize(Box<MatchRecognizeClause>),
    }
);

node! {
    SampleClause { !method: Identifier, !size: SampleSize, ?suffix: SampleSuffix },
    SampleSize { !value: Expr, -unit: SampleUnit, ?partition_by: PartitionBy },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleUnit {
    Rows,
    Percent,
}

node! {
    SampleSuffix { ?with_weight: WithWeight, ?repeatable: RepeatableClause },
    WithWeight { ?alias: Alias },
    RepeatableClause { !value: Expr },
}
