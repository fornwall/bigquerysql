use super::Parser;
use super::select::aliased_select_column;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

/// A pattern and the tokens it was parsed from, if any. The span of a parenthesized pattern
/// leaves out the parentheses, which that of an operation on it includes.
struct ParsedPattern {
    pattern: RowPattern,
    tokens: Option<Span>,
}

impl Parser<'_> {
    pub(super) fn parse_match_recognize_clause(&mut self) -> Result<MatchRecognizeClause> {
        let start = self.expect(kw::MATCH_RECOGNIZE)?;
        self.expect(TokenKind::LParen)?;
        let partition_by = self.parse_optional_partition_by()?;
        let order_by = self.parse_order_by_clause()?;
        self.expect(kw::MEASURES)?;
        let measures = self.comma_separated(Self::parse_measure)?;
        let after_match_skip = self.parse_at(kw::AFTER, Self::parse_after_match_skip)?;
        self.expect(kw::PATTERN)?;
        self.expect(TokenKind::LParen)?;
        let pattern = self.recurse(Self::parse_row_pattern)?.pattern;
        self.expect_row_pattern_close()?;
        self.expect(kw::DEFINE)?;
        let definitions = self.comma_separated(Self::parse_pattern_variable_definition)?;
        let options = self.parse_optional_options_list()?;
        self.expect(TokenKind::RParen)?;
        Ok(MatchRecognizeClause {
            options,
            partition_by,
            order_by,
            measures: measures.into(),
            after_match_skip,
            pattern,
            definitions: definitions.into(),
            alias: self.parse_optional_alias()?,
            span: start.to(self.prev_span()),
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

    /// Parses `AFTER MATCH SKIP {PAST LAST | TO NEXT} ROW`. The span leaves out the first three
    /// keywords.
    fn parse_after_match_skip(&mut self) -> Result<AfterMatchSkipClause> {
        self.expect_all(&[kw::AFTER, kw::MATCH, kw::SKIP])?;
        let start = self.span();
        let (target, which_row) = self.expect_choice(&[
            (kw::PAST, (AfterMatchSkipTarget::PastLastRow, kw::LAST)),
            (kw::TO, (AfterMatchSkipTarget::ToNextRow, kw::NEXT)),
        ])?;
        self.expect_all(&[which_row, kw::ROW])?;
        Ok(AfterMatchSkipClause {
            target,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_row_pattern(&mut self) -> Result<ParsedPattern> {
        let mut left = self.parse_row_pattern_concatenation()?;
        while self.at([TokenKind::Pipe, TokenKind::ConcatOp]) {
            let is_double = self.at(TokenKind::ConcatOp);
            let operator = self.bump();
            let right = self.parse_row_pattern_concatenation()?;
            let tokens = left
                .tokens
                .unwrap_or(operator)
                .to(right.tokens.unwrap_or(operator));
            let mut pattern = left.pattern;
            if is_double {
                let middle = Span::new(operator.start + 1, operator.start + 1);
                let empty = row_pattern(RowPatternKind::Empty, middle);
                pattern = combine_row_patterns(RowPatternOp::Alternate, pattern, empty, tokens);
            }
            left = ParsedPattern {
                pattern: combine_row_patterns(
                    RowPatternOp::Alternate,
                    pattern,
                    right.pattern,
                    tokens,
                ),
                tokens: Some(tokens),
            };
        }
        Ok(left)
    }

    /// Parses the factors up to a `|` or `)`, of which there may be none.
    fn parse_row_pattern_concatenation(&mut self) -> Result<ParsedPattern> {
        if !self.at_row_pattern_factor() {
            return Ok(ParsedPattern {
                pattern: row_pattern(RowPatternKind::Empty, self.empty_span_after_prev()),
                tokens: None,
            });
        }
        let start = self.span();
        let mut pattern = self.parse_row_pattern_factor()?;
        while self.at_row_pattern_factor() {
            let right = self.parse_row_pattern_factor()?;
            let tokens = start.to(self.prev_span());
            pattern = combine_row_patterns(RowPatternOp::Concat, pattern, right, tokens);
        }
        Ok(ParsedPattern {
            pattern,
            tokens: Some(start.to(self.prev_span())),
        })
    }

    fn at_row_pattern_factor(&self) -> bool {
        self.at_identifier() || self.at([TokenKind::LParen, TokenKind::Caret, TokenKind::Dollar])
    }

    fn parse_row_pattern_factor(&mut self) -> Result<RowPattern> {
        let start = self.span();
        if self.eat(TokenKind::Caret) {
            let kind = RowPatternKind::Anchor {
                anchor: RowPatternAnchor::Start,
            };
            return Ok(row_pattern(kind, start));
        }
        if self.eat(TokenKind::Dollar) {
            return Ok(row_pattern(
                RowPatternKind::Anchor {
                    anchor: RowPatternAnchor::End,
                },
                start,
            ));
        }
        let operand = if self.at_identifier() {
            row_pattern(RowPatternKind::Variable(self.parse_identifier()?), start)
        } else {
            self.expect(TokenKind::LParen)?;
            let mut inner = self.recurse(Self::parse_row_pattern)?.pattern;
            self.expect_row_pattern_close()?;
            inner.parenthesized = true;
            inner
        };
        let Some(quantifier) = self.parse_row_pattern_quantifier()? else {
            return Ok(operand);
        };
        let kind = RowPatternKind::Quantification {
            operand: Box::new(operand),
            quantifier: Box::new(quantifier),
        };
        Ok(row_pattern(kind, start.to(self.prev_span())))
    }

    fn expect_row_pattern_close(&mut self) -> Result<Span> {
        if !self.at(TokenKind::RParen) {
            return Err(self.expected_one_of(&[")", "|", "||"]));
        }
        Ok(self.bump())
    }

    fn parse_row_pattern_quantifier(&mut self) -> Result<Option<Quantifier>> {
        let start = self.span();
        let kind = match self.kind() {
            TokenKind::PositionalParameter => QuantifierKind::Symbol {
                symbol: QuantifierSymbol::QuestionMark,
            },
            TokenKind::Plus => QuantifierKind::Symbol {
                symbol: QuantifierSymbol::Plus,
            },
            TokenKind::Star => QuantifierKind::Symbol {
                symbol: QuantifierSymbol::Star,
            },
            TokenKind::LBrace => return self.parse_braced_quantifier().map(Some),
            _ => return Ok(None),
        };
        self.bump();
        Ok(Some(Quantifier {
            kind,
            is_reluctant: self.eat(TokenKind::PositionalParameter),
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_braced_quantifier(&mut self) -> Result<Quantifier> {
        let start = self.bump();
        let mut lower = self.parse_optional_quantifier_bound()?;
        if self.at(TokenKind::RBrace)
            && let Some(bound) = lower.take()
        {
            return Ok(Quantifier {
                kind: QuantifierKind::Fixed(bound),
                is_reluctant: false,
                span: start.to(self.bump()),
            });
        }
        self.expect(TokenKind::Comma)?;
        let upper = self.parse_optional_quantifier_bound()?;
        let span = start.to(self.expect(TokenKind::RBrace)?);
        Ok(Quantifier {
            kind: QuantifierKind::Bounded {
                lower: QuantifierBound { bound: lower, span },
                upper: QuantifierBound { bound: upper, span },
            },
            is_reluctant: self.eat(TokenKind::PositionalParameter),
            span: start.to(self.prev_span()),
        })
    }

    fn parse_optional_quantifier_bound(&mut self) -> Result<Option<Expr>> {
        self.parse_if(self.int_literal_or_parameter_at(0), Self::parse_atom)
    }
}

fn row_pattern(kind: RowPatternKind, span: Span) -> RowPattern {
    RowPattern {
        kind,
        parenthesized: false,
        span,
    }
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
