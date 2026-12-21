use super::node::{Kind as _, node, with_modifiers};
use super::{Alias, Expr, Identifier, OptionsList, OrderBy, PartitionBy, SelectList};

node! {
    /// `MATCH_RECOGNIZE (... MEASURES ... PATTERN (...) DEFINE ...) [AS alias]` after a table.
    MatchRecognizeClause {
        options: Option<OptionsList>, partition_by: Option<PartitionBy>, order_by: OrderBy,
        measures: SelectList, after_match_skip: Option<AfterMatchSkipClause>, pattern: RowPattern,
        definitions: SelectList, alias: Option<Alias>,
    },
    /// `AFTER MATCH SKIP {PAST LAST ROW | TO NEXT ROW}`.
    #[derive(Copy)]
    AfterMatchSkipClause { -target: AfterMatchSkipTarget },
}

/// Where matching resumes after a `MATCH_RECOGNIZE` match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AfterMatchSkipTarget {
    /// `PAST LAST ROW`
    PastLastRow,
    /// `TO NEXT ROW`
    ToNextRow,
}

node! {
    /// A row pattern of `MATCH_RECOGNIZE`'s `PATTERN (...)`; `parenthesized` records whether it
    /// was written in parentheses.
    RowPattern { kind: RowPatternKind, -parenthesized: bool } as match (kind, parenthesized) {
        (RowPatternKind::Empty, true) => "EmptyRowPattern(parenthesized=true)".to_string(),
        (RowPatternKind::Empty, false) => "EmptyRowPattern".to_string(),
        _ => format!("RowPattern{}", kind.name()),
    },
}

impl RowPattern {
    pub(crate) fn absorbs(&self, op: RowPatternOp) -> bool {
        !self.parenthesized
            && matches!(&self.kind, RowPatternKind::Operation { op: existing, .. } if *existing == op)
    }
}

node! {
    /// What a [`RowPattern`] matches.
    kind RowPatternKind {
        /// A pattern variable that `DEFINE` names.
        Variable(Identifier),
        /// `^` or `$`.
        Anchor { -anchor: RowPatternAnchor },
        /// An empty pattern, as in `()`.
        Empty,
        /// Alternation (`a | b`) or concatenation (`a b`) of two or more patterns.
        Operation {
            -op: RowPatternOp,
            inputs: Vec<RowPattern>,
        },
        /// A pattern followed by a quantifier, as in `a+` or `a{2,}`.
        Quantification {
            operand: Box<RowPattern>,
            quantifier: Box<Quantifier>,
        },
    },
}

/// The operator of [`RowPatternKind::Operation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowPatternOp {
    /// `a | b`
    Alternate,
    /// `a b`
    Concat,
}

/// A row pattern anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowPatternAnchor {
    /// `^`, the start of the partition.
    Start,
    /// `$`, the end of the partition.
    End,
}

node! {
    /// A repetition quantifier of a row or graph path pattern; `is_reluctant` marks a trailing
    /// `?`.
    Quantifier { kind: QuantifierKind, -is_reluctant: bool } as with_modifiers(
        format!("{}Quantifier", kind.name()),
        &[is_reluctant.then_some("is_reluctant=true")],
    ),
    /// The repetition a [`Quantifier`] allows.
    kind QuantifierKind {
        /// `?`, `+` or `*`.
        Symbol { -symbol: QuantifierSymbol },
        /// `{[lower], [upper]}`.
        Bounded {
            lower: QuantifierBound,
            upper: QuantifierBound,
        },
        /// `{count}`.
        Fixed(Expr),
    },
}

/// A single-character quantifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuantifierSymbol {
    /// `?`, zero or one.
    QuestionMark,
    /// `+`, one or more.
    Plus,
    /// `*`, zero or more.
    Star,
}

node! {
    /// One bound of a `{lower, upper}` quantifier; `bound` is `None` when omitted.
    QuantifierBound { bound: Option<Expr> },
}
