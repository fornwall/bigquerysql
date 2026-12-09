use crate::ast::{
    GqlDelete, GqlDeleteItem, GqlRemove, GqlRemoveItem, GqlRemoveLabelItem, GqlRemovePropertyItem,
    GqlSet, GqlSetAllPropertiesItem, GqlSetItem, GqlSetLabelItem, GqlSetPropertyItem, Identifier,
};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::list::list_span;

impl Parser<'_> {
    pub(super) fn parse_graph_set_operator(&mut self) -> Result<GqlSet> {
        let start = self.bump();
        let items = self.comma_separated(Self::parse_graph_set_item)?;
        let end = list_span(&items, GqlSetItem::span);
        Ok(GqlSet {
            items,
            span: start.to(end),
        })
    }

    fn parse_graph_set_item(&mut self) -> Result<GqlSetItem> {
        if self.at_graph_label_item() {
            let (element_variable, label_name) = self.parse_graph_label_item()?;
            return Ok(GqlSetItem::Label(GqlSetLabelItem {
                span: element_variable.span.to(label_name.span),
                element_variable,
                label_name,
            }));
        }
        if self.at_identifier()
            && self.peek_token(1, &TokenKind::Eq)
            && self.peek_token(2, &TokenKind::LBrace)
        {
            let element_variable = self.parse_identifier()?;
            self.bump();
            let (property_specification, end) = if self.peek_token(1, &TokenKind::RBrace) {
                self.bump();
                (None, self.bump())
            } else {
                let specification = self.parse_graph_property_specification()?;
                let end = specification.span;
                (Some(specification), end)
            };
            return Ok(GqlSetItem::AllProperties(GqlSetAllPropertiesItem {
                span: element_variable.span.to(end),
                element_variable,
                property_specification,
            }));
        }
        let property_path = self.parse_path_expression()?;
        if !self.at_token(&TokenKind::Eq) {
            return Err(self.expected_one_of(&[Expectation::Token("."), Expectation::Token("=")]));
        }
        self.bump();
        let value = self.parse_expr(0)?;
        Ok(GqlSetItem::Property(GqlSetPropertyItem {
            span: property_path.span.to(value.span()),
            property_path,
            value,
        }))
    }

    pub(super) fn parse_graph_remove_operator(&mut self) -> Result<GqlRemove> {
        let start = self.bump();
        let items = self.comma_separated(|p| {
            if p.at_graph_label_item() {
                let (element_variable, label_name) = p.parse_graph_label_item()?;
                return Ok(GqlRemoveItem::Label(GqlRemoveLabelItem {
                    span: element_variable.span.to(label_name.span),
                    element_variable,
                    label_name,
                }));
            }
            let property_path = p.parse_path_expression()?;
            Ok(GqlRemoveItem::Property(GqlRemovePropertyItem {
                span: property_path.span,
                property_path,
            }))
        })?;
        let end = list_span(&items, GqlRemoveItem::span);
        Ok(GqlRemove {
            items,
            span: start.to(end),
        })
    }

    pub(super) fn parse_graph_delete_operator(&mut self) -> Result<GqlDelete> {
        let start = self.span();
        let is_detach_mode = self.at_keyword(kw!("detach"));
        if is_detach_mode || self.at_keyword(kw!("nodetach")) {
            self.bump();
            if !self.at_keyword(kw!("delete")) {
                return Err(self.expected_kw("delete"));
            }
        }
        self.bump();
        let delete_item_list = self.comma_separated(|p| {
            let element_variable = p.parse_identifier()?;
            Ok(GqlDeleteItem {
                span: element_variable.span,
                element_variable,
            })
        })?;
        let end = list_span(&delete_item_list, |item| item.span);
        Ok(GqlDelete {
            delete_item_list,
            is_detach_mode,
            span: start.to(end),
        })
    }

    /// `element IS label` or `element:label`, which only a label item of `SET` or `REMOVE` starts.
    fn at_graph_label_item(&self) -> bool {
        self.at_identifier()
            && (self.peek_keyword(1, kw!("is")) || self.peek_token(1, &TokenKind::Colon))
    }

    fn parse_graph_label_item(&mut self) -> Result<(Identifier, Identifier)> {
        let element_variable = self.parse_identifier()?;
        self.bump();
        let label_name = self.parse_identifier()?;
        Ok((element_variable, label_name))
    }
}
