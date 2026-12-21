use super::Parser;
use crate::ast::visit::list_span;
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
        let order_by = self.parse_at(kw::ORDER, Self::parse_order_by_clause)?;
        let frame = self.parse_at([kw::ROWS, kw::RANGE], Self::parse_window_frame)?;
        if !self.at(TokenKind::RParen) {
            // The clauses that could still have come before `)`.
            let missing: &[&str] = if frame.is_some() {
                &[")"]
            } else if order_by.is_some() {
                &[")", "RANGE", "ROWS"]
            } else {
                &[")", "ORDER", "RANGE", "ROWS"]
            };
            return Err(self.expected_one_of(missing));
        }
        Ok(WindowSpecification {
            name,
            partition_by,
            order_by,
            frame,
            span: start.to(self.bump()),
        })
    }

    fn parse_window_frame(&mut self) -> Result<WindowFrame> {
        let start = self.span();
        let unit =
            self.expect_choice(&[(kw::ROWS, FrameUnit::Rows), (kw::RANGE, FrameUnit::Range)])?;
        let between = self.eat(kw::BETWEEN);
        Ok(WindowFrame {
            unit,
            start: self.parse_window_frame_bound()?,
            end: self.parse_if(between, |p| {
                p.expect(kw::AND)?;
                p.parse_window_frame_bound()
            })?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_window_frame_bound(&mut self) -> Result<WindowFrameExpr> {
        let start = self.span();
        let mut offset = None;
        let boundary = if self.eat(kw::CURRENT) {
            self.expect(kw::ROW)?;
            BoundaryType::CurrentRow
        } else if self.eat(kw::UNBOUNDED) {
            self.expect_choice(&[
                (kw::FOLLOWING, BoundaryType::UnboundedFollowing),
                (kw::PRECEDING, BoundaryType::UnboundedPreceding),
            ])?
        } else {
            offset = Some(self.parse_expr(0)?);
            self.expect_choice(&[
                (kw::FOLLOWING, BoundaryType::OffsetFollowing),
                (kw::PRECEDING, BoundaryType::OffsetPreceding),
            ])?
        };
        Ok(WindowFrameExpr {
            boundary,
            offset,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_window_clause(&mut self, trailing_comma: bool) -> Result<WindowClause> {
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
            span: start.to(list_span(&definitions)).to_opt(comma),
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
