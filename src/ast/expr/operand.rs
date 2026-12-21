use super::super::node::node;
use super::super::{Alias, BinaryOp, Expr, Query};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node! {
    /// The right-hand side of `IN`, or of a quantified comparison such as `= ANY`.
    kind PredicateRhs {
        /// `(value, ...)`.
        List(Box<InList>),
        /// `(subquery)`.
        Subquery(Box<Query>),
        /// `UNNEST(array)`.
        Unnest(Box<UnnestExpression>),
    },
    /// The values of a [`PredicateRhs`].
    list InList { Expr },
    /// `UNNEST(array [AS alias], ... [, mode => value])`; `array_zip_mode` holds the named
    /// `mode` argument.
    UnnestExpression { args: Vec<ExpressionWithOptAlias>, array_zip_mode: Option<Box<Expr>> },
    /// An expression with an optional alias, as in an `UNNEST` argument.
    ExpressionWithOptAlias { expr: Expr, alias: Option<Alias> },
    /// `FORMAT format [AT TIME ZONE time_zone]` inside `CAST`.
    FormatClause { format: Expr, time_zone: Option<Expr> },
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
    /// The keyword in upper case, such as `"ANY"`.
    pub fn keyword(self) -> &'static str;
}

node! {
    /// The quantifier keyword of a quantified comparison.
    AnySomeAllOp { +op: AnySomeAll },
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
    StructConstructorArg { expr: Expr, alias: Option<Alias> },
    /// One `value AS path` argument of `REPLACE_FIELDS(...)`.
    ReplaceFieldsArg { expr: Expr, path: Expr },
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

node! {
    /// One quoted piece of a string or bytes literal; adjacent pieces, as in `'a' 'b'`,
    /// concatenate.
    LiteralComponent {} as |sql: &str, span: Span| {
        let text = span.text(sql);
        let prefix = text.split(['\'', '"']).next().unwrap_or_default();
        let kind = if prefix.contains(['b', 'B']) { "Bytes" } else { "String" };
        format!("{kind}LiteralComponent({text})")
    },
}
