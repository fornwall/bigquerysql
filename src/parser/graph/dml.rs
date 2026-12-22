use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    /// Parses `INSERT`, `SET`, `REMOVE` or `[DETACH | NODETACH] DELETE`.
    pub(super) fn parse_graph_dml_operator(&mut self) -> Result<GqlDml> {
        let start = self.span();
        let mut values = Vec::new();
        let verb = if self.eat(kw::INSERT) {
            self.comma_separated(|p| p.parse_graph_insert_path(&mut values))?;
            "INSERT"
        } else if self.eat(kw::SET) {
            self.comma_separated(|p| p.parse_graph_set_item(&mut values))?;
            "SET"
        } else if self.eat(kw::REMOVE) {
            self.comma_separated(|p| {
                if !p.eat_graph_label_item()? {
                    p.parse_path_expression()?;
                }
                Ok(())
            })?;
            "REMOVE"
        } else {
            if !self.eat(kw::DETACH) {
                self.eat(kw::NODETACH);
            }
            self.expect(kw::DELETE)?;
            self.comma_separated(Self::parse_identifier)?;
            "DELETE"
        };
        Ok(GqlDml {
            verb,
            values,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_insert_path(&mut self, values: &mut Vec<Expr>) -> Result<()> {
        self.parenthesized(|p| p.parse_graph_insert_element(values))?;
        while self.at([TokenKind::Minus, TokenKind::Lt]) {
            let points_left = self.eat(TokenKind::Lt);
            self.expect(TokenKind::Minus)?;
            self.expect(TokenKind::LBracket)?;
            self.parse_graph_insert_element(values)?;
            self.expect(TokenKind::RBracket)?;
            self.expect(if points_left {
                TokenKind::Minus
            } else {
                TokenKind::Arrow
            })?;
            self.parenthesized(|p| p.parse_graph_insert_element(values))?;
        }
        Ok(())
    }

    fn parse_graph_insert_element(&mut self, values: &mut Vec<Expr>) -> Result<()> {
        let (_, _, properties) = self.parse_graph_element_name_label_and_properties()?;
        values.extend(properties.into_iter().flat_map(property_values));
        Ok(())
    }

    fn parse_graph_set_item(&mut self, values: &mut Vec<Expr>) -> Result<()> {
        if self.eat_graph_label_item()? {
            return Ok(());
        }
        let sets_all_properties = self.at_identifier()
            && self.at_nth(1, TokenKind::Eq)
            && self.at_nth(2, TokenKind::LBrace);
        self.parse_path_expression()?;
        self.expect_after_path(TokenKind::Eq)?;
        if !sets_all_properties {
            values.push(self.parse_expr(0)?);
        } else if self
            .eat_pair(TokenKind::LBrace, TokenKind::RBrace)
            .is_none()
        {
            values.extend(property_values(self.parse_graph_property_specification()?));
        }
        Ok(())
    }

    /// Parses `element IS label` or `element:label`, if one is at the cursor.
    fn eat_graph_label_item(&mut self) -> Result<bool> {
        let is_label =
            self.at_identifier() && (self.at_nth(1, kw::IS) || self.at_nth(1, TokenKind::Colon));
        if is_label {
            self.parse_identifier()?;
            self.bump();
            self.parse_identifier()?;
        }
        Ok(is_label)
    }
}

fn property_values(properties: GraphPropertySpecification) -> impl Iterator<Item = Expr> {
    let properties = properties.properties.into_iter();
    properties.map(|property| property.value)
}
