use crate::ast::{
    GraphElementLabel, GraphLabelExpr, GraphLabelFilter, GraphLabelOp, GraphLabelOperation,
};
use crate::error::{Result, Span};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_graph_label_filter(&mut self) -> Result<GraphLabelFilter> {
        let start = self.bump();
        let (expr, tokens) = self.parse_graph_label_expr(0)?;
        Ok(GraphLabelFilter {
            span: start.to(tokens),
            expr,
        })
    }

    pub(in crate::parser) fn parse_graph_label_expr(
        &mut self,
        min_bp: u8,
    ) -> Result<(GraphLabelExpr, Span)> {
        const OR_BP: u8 = 1;
        const AND_BP: u8 = 3;

        let (mut lhs, mut tokens) = self.parse_graph_label_primary()?;
        loop {
            let (op, bp) = match self.kind() {
                TokenKind::Pipe => (GraphLabelOp::Or, OR_BP),
                TokenKind::Amp => (GraphLabelOp::And, AND_BP),
                _ => break,
            };
            if bp < min_bp {
                break;
            }
            self.bump();
            let (rhs, rhs_tokens) = self.parse_graph_label_expr(bp + 1)?;
            tokens = tokens.to(rhs_tokens);
            lhs = match lhs {
                GraphLabelExpr::Operation(mut existing)
                    if existing.op == op && !existing.parenthesized =>
                {
                    existing.operands.push(rhs);
                    existing.span = existing.span.to(rhs_tokens);
                    GraphLabelExpr::Operation(existing)
                }
                other => GraphLabelExpr::Operation(Box::new(GraphLabelOperation {
                    op,
                    operands: vec![other, rhs],
                    parenthesized: false,
                    span: tokens,
                })),
            };
        }
        Ok((lhs, tokens))
    }

    fn parse_graph_label_primary(&mut self) -> Result<(GraphLabelExpr, Span)> {
        match self.kind() {
            TokenKind::Percent => {
                let span = self.bump();
                Ok((GraphLabelExpr::Wildcard { span }, span))
            }
            TokenKind::Excl => {
                let start = self.bump();
                let (operand, operand_tokens) = self.recurse(Self::parse_graph_label_primary)?;
                let tokens = start.to(operand_tokens);
                Ok((
                    GraphLabelExpr::Operation(Box::new(GraphLabelOperation {
                        op: GraphLabelOp::Not,
                        span: tokens,
                        operands: vec![operand],
                        parenthesized: false,
                    })),
                    tokens,
                ))
            }
            TokenKind::LParen => {
                let lparen = self.bump();
                let (mut inner, _) = self.recurse(|p| p.parse_graph_label_expr(0))?;
                if !self.at_rparen() {
                    return Err(self.expected_one_of(&[
                        Expectation::Token("&"),
                        Expectation::Token(")"),
                        Expectation::Token("|"),
                    ]));
                }
                let rparen = self.bump();
                if let GraphLabelExpr::Operation(op) = &mut inner {
                    op.parenthesized = true;
                }
                Ok((inner, lparen.to(rparen)))
            }
            _ => {
                let name = self.parse_identifier()?;
                let span = name.span;
                Ok((
                    GraphLabelExpr::Label(GraphElementLabel { name, span }),
                    span,
                ))
            }
        }
    }
}
