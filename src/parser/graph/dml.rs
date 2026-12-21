use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(super) fn parse_graph_insert_operator(&mut self) -> Result<GqlInsert> {
        let start = self.bump();
        Ok(GqlInsert {
            patterns: self.comma_separated(Self::parse_graph_insert_path_pattern)?,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_graph_set_operator(&mut self) -> Result<GqlSet> {
        let start = self.bump();
        Ok(GqlSet {
            items: self.comma_separated(Self::parse_graph_set_item)?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_set_item(&mut self) -> Result<GqlSetItem> {
        let start = self.span();
        if self.at_graph_label_item() {
            let (element_variable, label_name) = self.parse_graph_label_item()?;
            return Ok(GqlSetItem::Label(GqlSetLabelItem {
                element_variable,
                label_name,
                span: start.to(self.prev_span()),
            }));
        }
        if self.at_identifier()
            && self.at_nth(1, TokenKind::Eq)
            && self.at_nth(2, TokenKind::LBrace)
        {
            let element_variable = self.parse_identifier()?;
            self.bump();
            let is_empty = self
                .eat_pair(TokenKind::LBrace, TokenKind::RBrace)
                .is_some();
            return Ok(GqlSetItem::AllProperties(GqlSetAllPropertiesItem {
                element_variable,
                property_specification: self
                    .parse_if(!is_empty, Self::parse_graph_property_specification)?,
                span: start.to(self.prev_span()),
            }));
        }
        Ok(GqlSetItem::Property(GqlSetPropertyItem {
            property_path: self.parse_path_expression()?,
            value: {
                self.expect_after_path(TokenKind::Eq)?;
                self.parse_expr(0)?
            },
            span: start.to(self.prev_span()),
        }))
    }

    pub(super) fn parse_graph_remove_operator(&mut self) -> Result<GqlRemove> {
        let start = self.bump();
        Ok(GqlRemove {
            items: self.comma_separated(Self::parse_graph_remove_item)?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_remove_item(&mut self) -> Result<GqlRemoveItem> {
        let start = self.span();
        if self.at_graph_label_item() {
            let (element_variable, label_name) = self.parse_graph_label_item()?;
            return Ok(GqlRemoveItem::Label(GqlRemoveLabelItem {
                element_variable,
                label_name,
                span: start.to(self.prev_span()),
            }));
        }
        Ok(GqlRemoveItem::Property(GqlRemovePropertyItem {
            property_path: self.parse_path_expression()?,
            span: start.to(self.prev_span()),
        }))
    }

    pub(super) fn parse_graph_delete_operator(&mut self) -> Result<GqlDelete> {
        let start = self.span();
        let is_detach_mode = self.eat(kw::DETACH);
        if !is_detach_mode {
            self.eat(kw::NODETACH);
        }
        self.expect(kw::DELETE)?;
        Ok(GqlDelete {
            delete_item_list: self.comma_separated(|p| {
                let element_variable = p.parse_identifier()?;
                Ok(GqlDeleteItem {
                    span: element_variable.span,
                    element_variable,
                })
            })?,
            is_detach_mode,
            span: start.to(self.prev_span()),
        })
    }

    /// Whether the item at the cursor is `element IS label` or `element:label`.
    fn at_graph_label_item(&self) -> bool {
        self.at_identifier() && (self.at_nth(1, kw::IS) || self.at_nth(1, TokenKind::Colon))
    }

    fn parse_graph_label_item(&mut self) -> Result<(Identifier, Identifier)> {
        let element_variable = self.parse_identifier()?;
        self.bump();
        Ok((element_variable, self.parse_identifier()?))
    }
}
