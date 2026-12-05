use super::Parser;
use super::alias::alias_after_as;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::list::{ListCloser, list_span};

impl Parser<'_> {
    pub(super) fn parse_create_property_graph_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        self.bump();
        self.expect_unreserved(kw!("graph"))?;
        if self.at_graph_type_keyword() {
            self.bump();
            return self.parse_create_property_graph_type_tail(start, scope, is_or_replace);
        }
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        self.expect_graph_body_keyword(kw!("tables"))?;
        let node_tables = self.parse_graph_element_table_list()?;
        let edge_tables = if self.eat_unreserved(kw!("edge")) {
            self.expect_unreserved(kw!("tables"))?;
            Some(self.parse_graph_element_table_list()?)
        } else {
            None
        };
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
        if !self.at_unreserved(kw!("type")) {
            return false;
        }
        let ends_the_statement = |offset: usize| {
            matches!(
                self.peek_kind(offset),
                Some(TokenKind::Eof | TokenKind::Semicolon)
            )
        };
        let names_the_graph = match self.peek_kind(1) {
            Some(TokenKind::Eof | TokenKind::Semicolon | TokenKind::Dot | TokenKind::LParen) => {
                true
            }
            Some(TokenKind::Keyword(k)) => *k == kw!("on"),
            _ => {
                ((self.peek_unreserved(1, kw!("cascade"))
                    || self.peek_unreserved(1, kw!("restrict")))
                    && ends_the_statement(2))
                    || (self.peek_unreserved(1, kw!("node"))
                        && self.peek_unreserved(2, kw!("tables")))
            }
        };
        !names_the_graph
    }

    fn expect_graph_body_keyword(&mut self, list: KeywordId) -> Result<()> {
        if !self.eat_unreserved(kw!("node")) {
            return Err(self.expected_dot_or(Expectation::Keyword("node")));
        }
        self.expect_unreserved(list)?;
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
        self.expect_graph_body_keyword(kw!("types"))?;
        let node_types = self.parse_graph_element_type_list()?;
        let edge_types = if self.eat_unreserved(kw!("edge")) {
            self.expect_unreserved(kw!("types"))?;
            Some(self.parse_graph_element_type_list()?)
        } else {
            None
        };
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
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let mut types = Vec::new();
        if !self.at_rparen() {
            types.push(self.parse_graph_element_type()?);
            while self.eat_token(&TokenKind::Comma) {
                if self.at_rparen() {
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
            self.parse_graph_node_type_reference(kw!("from"), GraphNodeReferenceKind::Source)?;
        let destination =
            self.parse_graph_node_type_reference(kw!("to"), GraphNodeReferenceKind::Destination)?;
        let options = self.parse_optional_options_list()?;
        let properties = self.parse_at_unreserved(
            kw!("properties"),
            Self::parse_graph_property_declaration_list,
        )?;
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
        head: KeywordId,
        kind: GraphNodeReferenceKind,
    ) -> Result<Option<GraphNodeTypeReference>> {
        let Some(start) = self.eat_reserved_span(head) else {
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
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let mut tables = vec![self.parse_graph_element_table()?];
        while self.eat_token(&TokenKind::Comma) {
            if !self.at_identifier() {
                if !self.at_rparen() {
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
        let is_keyed = self.eat_unreserved(kw!("key"));
        let key = self.parse_if(is_keyed, Self::parse_column_list)?;
        let source =
            self.parse_graph_node_table_reference(kw!("source"), GraphNodeReferenceKind::Source)?;
        let destination = self.parse_graph_node_table_reference(
            kw!("destination"),
            GraphNodeReferenceKind::Destination,
        )?;
        let options = self.parse_optional_options_list()?;
        let label_properties =
            self.parse_graph_label_and_properties_clause(GraphPropertiesKind::AllColumns {
                except: None,
            })?;
        let (dynamic_label, dynamic_properties) = self.parse_graph_dynamic_clauses()?;
        let mut inlined_edges = Vec::new();
        while self.at_unreserved(kw!("edge")) {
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
        head: KeywordId,
        kind: GraphNodeReferenceKind,
    ) -> Result<Option<GraphNodeTableReference>> {
        let Some(start) = self.eat_unreserved_span(head) else {
            return Ok(None);
        };
        self.expect_unreserved(kw!("key"))?;
        let edge_columns = self.parse_column_list()?;
        self.expect_unreserved(kw!("references"))?;
        let table = self.parse_identifier()?;
        let node_columns = self.parse_if(self.at_lparen(), Self::parse_column_list)?;
        Ok(Some(GraphNodeTableReference {
            kind,
            table,
            edge_columns,
            node_columns,
            span: start.to(self.prev_span()),
        }))
    }

    fn at_graph_properties_clause(&self) -> bool {
        self.at_reserved(kw!("no")) || self.at_unreserved(kw!("properties"))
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
        if self.at_reserved(kw!("default")) || self.at_unreserved(kw!("label")) {
            let mut items = vec![self.parse_graph_label_and_properties()?];
            while self.at_reserved(kw!("default")) || self.at_unreserved(kw!("label")) {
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
        let (label, options) = if self.eat_reserved(kw!("default")) {
            self.expect_unreserved(kw!("label"))?;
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
        if let Some(start) = self.eat_reserved_span(kw!("no")) {
            let end = self.expect_unreserved(kw!("properties"))?;
            return Ok(GraphProperties {
                kind: GraphPropertiesKind::NoProperties,
                span: start.to(end),
            });
        }
        let start = self.bump();
        if self.at_lparen() {
            self.bump();
            let properties = self.comma_separated(Self::parse_graph_derived_property)?;
            let rparen = self.expect_token(&TokenKind::RParen)?;
            let list = GraphDerivedPropertyList {
                span: list_span(&properties, |p| p.span),
                properties,
            };
            return Ok(GraphProperties {
                kind: GraphPropertiesKind::Derived(list),
                span: start.to(rparen),
            });
        }
        if self.eat_unreserved(kw!("are")) {
            self.expect_reserved(kw!("all"))?;
        } else if !self.eat_reserved(kw!("all")) {
            return Err(self.expected_one_of(&[
                Expectation::Token("("),
                Expectation::Keyword("all"),
                Expectation::Keyword("are"),
            ]));
        }
        self.expect_unreserved(kw!("columns"))?;
        let is_excepting = self.eat_reserved(kw!("except"));
        let except = self.parse_if(is_excepting, Self::parse_column_list)?;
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
            span: expr.span().to(self.prev_span()),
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
        while self.at_unreserved(kw!("dynamic")) {
            let dynamic = self.span();
            self.bump();
            let is_label = if self.eat_unreserved(kw!("label")) {
                true
            } else if self.eat_unreserved(kw!("properties")) {
                false
            } else {
                return Err(self.expected_one_of(&[
                    Expectation::Keyword("label"),
                    Expectation::Keyword("properties"),
                ]));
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
            let span = expr.span();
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
        let as_kw = self.expect_reserved(kw!("as"))?;
        let alias = alias_after_as(as_kw, self.parse_identifier()?);
        self.expect_reserved(kw!("join"))?;
        self.expect_unreserved(kw!("key"))?;
        let join_columns = self.parse_column_list()?;
        self.expect_unreserved(kw!("references"))?;
        let target_table = self.parse_identifier()?;
        let target_columns = self.parse_if(self.at_lparen(), Self::parse_column_list)?;
        let direction = if self.eat_unreserved(kw!("forwards")) {
            Some(GraphInlinedEdgeDirection::Forwards)
        } else if self.eat_unreserved(kw!("backwards")) {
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
