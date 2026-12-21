use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    /// Parses a node pattern from after its `(` at `lparen` and the `hint` after that.
    pub(super) fn parse_graph_node_pattern(
        &mut self,
        lparen: Span,
        hint: Option<Hint>,
    ) -> Result<GraphNodePattern> {
        let filler = self.parse_graph_element_pattern_filler(hint)?;
        let rparen = self.expect(TokenKind::RParen)?;
        Ok(GraphNodePattern {
            filler,
            span: lparen.to(rparen),
        })
    }

    pub(super) fn parse_graph_edge_pattern(&mut self) -> Result<GraphEdgePattern> {
        let start = self.span();
        let mut filler = None;
        // The first two tokens with whitespace between them, an error reported last.
        let mut gap = None;
        let mut points_right = self.eat(TokenKind::Arrow);
        let points_left = !points_right && self.eat(TokenKind::Lt);
        if !points_right {
            if points_left {
                gap = self.gap_before_cursor();
            }
            self.expect(TokenKind::Minus)?;
            if self.at(TokenKind::LBracket) {
                gap = gap.or_else(|| self.gap_before_cursor());
                self.bump();
                let hint = self.parse_optional_hint()?;
                filler = Some(self.parse_graph_element_pattern_filler(hint)?);
                self.expect(TokenKind::RBracket)?;
                gap = gap.or_else(|| self.gap_before_cursor());
                points_right = !points_left && self.at(TokenKind::Arrow);
                if points_left {
                    self.expect(TokenKind::Minus)?;
                } else {
                    self.expect([TokenKind::Minus, TokenKind::Arrow])?;
                }
            }
        }
        if let Some((left, right)) = gap {
            return Err(self.error(
                left,
                format!(
                    "Unexpected whitespace between \"{}\" and \"{}\"",
                    self.text(left),
                    self.text(right)
                ),
            ));
        }
        Ok(GraphEdgePattern {
            lhs_hint: None,
            rhs_hint: None,
            filler,
            orientation: if points_left {
                EdgeOrientation::Left
            } else if points_right {
                EdgeOrientation::Right
            } else {
                EdgeOrientation::Any
            },
            span: start.to(self.prev_span()),
        })
    }

    /// The previous token and the one at the cursor, if they are not adjacent.
    fn gap_before_cursor(&self) -> Option<(Span, Span)> {
        let (left, right) = (self.prev_span(), self.span());
        (left.end != right.start).then_some((left, right))
    }

    fn parse_graph_element_pattern_filler(
        &mut self,
        hint: Option<Hint>,
    ) -> Result<GraphElementPatternFiller> {
        let start = hint.as_ref().map_or_else(|| self.span(), |hint| hint.span);
        let (name, label, properties) = self.parse_graph_element_name_label_and_properties()?;
        let where_clause = self.parse_at(kw::WHERE, Self::parse_where_clause)?;
        let cost = self.parse_after(kw::COST, |p| p.parse_expr(0))?;
        if let Some(where_clause) = &where_clause
            && properties.is_some()
        {
            return Err(self.error_unprefixed(
                where_clause.span,
                "WHERE clause cannot be used together with property specification",
            ));
        }
        Ok(GraphElementPatternFiller {
            name,
            label,
            properties,
            where_clause: where_clause.map(Box::new),
            hint: hint.map(Box::new),
            cost: cost.map(Box::new),
            span: self.span_since(start),
        })
    }

    pub(super) fn parse_graph_element_name_label_and_properties(
        &mut self,
    ) -> Result<(
        Option<Identifier>,
        Option<GraphLabelFilter>,
        Option<GraphPropertySpecification>,
    )> {
        let name = self.parse_if(self.at_graph_identifier(), Self::parse_identifier)?;
        let has_label = self.at(kw::IS) || self.at(TokenKind::Colon);
        Ok((
            name,
            self.parse_if(has_label, Self::parse_graph_label_filter)?,
            self.parse_at(TokenKind::LBrace, Self::parse_graph_property_specification)?,
        ))
    }

    /// The span of the tokens consumed since the cursor was at `start`, empty if there are none.
    pub(super) fn span_since(&self, start: Span) -> Span {
        if start.start < self.prev_span().end {
            start.to(self.prev_span())
        } else {
            self.empty_span_after_prev()
        }
    }

    pub(super) fn at_graph_identifier(&self) -> bool {
        self.at_identifier()
            && !self.at([
                kw::ACYCLIC,
                kw::PATH,
                kw::PATHS,
                kw::SIMPLE,
                kw::TRAIL,
                kw::WALK,
            ])
    }

    pub(super) fn parse_graph_property_specification(
        &mut self,
    ) -> Result<GraphPropertySpecification> {
        let start = self.expect(TokenKind::LBrace)?;
        let properties = self.comma_separated(|p| {
            let start = p.span();
            Ok(GraphPropertyNameAndValue {
                name: p.parse_identifier()?,
                value: {
                    p.expect(TokenKind::Colon)?;
                    p.parse_expr(0)?
                },
                span: start.to(p.prev_span()),
            })
        })?;
        let end = self.expect_list_close(TokenKind::RBrace)?;
        Ok(GraphPropertySpecification {
            properties,
            span: start.to(end),
        })
    }
}
