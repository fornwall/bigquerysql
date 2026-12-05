use super::super::dump::{Dump, Dumper, node};
use super::super::{Alias, BinaryOp, Expr, Query};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PredicateRhs {
    List(Vec<Expr>),
    Subquery(Box<Query>),
    Unnest(Box<UnnestExpression>),
}

impl Dump for PredicateRhs {
    fn dump(&self, d: &mut Dumper) {
        match self {
            PredicateRhs::List(list) => {
                if let Some(first) = list.first()
                    && let Some(last) = list.last()
                {
                    d.list_node("InList", first.span().to(last.span()), list);
                }
            }
            PredicateRhs::Subquery(query) => query.dump(d),
            PredicateRhs::Unnest(unnest) => unnest.dump(d),
        }
    }
}

node! {
    UnnestExpression { ..args: ExpressionWithOptAlias, ?array_zip_mode: Box<Expr> },
    ExpressionWithOptAlias { !expr: Expr, ?alias: Alias },
    FormatClause { !format: Expr, ?time_zone: Expr },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuantifiedOp {
    Compare(BinaryOp),
    Like { negated: bool },
}

impl QuantifiedOp {
    pub(super) fn label(self) -> String {
        match self {
            QuantifiedOp::Compare(op) => {
                format!("QuantifiedComparisonExpression({})", op.symbol())
            }
            QuantifiedOp::Like { negated: false } => "LikeExpression(LIKE)".to_string(),
            QuantifiedOp::Like { negated: true } => "LikeExpression(NOT LIKE)".to_string(),
        }
    }
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AnySomeAll {
        Any => "ANY",
        Some => "SOME",
        All => "ALL",
    }
    pub(crate) fn label(self) -> &'static str;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubqueryModifier {
    Scalar,
    Exists,
    Array,
    Value,
}

node! {
    StructConstructorArg { !expr: Expr, ?alias: Alias },
    ReplaceFieldsArg { !expr: Expr, !path: Expr },
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum TypedLiteralKind {
        Date => "DateOrTimeLiteral(TYPE_DATE)",
        Datetime => "DateOrTimeLiteral(TYPE_DATETIME)",
        Time => "DateOrTimeLiteral(TYPE_TIME)",
        Timestamp => "DateOrTimeLiteral(TYPE_TIMESTAMP)",
        Numeric => "NumericLiteral",
        BigNumeric => "BigNumericLiteral",
        Json => "JSONLiteral",
    }
    pub(super) fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LiteralComponent {
    pub span: Span,
}

impl LiteralComponent {
    pub(crate) fn dump_as(&self, d: &mut Dumper, label: &str) {
        let image = d.image(self.span);
        d.line(&format!("{label}({image})"), self.span);
    }
}

impl Dump for LiteralComponent {
    fn dump(&self, d: &mut Dumper) {
        self.dump_as(d, "LiteralComponent");
    }
}
