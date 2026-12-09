use super::dump::{Dump, Dumper};
use super::node::node;
use super::{Alias, Expr, Identifier, OptionsList, OrderBy, PartitionBy, SelectColumn};
use crate::error::Span;

/// `MATCH_RECOGNIZE (... MEASURES ... PATTERN (...) DEFINE ...) [AS alias]` after a table.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct MatchRecognizeClause {
    pub options: Option<OptionsList>,
    pub partition_by: Option<PartitionBy>,
    pub order_by: OrderBy,
    pub measures: Vec<SelectColumn>,
    pub measures_span: Span,
    pub after_match_skip: Option<AfterMatchSkipClause>,
    pub pattern: RowPattern,
    pub definitions: Vec<SelectColumn>,
    pub definitions_span: Span,
    pub alias: Option<Alias>,
    pub span: Span,
}

impl Dump for MatchRecognizeClause {
    fn dump(&self, d: &mut Dumper) {
        d.line("MatchRecognizeClause", self.span);
        d.child(|d| {
            d.opt(self.options.as_ref());
            d.opt(self.partition_by.as_ref());
            self.order_by.dump(d);
            d.list_node("SelectList", self.measures_span, &self.measures);
            d.opt(self.after_match_skip.as_ref());
            self.pattern.dump(d);
            d.list_node("SelectList", self.definitions_span, &self.definitions);
            d.opt(self.alias.as_ref());
        });
    }
}

node!(
    /// `AFTER MATCH SKIP {PAST LAST ROW | TO NEXT ROW}`.
    #[derive(Copy)] AfterMatchSkipClause { -target: AfterMatchSkipTarget }
);

/// Where matching resumes after a `MATCH_RECOGNIZE` match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AfterMatchSkipTarget {
    /// `PAST LAST ROW`
    PastLastRow,
    /// `TO NEXT ROW`
    ToNextRow,
}

node!(
    /// A row pattern of `MATCH_RECOGNIZE`'s `PATTERN (...)`; `parenthesized` records whether it
    /// was written in parentheses.
    RowPattern label: |n| match n.kind {
        RowPatternKind::Variable(_) => "RowPatternVariable",
        RowPatternKind::Anchor(_) => "RowPatternAnchor",
        RowPatternKind::Empty if n.parenthesized => "EmptyRowPattern(parenthesized=true)",
        RowPatternKind::Empty => "EmptyRowPattern",
        RowPatternKind::Operation { .. } => "RowPatternOperation",
        RowPatternKind::Quantification { .. } => "RowPatternQuantification",
    }, {
        !kind: {RowPatternKind}, -parenthesized: bool,
    }
);

impl RowPattern {
    pub(crate) fn absorbs(&self, op: RowPatternOp) -> bool {
        !self.parenthesized
            && matches!(&self.kind, RowPatternKind::Operation { op: existing, .. } if *existing == op)
    }
}

/// The shape of a [`RowPattern`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum RowPatternKind {
    /// A pattern variable that `DEFINE` names.
    Variable(Identifier),
    /// `^` or `$`.
    Anchor(RowPatternAnchor),
    /// An empty pattern, as in `()`.
    Empty,
    /// Alternation (`a | b`) or concatenation (`a b`) of two or more patterns.
    Operation {
        op: RowPatternOp,
        inputs: Vec<RowPattern>,
    },
    /// A pattern followed by a quantifier, as in `a+` or `a{2,}`.
    Quantification {
        operand: Box<RowPattern>,
        quantifier: Box<Quantifier>,
    },
}

impl Dump for RowPatternKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            RowPatternKind::Variable(name) => name.dump(d),
            RowPatternKind::Anchor(_) | RowPatternKind::Empty => {}
            RowPatternKind::Operation { inputs, .. } => d.each(inputs),
            RowPatternKind::Quantification {
                operand,
                quantifier,
            } => {
                operand.dump(d);
                quantifier.dump(d);
            }
        }
    }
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

node!(
    /// A repetition quantifier of a row or graph path pattern; `is_reluctant` marks a trailing
    /// `?`.
    Quantifier label: |n| {
        let name = match n.kind {
            QuantifierKind::Symbol(_) => "SymbolQuantifier",
            QuantifierKind::Bounded { .. } => "BoundedQuantifier",
            QuantifierKind::Fixed(_) => "FixedQuantifier",
        };
        if n.is_reluctant {
            format!("{name}(is_reluctant=true)")
        } else {
            name.to_string()
        }
    }, {
        !kind: {QuantifierKind}, -is_reluctant: bool,
    }
);

/// The repetition a [`Quantifier`] allows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum QuantifierKind {
    /// `?`, `+` or `*`.
    Symbol(QuantifierSymbol),
    /// `{[lower], [upper]}`.
    Bounded {
        lower: QuantifierBound,
        upper: QuantifierBound,
    },
    /// `{count}`.
    Fixed(Expr),
}

impl Dump for QuantifierKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            QuantifierKind::Symbol(_) => {}
            QuantifierKind::Bounded { lower, upper } => {
                lower.dump(d);
                upper.dump(d);
            }
            QuantifierKind::Fixed(bound) => bound.dump(d),
        }
    }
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

node!(
    /// One bound of a `{lower, upper}` quantifier; `bound` is `None` when omitted.
    QuantifierBound { ?bound: Expr }
);
