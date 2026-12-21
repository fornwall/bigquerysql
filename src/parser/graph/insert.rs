use crate::ast::*;
use crate::error::Result;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(super) fn parse_graph_insert_path_pattern(&mut self) -> Result<GraphInsertPathPattern> {
        let start = self.span();
        let mut elements = vec![self.parse_graph_insert_node_pattern()?];
        while self.at([TokenKind::Minus, TokenKind::Lt]) {
            elements.push(self.parse_graph_insert_edge_pattern()?);
            elements.push(self.parse_graph_insert_node_pattern()?);
        }
        Ok(GraphInsertPathPattern {
            elements,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_insert_node_pattern(&mut self) -> Result<GraphInsertElementPattern> {
        let (filler, span) = self.parenthesized(Self::parse_graph_insert_filler)?;
        Ok(GraphInsertElementPattern::Node(GraphInsertNodePattern {
            filler,
            span,
        }))
    }

    fn parse_graph_insert_edge_pattern(&mut self) -> Result<GraphInsertElementPattern> {
        let start = self.span();
        let points_left = self.eat(TokenKind::Lt);
        self.expect(TokenKind::Minus)?;
        self.expect(TokenKind::LBracket)?;
        let filler = self.parse_graph_insert_filler()?;
        self.expect(TokenKind::RBracket)?;
        let orientation = if points_left {
            self.expect(TokenKind::Minus)?;
            EdgeOrientation::Left
        } else {
            self.expect(TokenKind::Arrow)?;
            EdgeOrientation::Right
        };
        Ok(GraphInsertElementPattern::Edge(GraphInsertEdgePattern {
            filler,
            orientation,
            span: start.to(self.prev_span()),
        }))
    }

    fn parse_graph_insert_filler(&mut self) -> Result<GraphInsertElementPatternFiller> {
        let start = self.span();
        let (name, label, properties) = self.parse_graph_element_name_label_and_properties()?;
        Ok(GraphInsertElementPatternFiller {
            name,
            label,
            properties,
            span: self.span_since(start),
        })
    }
}
