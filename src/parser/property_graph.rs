use super::Parser;
use super::alias::alias_after_as;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;
use crate::parser::list::{ListCloser, list_span};

impl Parser<'_> {
    pub(super) fn parse_create_property_graph_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        self.bump();
        self.expect(kw::GRAPH)?;
        if self.at_graph_type_keyword() {
            self.bump();
            return self.parse_create_property_graph_type_tail(start, scope, is_or_replace);
        }
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        self.expect_graph_body_keyword(kw::TABLES)?;
        let node_tables = self.parse_graph_element_table_list()?;
        let edge_tables = self.parse_after_keyword(kw::EDGE, |p| {
            p.expect(kw::TABLES)?;
            p.parse_graph_element_table_list()
        })?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        Ok(CreatePropertyGraphStatement {
            name,
            node_tables,
            edge_tables,
            options,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn at_graph_type_keyword(&self) -> bool {
        if !self.at(kw::TYPE) {
            return false;
        }
        let ends_the_statement = |offset: usize| {
            matches!(
                self.peek_kind(offset),
                TokenKind::Eof | TokenKind::Semicolon
            )
        };
        let names_the_graph = match self.peek_kind(1) {
            TokenKind::Eof | TokenKind::Semicolon | TokenKind::Dot | TokenKind::LParen => true,
            TokenKind::Keyword(kw::ON) => true,
            _ => {
                ((self.at_nth(1, kw::CASCADE) || self.at_nth(1, kw::RESTRICT))
                    && ends_the_statement(2))
                    || (self.at_nth(1, kw::NODE) && self.at_nth(2, kw::TABLES))
            }
        };
        !names_the_graph
    }

    fn expect_graph_body_keyword(&mut self, list: Keyword) -> Result<()> {
        if !self.eat(kw::NODE) {
            return Err(self.expected_one_of(&[".", "NODE"]));
        }
        self.expect(list)?;
        Ok(())
    }

    fn parse_create_property_graph_type_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        self.expect_graph_body_keyword(kw::TYPES)?;
        let node_types = self.parse_graph_element_type_list()?;
        let edge_types = self.parse_after_keyword(kw::EDGE, |p| {
            p.expect(kw::TYPES)?;
            p.parse_graph_element_type_list()
        })?;
        let options = self.parse_optional_options_list()?;
        Ok(CreatePropertyGraphTypeStatement {
            name,
            node_types,
            edge_types,
            options,
            scope,
            is_or_replace,
            is_if_not_exists,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_graph_element_type_list(&mut self) -> Result<GraphElementTypeList> {
        let lparen = self.expect(TokenKind::LParen)?;
        let mut types = Vec::new();
        if !self.at(TokenKind::RParen) {
            types.push(self.parse_graph_element_type()?);
            while self.eat(TokenKind::Comma) {
                if self.at(TokenKind::RParen) {
                    break;
                }
                types.push(self.parse_graph_element_type()?);
            }
        }
        let rparen = self.expect_list_close(ListCloser::Paren)?;
        Ok(GraphElementTypeList {
            types,
            span: lparen.to(rparen),
        })
    }

    fn parse_graph_element_type(&mut self) -> Result<GraphElementType> {
        let name = self.parse_identifier()?;
        let source =
            self.parse_graph_node_type_reference(kw::FROM, GraphNodeReferenceKind::Source)?;
        let destination =
            self.parse_graph_node_type_reference(kw::TO, GraphNodeReferenceKind::Destination)?;
        let options = self.parse_optional_options_list()?;
        let properties =
            self.parse_at_keyword(kw::PROPERTIES, Self::parse_graph_property_declaration_list)?;
        Ok(GraphElementType {
            span: name.span.to(self.prev_span()),
            name,
            source,
            destination,
            properties,
            options,
        })
    }

    fn parse_graph_node_type_reference(
        &mut self,
        head: Keyword,
        kind: GraphNodeReferenceKind,
    ) -> Result<Option<GraphNodeTypeReference>> {
        let Some(start) = self.eat_span(head) else {
            return Ok(None);
        };
        let name = self.parse_identifier()?;
        Ok(Some(GraphNodeTypeReference {
            kind,
            span: start.to(name.span),
            name,
        }))
    }

    fn parse_graph_property_declaration_list(&mut self) -> Result<GraphPropertyDeclarationList> {
        let start = self.bump();
        let (declarations, parens) = self.comma_list_in_parens(|p| {
            let name = p.parse_identifier()?;
            let ty = p.parse_type()?;
            let options = p.parse_optional_options_list()?;
            Ok(GraphPropertyDeclaration {
                span: name.span.to(p.prev_span()),
                name,
                ty,
                options,
            })
        })?;
        Ok(GraphPropertyDeclarationList {
            declarations,
            span: start.to(parens),
        })
    }

    fn parse_graph_element_table_list(&mut self) -> Result<GraphElementTableList> {
        let lparen = self.expect(TokenKind::LParen)?;
        let mut tables = vec![self.parse_graph_element_table()?];
        while self.eat(TokenKind::Comma) {
            if !self.at_identifier() {
                if !self.at(TokenKind::RParen) {
                    return Err(self.unexpected());
                }
                break;
            }
            tables.push(self.parse_graph_element_table()?);
        }
        let rparen = self.expect_list_close(ListCloser::Paren)?;
        Ok(GraphElementTableList {
            tables,
            span: lparen.to(rparen),
        })
    }

    fn parse_graph_element_table(&mut self) -> Result<GraphElementTable> {
        let name = self.parse_path_expression()?;
        let alias = self.parse_optional_alias_with_required_as()?;
        let key = self.parse_after_keyword(kw::KEY, Self::parse_column_list)?;
        let source =
            self.parse_graph_node_table_reference(kw::SOURCE, GraphNodeReferenceKind::Source)?;
        let destination = self.parse_graph_node_table_reference(
            kw::DESTINATION,
            GraphNodeReferenceKind::Destination,
        )?;
        let options = self.parse_optional_options_list()?;
        let label_properties =
            self.parse_graph_label_and_properties_clause(GraphPropertiesKind::AllColumns {
                except: None,
            })?;
        let (dynamic_label, dynamic_properties) = self.parse_graph_dynamic_clauses()?;
        let mut inlined_edges = Vec::new();
        while self.at(kw::EDGE) {
            inlined_edges.push(self.parse_graph_inlined_edge_definition()?);
        }

        Ok(GraphElementTable {
            span: name.span.to(self.prev_span()),
            name,
            alias,
            key,
            source,
            destination,
            label_properties,
            dynamic_label,
            dynamic_properties,
            options,
            inlined_edges,
        })
    }

    fn parse_graph_node_table_reference(
        &mut self,
        head: Keyword,
        kind: GraphNodeReferenceKind,
    ) -> Result<Option<GraphNodeTableReference>> {
        let Some(start) = self.eat_span(head) else {
            return Ok(None);
        };
        self.expect(kw::KEY)?;
        let edge_columns = self.parse_column_list()?;
        self.expect(kw::REFERENCES)?;
        let table = self.parse_identifier()?;
        let node_columns = self.parse_if(self.at(TokenKind::LParen), Self::parse_column_list)?;
        Ok(Some(GraphNodeTableReference {
            kind,
            table,
            edge_columns,
            node_columns,
            span: start.to(self.prev_span()),
        }))
    }

    fn at_graph_properties_clause(&self) -> bool {
        self.at(kw::NO) || self.at(kw::PROPERTIES)
    }

    fn parse_graph_label_and_properties_clause(
        &mut self,
        implicit_kind: GraphPropertiesKind,
    ) -> Result<GraphElementLabelAndPropertiesList> {
        if self.at_graph_properties_clause() {
            let properties = self.parse_graph_properties_clause()?;
            let span = properties.span;
            return Ok(GraphElementLabelAndPropertiesList {
                items: vec![GraphElementLabelAndProperties {
                    label: None,
                    options: None,
                    properties,
                    span,
                }],
                span,
            });
        }
        if self.at(kw::DEFAULT) || self.at(kw::LABEL) {
            let mut items = vec![self.parse_graph_label_and_properties()?];
            while self.at(kw::DEFAULT) || self.at(kw::LABEL) {
                items.push(self.parse_graph_label_and_properties()?);
            }
            let span = list_span(&items, |item| item.span);
            return Ok(GraphElementLabelAndPropertiesList { items, span });
        }
        let span = self.empty_span_after_prev();
        Ok(GraphElementLabelAndPropertiesList {
            items: vec![GraphElementLabelAndProperties {
                label: None,
                options: None,
                properties: GraphProperties {
                    kind: implicit_kind,
                    span,
                },
                span,
            }],
            span,
        })
    }

    fn parse_graph_label_and_properties(&mut self) -> Result<GraphElementLabelAndProperties> {
        let start = self.span();
        let (label, options) = if self.eat(kw::DEFAULT) {
            self.expect(kw::LABEL)?;
            (None, self.parse_optional_options_list()?)
        } else {
            self.bump();
            (Some(self.parse_identifier()?), None)
        };
        let properties = if self.at_graph_properties_clause() {
            self.parse_graph_properties_clause()?
        } else {
            GraphProperties {
                kind: GraphPropertiesKind::AllColumns { except: None },
                span: self.empty_span_after_prev(),
            }
        };
        Ok(GraphElementLabelAndProperties {
            span: start.to(self.prev_span()),
            label,
            options,
            properties,
        })
    }

    fn parse_graph_properties_clause(&mut self) -> Result<GraphProperties> {
        if let Some(start) = self.eat_span(kw::NO) {
            let end = self.expect(kw::PROPERTIES)?;
            return Ok(GraphProperties {
                kind: GraphPropertiesKind::NoProperties,
                span: start.to(end),
            });
        }
        let start = self.bump();
        if self.at(TokenKind::LParen) {
            self.bump();
            let properties = self.comma_separated(Self::parse_graph_derived_property)?;
            let rparen = self.expect(TokenKind::RParen)?;
            let list = GraphDerivedPropertyList {
                span: list_span(&properties, |p| p.span),
                properties,
            };
            return Ok(GraphProperties {
                kind: GraphPropertiesKind::Derived(list),
                span: start.to(rparen),
            });
        }
        if self.eat(kw::ARE) {
            self.expect(kw::ALL)?;
        } else if !self.eat(kw::ALL) {
            return Err(self.expected_one_of(&["(", "ALL", "ARE"]));
        }
        self.expect(kw::COLUMNS)?;
        let except = if self.at_nth(1, TokenKind::LParen) {
            self.parse_after_keyword(kw::EXCEPT, Self::parse_column_list)?
        } else {
            None
        };
        Ok(GraphProperties {
            kind: GraphPropertiesKind::AllColumns { except },
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_derived_property(&mut self) -> Result<GraphDerivedProperty> {
        let expr = self.parse_expr(0)?;
        let alias = self.parse_optional_alias_with_required_as()?;
        let options = self.parse_optional_options_list()?;
        Ok(GraphDerivedProperty {
            span: expr.span_with_parentheses().to(self.prev_span()),
            expr,
            alias,
            options,
        })
    }

    fn parse_graph_dynamic_clauses(
        &mut self,
    ) -> Result<(Option<GraphDynamicLabel>, Option<GraphDynamicProperties>)> {
        let mut dynamic_label: Option<GraphDynamicLabel> = None;
        let mut dynamic_properties: Option<GraphDynamicProperties> = None;
        while self.at(kw::DYNAMIC) {
            let dynamic = self.bump();
            let is_label = if self.eat(kw::LABEL) {
                true
            } else if self.eat(kw::PROPERTIES) {
                false
            } else {
                return Err(self.expected_one_of(&["LABEL", "PROPERTIES"]));
            };
            if is_label && dynamic_label.is_some() {
                return Err(self.error_unprefixed(
                    dynamic,
                    "DYNAMIC LABEL cannot be used more than once in a single element table",
                ));
            }
            if !is_label && dynamic_properties.is_some() {
                return Err(self.error_unprefixed(
                    dynamic,
                    "DYNAMIC PROPERTIES cannot be used more than once in a single element table",
                ));
            }
            let (expr, _) = self.parse_expr_in_parens()?;
            let span = expr.span_with_parentheses();
            if is_label {
                dynamic_label = Some(GraphDynamicLabel { expr, span });
            } else {
                dynamic_properties = Some(GraphDynamicProperties { expr, span });
            }
        }
        Ok((dynamic_label, dynamic_properties))
    }

    fn parse_graph_inlined_edge_definition(&mut self) -> Result<GraphInlinedEdgeDefinition> {
        let start = self.bump();
        let as_kw = self.expect(kw::AS)?;
        let alias = alias_after_as(as_kw, self.parse_identifier()?);
        self.expect(kw::JOIN)?;
        self.expect(kw::KEY)?;
        let join_columns = self.parse_column_list()?;
        self.expect(kw::REFERENCES)?;
        let target_table = self.parse_identifier()?;
        let target_columns = self.parse_if(self.at(TokenKind::LParen), Self::parse_column_list)?;
        let direction = if self.eat(kw::FORWARDS) {
            Some(GraphInlinedEdgeDirection::Forwards)
        } else if self.eat(kw::BACKWARDS) {
            Some(GraphInlinedEdgeDirection::Backwards)
        } else {
            None
        };
        let options = self.parse_optional_options_list()?;
        let label_properties =
            self.parse_graph_label_and_properties_clause(GraphPropertiesKind::NoProperties)?;
        let (dynamic_label, dynamic_properties) = self.parse_graph_dynamic_clauses()?;

        Ok(GraphInlinedEdgeDefinition {
            span: start.to(self.prev_span()),
            alias,
            join_columns,
            target_table,
            target_columns,
            direction,
            label_properties,
            dynamic_label,
            dynamic_properties,
            options,
        })
    }
}
