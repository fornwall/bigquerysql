use crate::ast::{
    EdgeOrientation, GraphEdgePattern, GraphElementPatternFiller, GraphLabelFilter,
    GraphNodePattern, GraphPropertyNameAndValue, GraphPropertySpecification, Hint, Identifier,
};
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;

struct Adjacency {
    left: Span,
    right_start: usize,
    left_image: &'static str,
    right_image: &'static str,
}

const PATH_RESERVED: &[KeywordId] = &[
    kw!("acyclic"),
    kw!("path"),
    kw!("paths"),
    kw!("simple"),
    kw!("trail"),
    kw!("walk"),
];

impl Parser<'_> {
    pub(super) fn parse_graph_node_pattern(
        &mut self,
        lparen: Span,
        hint: Option<Hint>,
    ) -> Result<GraphNodePattern> {
        let filler = self.parse_graph_element_pattern_filler(lparen, hint)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(GraphNodePattern {
            filler,
            span: lparen.to(rparen),
        })
    }

    pub(super) fn parse_graph_edge_pattern(&mut self) -> Result<GraphEdgePattern> {
        if self.at_token(&TokenKind::Arrow) {
            return Ok(GraphEdgePattern {
                lhs_hint: None,
                rhs_hint: None,
                filler: None,
                orientation: EdgeOrientation::Right,
                span: self.bump(),
            });
        }
        let mut pairs: [Option<Adjacency>; 3] = [None, None, None];
        let left = if self.at_token(&TokenKind::Lt) {
            let lt = self.bump();
            pairs[0] = Some(self.adjacency(lt, "<", "-"));
            Some(lt)
        } else {
            None
        };
        let minus = self.expect_token(&TokenKind::Minus)?;
        let start = left.unwrap_or(minus);
        if !self.at_token(&TokenKind::LBracket) {
            self.check_adjacency(&pairs)?;
            return Ok(GraphEdgePattern {
                lhs_hint: None,
                rhs_hint: None,
                filler: None,
                orientation: if left.is_some() {
                    EdgeOrientation::Left
                } else {
                    EdgeOrientation::Any
                },
                span: start.to(minus),
            });
        }
        pairs[1] = Some(self.adjacency(minus, "-", "["));
        let lbracket = self.bump();
        let hint = self.parse_optional_hint()?;
        let filler = self.parse_graph_element_pattern_filler(lbracket, hint)?;
        let rbracket = self.expect_token(&TokenKind::RBracket)?;
        let (orientation, end) = match (left.is_some(), self.kind()) {
            (true, TokenKind::Minus) => {
                pairs[2] = Some(self.adjacency(rbracket, "]", "-"));
                (EdgeOrientation::Left, self.bump())
            }
            (true, _) => return Err(self.expected_one_of(&[Expectation::Token("-")])),
            (false, TokenKind::Minus) => {
                pairs[2] = Some(self.adjacency(rbracket, "]", "-"));
                (EdgeOrientation::Any, self.bump())
            }
            (false, TokenKind::Arrow) => {
                pairs[2] = Some(self.adjacency(rbracket, "]", "->"));
                (EdgeOrientation::Right, self.bump())
            }
            (false, _) => {
                return Err(
                    self.expected_one_of(&[Expectation::Token("-"), Expectation::Token("->")])
                );
            }
        };
        self.check_adjacency(&pairs)?;
        Ok(GraphEdgePattern {
            lhs_hint: None,
            rhs_hint: None,
            filler: Some(filler),
            orientation,
            span: start.to(end),
        })
    }

    fn adjacency(
        &self,
        left: Span,
        left_image: &'static str,
        right_image: &'static str,
    ) -> Adjacency {
        Adjacency {
            left,
            right_start: self.span().start,
            left_image,
            right_image,
        }
    }

    fn check_adjacency(&self, pairs: &[Option<Adjacency>]) -> Result<()> {
        for pair in pairs.iter().flatten() {
            if pair.right_start != pair.left.end {
                return Err(self.error(
                    pair.left,
                    format!(
                        "Unexpected whitespace between \"{}\" and \"{}\"",
                        pair.left_image, pair.right_image
                    ),
                ));
            }
        }
        Ok(())
    }

    fn parse_graph_element_pattern_filler(
        &mut self,
        opener: Span,
        hint: Option<Hint>,
    ) -> Result<GraphElementPatternFiller> {
        let (name, label, properties) = self.parse_graph_element_filler_prefix()?;
        let where_clause = self.parse_at_reserved(kw!("where"), Self::parse_where_clause)?;
        let cost_start = self.span();
        let is_costed = self.eat_unreserved(kw!("cost"));
        let cost = self.parse_if(is_costed, |p| p.parse_expr(0))?;
        if let Some(w) = where_clause.as_ref()
            && properties.is_some()
        {
            return Err(self.error_unprefixed(
                w.span,
                "WHERE clause cannot be used together with property specification",
            ));
        }
        let start = hint
            .as_ref()
            .map(|h| h.span)
            .or_else(|| name.as_ref().map(|n| n.span))
            .or_else(|| label.as_ref().map(|l| l.span))
            .or_else(|| properties.as_ref().map(|p| p.span))
            .or_else(|| where_clause.as_ref().map(|w| w.span))
            .or_else(|| cost.as_ref().map(|_| cost_start));
        let span = self.filler_span(start, opener);
        Ok(GraphElementPatternFiller {
            name,
            label,
            properties,
            where_clause: where_clause.map(Box::new),
            hint: hint.map(Box::new),
            cost: cost.map(Box::new),
            span,
        })
    }

    pub(super) fn parse_graph_element_filler_prefix(
        &mut self,
    ) -> Result<(
        Option<Identifier>,
        Option<GraphLabelFilter>,
        Option<GraphPropertySpecification>,
    )> {
        let name = self.parse_if(self.at_graph_identifier(), Self::parse_identifier)?;
        let label = self.parse_if(
            self.at_reserved(kw!("is")) || self.at_token(&TokenKind::Colon),
            Self::parse_graph_label_filter,
        )?;
        let properties = self.parse_if(
            self.at_token(&TokenKind::LBrace),
            Self::parse_graph_property_specification,
        )?;
        Ok((name, label, properties))
    }

    pub(super) fn filler_span(&self, start: Option<Span>, opener: Span) -> Span {
        match start {
            Some(start) => start.to(self.prev_span()),
            None => Span {
                start: opener.end,
                end: opener.end,
            },
        }
    }

    pub(super) fn at_graph_identifier(&self) -> bool {
        self.at_identifier() && !PATH_RESERVED.iter().any(|&word| self.at_unreserved(word))
    }

    fn parse_graph_property_specification(&mut self) -> Result<GraphPropertySpecification> {
        let start = self.expect_token(&TokenKind::LBrace)?;
        let properties = self.comma_separated(|p| {
            let name = p.parse_identifier()?;
            p.expect_token(&TokenKind::Colon)?;
            let value = p.parse_expr(0)?;
            Ok(GraphPropertyNameAndValue {
                span: name.span.to(value.span()),
                name,
                value,
            })
        })?;
        let rbrace = self.expect_list_close(ListCloser::Brace)?;
        Ok(GraphPropertySpecification {
            properties,
            span: start.to(rbrace),
        })
    }
}
