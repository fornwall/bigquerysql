use crate::ast::{
    EdgeOrientation, GraphInsertEdgePattern, GraphInsertElementPattern,
    GraphInsertElementPatternFiller, GraphInsertNodePattern, GraphInsertPathPattern,
};
use crate::error::{Result, Span};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::list_span;

impl Parser<'_> {
    pub(in crate::parser) fn parse_graph_insert_path_pattern(
        &mut self,
    ) -> Result<GraphInsertPathPattern> {
        let mut elements = vec![GraphInsertElementPattern::Node(
            self.parse_graph_insert_node_pattern()?,
        )];
        while matches!(self.kind(), TokenKind::Minus | TokenKind::Lt) {
            elements.push(GraphInsertElementPattern::Edge(
                self.parse_graph_insert_edge_pattern()?,
            ));
            elements.push(GraphInsertElementPattern::Node(
                self.parse_graph_insert_node_pattern()?,
            ));
        }
        let span = list_span(&elements, GraphInsertElementPattern::span);
        Ok(GraphInsertPathPattern { elements, span })
    }

    fn parse_graph_insert_node_pattern(&mut self) -> Result<GraphInsertNodePattern> {
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let filler = self.parse_graph_insert_element_pattern_filler(lparen)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(GraphInsertNodePattern {
            filler,
            span: lparen.to(rparen),
        })
    }

    fn parse_graph_insert_edge_pattern(&mut self) -> Result<GraphInsertEdgePattern> {
        let left = if self.at_token(&TokenKind::Lt) {
            Some(self.bump())
        } else {
            None
        };
        let minus = self.expect_token(&TokenKind::Minus)?;
        let start = left.unwrap_or(minus);
        let lbracket = self.expect_token(&TokenKind::LBracket)?;
        let filler = self.parse_graph_insert_element_pattern_filler(lbracket)?;
        self.expect_token(&TokenKind::RBracket)?;
        let (orientation, end) = if left.is_some() {
            (EdgeOrientation::Left, self.expect_token(&TokenKind::Minus)?)
        } else if self.at_token(&TokenKind::Arrow) {
            (EdgeOrientation::Right, self.bump())
        } else {
            return Err(self.expected_one_of(&[Expectation::Token("->")]));
        };
        Ok(GraphInsertEdgePattern {
            filler,
            orientation,
            span: start.to(end),
        })
    }

    fn parse_graph_insert_element_pattern_filler(
        &mut self,
        opener: Span,
    ) -> Result<GraphInsertElementPatternFiller> {
        let (name, label, properties) = self.parse_graph_element_filler_prefix()?;
        let start = name
            .as_ref()
            .map(|n| n.span)
            .or_else(|| label.as_ref().map(|l| l.span))
            .or_else(|| properties.as_ref().map(|p| p.span));
        let span = self.filler_span(start, opener);
        Ok(GraphInsertElementPatternFiller {
            name,
            label,
            properties,
            span,
        })
    }
}
