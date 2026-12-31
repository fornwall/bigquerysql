use super::*;

node! {
    /// The right-hand side of `IN`, or of a quantified comparison such as `= ANY`.
    kind PredicateRhs {
        /// `(value, ...)`.
        List(Box<InList>),
        Subquery(Box<Query>),
        /// `UNNEST(array)`.
        Unnest(Box<UnnestExpression>),
    },
    /// The values of a [`PredicateRhs`].
    list InList { Expr },
    /// `UNNEST(array [AS alias], ... [, mode => array_zip_mode])`.
    UnnestExpression { args: Vec<AliasedExpr>, array_zip_mode: Option<Box<Expr>> },
    /// An `expression [AS alias]`: an argument of `UNNEST` or `STRUCT`, an aggregate or a value of
    /// a `PIVOT`, or a value of `EXECUTE IMMEDIATE ... USING`.
    AliasedExpr {
        /// GoogleSQL's name for the node, such as `"StructConstructorArg"`.
        -name: &'static str,
        expr: Expr, alias: Option<Alias>,
    } as *name,
    /// A clause of a keyword and an expression, such as the `UNTIL condition` of a loop.
    ExprClause {
        /// GoogleSQL's name for the node, such as `"UntilClause"`.
        -name: &'static str,
        expr: Expr,
    } as *name,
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
    pub enum AnySomeAll {
        Any => "ANY",
        Some => "SOME",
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

labelled_enum! {
    /// The type keyword of a typed literal such as `DATE '2024-01-01'` or `JSON '{}'`.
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

/// The pieces of a string or bytes literal: the first and those after it.
pub type LiteralComponents = (LiteralComponent, Vec<LiteralComponent>);

node! {
    /// One quoted piece of a literal; adjacent ones, as in `'a' 'b'`, concatenate.
    LiteralComponent {} as |sql: &str, span: Span| {
        let text = span.text(sql);
        let prefix = text.split(['\'', '"']).next().unwrap_or_default();
        let kind = if prefix.contains(['b', 'B']) { "Bytes" } else { "String" };
        format!("{kind}LiteralComponent({text})")
    },
}
