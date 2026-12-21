use crate::ast::{
    GraphElementLabel, GraphLabelExpr, GraphLabelFilter, GraphLabelOp, GraphLabelOperation,
};
use crate::error::Result;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(super) fn parse_graph_label_filter(&mut self) -> Result<GraphLabelFilter> {
        let start = self.bump();
        Ok(GraphLabelFilter {
            expr: self.parse_graph_label_expr(0)?,
            span: start.to(self.prev_span()),
        })
    }

    pub(in crate::parser) fn parse_graph_label_expr(
        &mut self,
        min_binding_power: u8,
    ) -> Result<GraphLabelExpr> {
        let start = self.span();
        let mut left = self.parse_graph_label_primary()?;
        loop {
            let (op, binding_power) = match self.kind() {
                TokenKind::Pipe => (GraphLabelOp::Or, 1),
                TokenKind::Amp => (GraphLabelOp::And, 3),
                _ => break,
            };
            if binding_power < min_binding_power {
                break;
            }
            self.bump();
            let right = self.parse_graph_label_expr(binding_power + 1)?;
            let span = start.to(self.prev_span());
            match &mut left {
                GraphLabelExpr::Operation(same) if same.op == op && !same.parenthesized => {
                    same.operands.push(right);
                    same.span = span;
                }
                _ => {
                    left = GraphLabelExpr::Operation(Box::new(GraphLabelOperation {
                        op,
                        operands: vec![left, right],
                        parenthesized: false,
                        span,
                    }));
                }
            }
        }
        Ok(left)
    }

    fn parse_graph_label_primary(&mut self) -> Result<GraphLabelExpr> {
        let start = self.span();
        if self.eat(TokenKind::Percent) {
            return Ok(GraphLabelExpr::Wildcard { span: start });
        }
        if self.eat(TokenKind::Excl) {
            let operand = self.recurse(Self::parse_graph_label_primary)?;
            return Ok(GraphLabelExpr::Operation(Box::new(GraphLabelOperation {
                op: GraphLabelOp::Not,
                operands: vec![operand],
                parenthesized: false,
                span: start.to(self.prev_span()),
            })));
        }
        if self.eat(TokenKind::LParen) {
            let mut inner = self.recurse(|p| p.parse_graph_label_expr(0))?;
            if !self.eat(TokenKind::RParen) {
                return Err(self.expected_one_of(&["&", ")", "|"]));
            }
            if let GraphLabelExpr::Operation(operation) = &mut inner {
                operation.parenthesized = true;
            }
            return Ok(inner);
        }
        let name = self.parse_identifier()?;
        Ok(GraphLabelExpr::Label(GraphElementLabel {
            span: name.span,
            name,
        }))
    }
}
