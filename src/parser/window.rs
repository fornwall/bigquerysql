use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_over_clause(&mut self) -> Result<WindowSpecification> {
        self.expect(kw::OVER)?;
        self.parse_window_specification()
    }

    fn parse_window_specification(&mut self) -> Result<WindowSpecification> {
        if !self.at(TokenKind::LParen) {
            let name = self.parse_identifier()?;
            return Ok(WindowSpecification {
                span: name.span,
                name: Some(name),
                partition_by: None,
                order_by: None,
                frame: None,
            });
        }
        let start = self.bump();

        let name = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        let partition_by = self.parse_optional_partition_by()?;
        let order_by = self.parse_at_keyword(kw::ORDER, Self::parse_order_by_clause)?;
        let frame = self.parse_if(
            self.at(kw::ROWS) || self.at(kw::RANGE),
            Self::parse_window_frame,
        )?;
        if !self.at(TokenKind::RParen) {
            return Err(self.expected_one_of(remaining_window_clauses(
                order_by.is_some(),
                frame.is_some(),
            )));
        }
        let end = self.bump();
        Ok(WindowSpecification {
            name,
            partition_by,
            order_by,
            frame,
            span: start.to(end),
        })
    }

    fn parse_window_frame(&mut self) -> Result<WindowFrame> {
        let unit = if self.at(kw::ROWS) {
            FrameUnit::Rows
        } else {
            FrameUnit::Range
        };
        let start = self.bump();

        let between = self.eat(kw::BETWEEN);
        let start_bound = self.parse_window_frame_bound()?;
        let end_bound = if between {
            self.expect(kw::AND)?;
            Some(self.parse_window_frame_bound()?)
        } else {
            None
        };
        let end = end_bound.as_ref().unwrap_or(&start_bound).span;
        Ok(WindowFrame {
            unit,
            start: start_bound,
            end: end_bound,
            span: start.to(end),
        })
    }

    fn parse_window_frame_bound(&mut self) -> Result<WindowFrameExpr> {
        if let Some(start) = self.eat_span(kw::CURRENT) {
            let end = self.expect(kw::ROW)?;
            return Ok(WindowFrameExpr {
                boundary: BoundaryType::CurrentRow,
                offset: None,
                span: start.to(end),
            });
        }
        let (start, offset, preceding, following) = match self.eat_span(kw::UNBOUNDED) {
            Some(start) => (
                start,
                None,
                BoundaryType::UnboundedPreceding,
                BoundaryType::UnboundedFollowing,
            ),
            None => {
                let offset = self.parse_expr(0)?;
                (
                    offset.span_with_parentheses(),
                    Some(offset),
                    BoundaryType::OffsetPreceding,
                    BoundaryType::OffsetFollowing,
                )
            }
        };
        let boundary = if self.at(kw::PRECEDING) {
            preceding
        } else if self.at(kw::FOLLOWING) {
            following
        } else {
            return Err(self.expected_one_of(&["FOLLOWING", "PRECEDING"]));
        };
        let end = self.bump();
        Ok(WindowFrameExpr {
            boundary,
            offset,
            span: start.to(end),
        })
    }

    pub(super) fn parse_window_clause_of(&mut self, trailing_comma: bool) -> Result<WindowClause> {
        let start = self.expect(kw::WINDOW)?;
        let (definitions, comma) = if trailing_comma {
            self.comma_separated_with_trailing_comma(
                Self::parse_window_definition,
                Self::at_identifier,
            )?
        } else {
            (self.comma_separated(Self::parse_window_definition)?, None)
        };
        Ok(WindowClause {
            span: start.to(list_span(&definitions, |d| d.span)).to_opt(comma),
            definitions,
        })
    }

    fn parse_window_definition(&mut self) -> Result<WindowDefinition> {
        let name = self.parse_identifier()?;
        self.expect(kw::AS)?;
        let window = self.parse_window_specification()?;
        Ok(WindowDefinition {
            span: name.span.to(window.span),
            name,
            window,
        })
    }
}

fn remaining_window_clauses(has_order_by: bool, has_frame: bool) -> &'static [&'static str] {
    match (has_order_by, has_frame) {
        (_, true) => &[")"],
        (true, false) => &[")", "RANGE", "ROWS"],
        (false, false) => &[")", "ORDER", "RANGE", "ROWS"],
    }
}
