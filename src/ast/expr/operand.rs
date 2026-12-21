use super::super::dump::{Dump, Dumper};
use super::super::node::node;
use super::super::{Alias, BinaryOp, Expr, Query};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

/// The right-hand side of `IN`, or of a quantified comparison such as `= ANY`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PredicateRhs {
    /// `(value, ...)`.
    List(Vec<Expr>),
    /// `(subquery)`.
    Subquery(Box<Query>),
    /// `UNNEST(array)`.
    Unnest(Box<UnnestExpression>),
}

impl Dump for PredicateRhs {
    fn dump(&self, d: &mut Dumper) {
        match self {
            PredicateRhs::List(list) => {
                if let Some(first) = list.first()
                    && let Some(last) = list.last()
                {
                    d.list_node(
                        "InList",
                        first
                            .span_with_parentheses()
                            .to(last.span_with_parentheses()),
                        list,
                    );
                }
            }
            PredicateRhs::Subquery(query) => query.dump(d),
            PredicateRhs::Unnest(unnest) => unnest.dump(d),
        }
    }
}

node! {
    /// `UNNEST(array [AS alias], ... [, mode => value])`; `array_zip_mode` holds the named
    /// `mode` argument.
    UnnestExpression { ..args: ExpressionWithOptAlias, ?array_zip_mode: Box<Expr> },
    /// An expression with an optional alias, as in an `UNNEST` argument.
    ExpressionWithOptAlias { !expr: Expr, ?alias: Alias },
    /// `FORMAT format [AT TIME ZONE time_zone]` inside `CAST`.
    FormatClause { !format: Expr, ?time_zone: Expr },
}

/// The operator of a quantified comparison, as in `x = ANY (...)` or `x LIKE ALL (...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum QuantifiedOp {
    /// A comparison operator.
    Compare(BinaryOp),
    /// `LIKE`, or `NOT LIKE` when `negated`.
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
    /// The quantifier of a quantified comparison.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AnySomeAll {
        /// `ANY`
        Any => "ANY",
        /// `SOME`
        Some => "SOME",
        /// `ALL`
        All => "ALL",
    }
    pub(crate) fn label(self) -> &'static str;
}

/// What an expression subquery produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubqueryModifier {
    /// `(subquery)`, a scalar subquery.
    Scalar,
    /// `EXISTS (subquery)`.
    Exists,
    /// `ARRAY (subquery)`.
    Array,
    /// `VALUE { graph query }`.
    Value,
}

node! {
    /// One `expression [AS alias]` argument of `STRUCT(...)`.
    StructConstructorArg { !expr: Expr, ?alias: Alias },
    /// One `value AS path` argument of `REPLACE_FIELDS(...)`.
    ReplaceFieldsArg { !expr: Expr, !path: Expr },
}

labelled_enum! {
    /// The type keyword of a typed literal such as `DATE '2024-01-01'` or `JSON '{}'`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum TypedLiteralKind {
        /// `DATE`
        Date => "DateOrTimeLiteral(TYPE_DATE)",
        /// `DATETIME`
        Datetime => "DateOrTimeLiteral(TYPE_DATETIME)",
        /// `TIME`
        Time => "DateOrTimeLiteral(TYPE_TIME)",
        /// `TIMESTAMP`
        Timestamp => "DateOrTimeLiteral(TYPE_TIMESTAMP)",
        /// `NUMERIC`
        Numeric => "NumericLiteral",
        /// `BIGNUMERIC`
        BigNumeric => "BigNumericLiteral",
        /// `JSON`
        Json => "JSONLiteral",
    }
    pub(super) fn label(self) -> &'static str;
}

/// One quoted piece of a string or bytes literal; adjacent pieces, as in `'a' 'b'`, concatenate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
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
