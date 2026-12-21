use super::Parser;
use super::list::list_span;
use super::select::aliased_select_column;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

struct PatternPart {
    pattern: RowPattern,
    tokens: Option<Span>,
}

impl PatternPart {
    fn consumed(pattern: RowPattern, tokens: Span) -> Self {
        PatternPart {
            pattern,
            tokens: Some(tokens),
        }
    }
}

impl Parser<'_> {
    pub(super) fn at_match_recognize(&self) -> bool {
        self.at(kw::MATCH_RECOGNIZE)
    }

    pub(super) fn parse_match_recognize_clause(&mut self) -> Result<MatchRecognizeClause> {
        let start = self.expect(kw::MATCH_RECOGNIZE)?;
        self.expect(TokenKind::LParen)?;

        let partition_by = self.parse_optional_partition_by()?;
        let order_by = self.parse_order_by_clause()?;

        self.expect(kw::MEASURES)?;
        let measures = self.comma_separated(Self::parse_measure)?;
        let measures_span = list_span(&measures, SelectColumn::span);

        let after_match_skip = self.parse_optional_after_match_skip()?;

        self.expect(kw::PATTERN)?;
        self.expect(TokenKind::LParen)?;
        let pattern = self.recurse(Self::parse_row_pattern_expr)?.pattern;
        self.expect_row_pattern_close()?;

        self.expect(kw::DEFINE)?;
        let definitions = self.comma_separated(Self::parse_pattern_variable_definition)?;
        let definitions_span = list_span(&definitions, SelectColumn::span);

        let options = self.parse_optional_options_list()?;
        let close = self.expect(TokenKind::RParen)?;
        let alias = self.parse_optional_alias()?;

        Ok(MatchRecognizeClause {
            options,
            partition_by,
            order_by,
            measures,
            measures_span,
            after_match_skip,
            pattern,
            definitions,
            definitions_span,
            span: start.to(close).to_end_of(&alias),
            alias,
        })
    }

    fn parse_measure(&mut self) -> Result<SelectColumn> {
        let expr = self.parse_expr(0)?;
        let as_span = self.expect(kw::AS)?;
        let name = self.parse_identifier()?;
        Ok(aliased_select_column(expr, as_span, name))
    }

    fn parse_pattern_variable_definition(&mut self) -> Result<SelectColumn> {
        let name = self.parse_identifier()?;
        let as_span = self.expect(kw::AS)?;
        let expr = self.parse_expr(0)?;
        Ok(aliased_select_column(expr, as_span, name))
    }

    fn parse_optional_after_match_skip(&mut self) -> Result<Option<AfterMatchSkipClause>> {
        if !self.eat(kw::AFTER) {
            return Ok(None);
        }
        self.expect(kw::MATCH)?;
        self.expect(kw::SKIP)?;
        let (target, start, which_row) = if self.at(kw::PAST) {
            (AfterMatchSkipTarget::PastLastRow, self.bump(), kw::LAST)
        } else if self.at(kw::TO) {
            (AfterMatchSkipTarget::ToNextRow, self.bump(), kw::NEXT)
        } else {
            return Err(self.expected_one_of(&["PAST", "TO"]));
        };
        self.expect(which_row)?;
        let end = self.expect(kw::ROW)?;
        Ok(Some(AfterMatchSkipClause {
            target,
            span: start.to(end),
        }))
    }

    fn parse_row_pattern_expr(&mut self) -> Result<PatternPart> {
        let mut left = self.parse_row_pattern_concatenation_or_empty()?;
        loop {
            let double = match self.kind() {
                TokenKind::Pipe => false,
                TokenKind::ConcatOp => true,
                _ => return Ok(left),
            };
            let op = self.bump();
            let right = self.parse_row_pattern_concatenation_or_empty()?;
            let loc = left.tokens.unwrap_or(op).to(right.tokens.unwrap_or(op));
            let mut pattern = left.pattern;
            if double {
                let middle = Span::new(op.start + 1, op.start + 1);
                pattern = combine_row_patterns(
                    RowPatternOp::Alternate,
                    pattern,
                    RowPattern {
                        kind: RowPatternKind::Empty,
                        parenthesized: false,
                        span: middle,
                    },
                    loc,
                );
            }
            left = PatternPart::consumed(
                combine_row_patterns(RowPatternOp::Alternate, pattern, right.pattern, loc),
                loc,
            );
        }
    }

    fn parse_row_pattern_concatenation_or_empty(&mut self) -> Result<PatternPart> {
        if !self.at_row_pattern_factor() {
            return Ok(PatternPart {
                pattern: RowPattern {
                    kind: RowPatternKind::Empty,
                    parenthesized: false,
                    span: self.empty_span_after_prev(),
                },
                tokens: None,
            });
        }
        let mut left = self.parse_row_pattern_factor()?;
        while self.at_row_pattern_factor() {
            let right = self.parse_row_pattern_factor()?;
            let loc = factor_tokens(&left).to(factor_tokens(&right));
            left = PatternPart::consumed(
                combine_row_patterns(RowPatternOp::Concat, left.pattern, right.pattern, loc),
                loc,
            );
        }
        Ok(left)
    }

    fn at_row_pattern_factor(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::Identifier { .. } | TokenKind::LParen | TokenKind::Caret | TokenKind::Dollar
        )
    }

    fn parse_row_pattern_factor(&mut self) -> Result<PatternPart> {
        let anchor = match self.kind() {
            TokenKind::Caret => Some(RowPatternAnchor::Start),
            TokenKind::Dollar => Some(RowPatternAnchor::End),
            _ => None,
        };
        if let Some(anchor) = anchor {
            let span = self.bump();
            return Ok(PatternPart::consumed(
                RowPattern {
                    kind: RowPatternKind::Anchor(anchor),
                    parenthesized: false,
                    span,
                },
                span,
            ));
        }
        let operand = self.parse_row_pattern_primary()?;
        if !self.at_row_pattern_quantifier() {
            return Ok(operand);
        }
        let quantifier = self.parse_row_pattern_quantifier()?;
        let tokens = factor_tokens(&operand).to(quantifier.span);
        Ok(PatternPart::consumed(
            RowPattern {
                kind: RowPatternKind::Quantification {
                    operand: Box::new(operand.pattern),
                    quantifier: Box::new(quantifier),
                },
                parenthesized: false,
                span: tokens,
            },
            tokens,
        ))
    }

    fn parse_row_pattern_primary(&mut self) -> Result<PatternPart> {
        if let TokenKind::Identifier { .. } = self.kind() {
            let name = self.parse_identifier()?;
            let span = name.span;
            return Ok(PatternPart::consumed(
                RowPattern {
                    kind: RowPatternKind::Variable(name),
                    parenthesized: false,
                    span,
                },
                span,
            ));
        }
        let open = self.expect(TokenKind::LParen)?;
        let mut inner = self.recurse(Self::parse_row_pattern_expr)?;
        let close = self.expect_row_pattern_close()?;
        inner.pattern.parenthesized = true;
        Ok(PatternPart::consumed(inner.pattern, open.to(close)))
    }

    fn expect_row_pattern_close(&mut self) -> Result<Span> {
        if self.at(TokenKind::RParen) {
            return Ok(self.bump());
        }
        Err(self.expected_one_of(&[")", "|", "||"]))
    }

    fn at_row_pattern_quantifier(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::PositionalParameter | TokenKind::Plus | TokenKind::Star | TokenKind::LBrace
        )
    }

    fn parse_row_pattern_quantifier(&mut self) -> Result<Quantifier> {
        if self.at(TokenKind::LBrace) {
            return self.parse_braced_quantifier();
        }
        let symbol = match self.kind() {
            TokenKind::PositionalParameter => QuantifierSymbol::QuestionMark,
            TokenKind::Plus => QuantifierSymbol::Plus,
            _ => QuantifierSymbol::Star,
        };
        let span = self.bump();
        Ok(self.finish_reluctant(Quantifier {
            kind: QuantifierKind::Symbol(symbol),
            is_reluctant: false,
            span,
        }))
    }

    fn parse_braced_quantifier(&mut self) -> Result<Quantifier> {
        let open = self.expect(TokenKind::LBrace)?;
        let lower = match self.parse_optional_quantifier_bound()? {
            Some(bound) if self.at(TokenKind::RBrace) => {
                let close = self.bump();
                return Ok(Quantifier {
                    kind: QuantifierKind::Fixed(bound),
                    is_reluctant: false,
                    span: open.to(close),
                });
            }
            lower => lower,
        };
        self.expect(TokenKind::Comma)?;
        let upper = self.parse_optional_quantifier_bound()?;
        let close = self.expect(TokenKind::RBrace)?;
        let span = open.to(close);
        Ok(self.finish_reluctant(Quantifier {
            kind: QuantifierKind::Bounded {
                lower: QuantifierBound { bound: lower, span },
                upper: QuantifierBound { bound: upper, span },
            },
            is_reluctant: false,
            span,
        }))
    }

    fn parse_optional_quantifier_bound(&mut self) -> Result<Option<Expr>> {
        self.parse_if(self.at_int_literal_or_parameter(), Self::parse_atom)
    }

    fn finish_reluctant(&mut self, quantifier: Quantifier) -> Quantifier {
        if !self.at(TokenKind::PositionalParameter) {
            return quantifier;
        }
        let mark = self.bump();
        Quantifier {
            is_reluctant: true,
            span: quantifier.span.to(mark),
            ..quantifier
        }
    }
}

fn factor_tokens(part: &PatternPart) -> Span {
    part.tokens
        .expect("a row-pattern factor consumes at least one token")
}

fn combine_row_patterns(
    op: RowPatternOp,
    mut left: RowPattern,
    right: RowPattern,
    loc: Span,
) -> RowPattern {
    if left.absorbs(op)
        && let RowPatternKind::Operation { inputs, .. } = &mut left.kind
    {
        inputs.push(right);
        left.span = Span::new(left.span.start, loc.end);
        return left;
    }
    if matches!(left.kind, RowPatternKind::Empty) && !left.parenthesized {
        left.span = Span::new(loc.start, loc.start);
    }
    RowPattern {
        kind: RowPatternKind::Operation {
            op,
            inputs: vec![left, right],
        },
        parenthesized: false,
        span: loc,
    }
}
