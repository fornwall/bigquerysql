use super::dump::{Dump, Dumper, node};
use super::{Alias, Expr, Identifier, OptionsList, OrderBy, PartitionBy, SelectColumn};
use crate::error::Span;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

node!(#[derive(Copy)] AfterMatchSkipClause { -target: AfterMatchSkipTarget });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AfterMatchSkipTarget {
    PastLastRow,
    ToNextRow,
}

node!(RowPattern label: |n| match n.kind {
    RowPatternKind::Variable(_) => "RowPatternVariable",
    RowPatternKind::Anchor(_) => "RowPatternAnchor",
    RowPatternKind::Empty if n.parenthesized => "EmptyRowPattern(parenthesized=true)",
    RowPatternKind::Empty => "EmptyRowPattern",
    RowPatternKind::Operation { .. } => "RowPatternOperation",
    RowPatternKind::Quantification { .. } => "RowPatternQuantification",
}, {
    !kind: {RowPatternKind}, -parenthesized: bool,
});

impl RowPattern {
    pub(crate) fn absorbs(&self, op: RowPatternOp) -> bool {
        !self.parenthesized
            && matches!(&self.kind, RowPatternKind::Operation { op: existing, .. } if *existing == op)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowPatternKind {
    Variable(Identifier),
    Anchor(RowPatternAnchor),
    Empty,
    Operation {
        op: RowPatternOp,
        inputs: Vec<RowPattern>,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowPatternOp {
    Alternate,
    Concat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowPatternAnchor {
    Start,
    End,
}

node!(Quantifier label: |n| {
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
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QuantifierKind {
    Symbol(QuantifierSymbol),
    Bounded {
        lower: QuantifierBound,
        upper: QuantifierBound,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuantifierSymbol {
    QuestionMark,
    Plus,
    Star,
}

node!(QuantifierBound { ?bound: Expr });
