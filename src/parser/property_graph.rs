use super::Parser;
use super::create::CreateHead;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_property_graph(&mut self, head: CreateHead) -> Result<Statement> {
        self.expect_all(&[kw::PROPERTY, kw::GRAPH])?;
        if self.at_graph_type_keyword() {
            self.bump();
            return self.parse_create_property_graph_type(head);
        }
        Ok(CreatePropertyGraphStatement {
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            node_tables: {
                self.expect_after_path(kw::NODE)?;
                self.expect(kw::TABLES)?;
                self.parse_graph_element_table_list()?
            },
            edge_tables: self.parse_after(kw::EDGE, |p| {
                p.expect(kw::TABLES)?;
                p.parse_graph_element_table_list()
            })?,
            options: self.parse_optional_options_list()?,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_create_property_graph_type(&mut self, head: CreateHead) -> Result<Statement> {
        Ok(CreatePropertyGraphTypeStatement {
            is_if_not_exists: self.parse_if_not_exists()?,
            name: self.parse_path_expression()?,
            node_types: {
                self.expect_after_path(kw::NODE)?;
                self.expect(kw::TYPES)?;
                self.parse_graph_element_type_list()?
            },
            edge_types: self.parse_after(kw::EDGE, |p| {
                p.expect(kw::TYPES)?;
                p.parse_graph_element_type_list()
            })?,
            options: self.parse_optional_options_list()?,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    /// Whether `TYPE` after `PROPERTY GRAPH` makes the statement one about a graph type,
    /// rather than being the name of the graph.
    pub(super) fn at_graph_type_keyword(&self) -> bool {
        const END: [TokenKind; 2] = [TokenKind::Eof, TokenKind::Semicolon];
        let is_graph_name = self.at_nth(1, END)
            || self.at_nth(1, [TokenKind::Dot, TokenKind::LParen])
            || self.at_nth(1, kw::ON)
            || (self.at_nth(1, [kw::CASCADE, kw::RESTRICT]) && self.at_nth(2, END))
            || (self.at_nth(1, kw::NODE) && self.at_nth(2, kw::TABLES));
        self.at(kw::TYPE) && !is_graph_name
    }

    fn parse_graph_element_type_list(&mut self) -> Result<GraphElementTypeList> {
        let start = self.expect(TokenKind::LParen)?;
        let mut types = Vec::new();
        if !self.at(TokenKind::RParen) {
            (types, _) = self
                .comma_separated_with_trailing_comma(Self::parse_graph_element_type, |p| {
                    !p.at(TokenKind::RParen)
                })?;
        }
        let end = self.expect_list_close(TokenKind::RParen)?;
        Ok(GraphElementTypeList {
            items: types,
            span: start.to(end),
        })
    }

    fn parse_graph_element_type(&mut self) -> Result<GraphElementType> {
        let start = self.span();
        Ok(GraphElementType {
            name: self.parse_identifier()?,
            source: self.parse_graph_node_type(kw::FROM, GraphNodeReferenceKind::Source)?,
            destination: self.parse_graph_node_type(kw::TO, GraphNodeReferenceKind::Destination)?,
            options: self.parse_optional_options_list()?,
            properties: self
                .parse_at(kw::PROPERTIES, Self::parse_graph_property_declaration_list)?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_node_type(
        &mut self,
        introducer: Keyword,
        kind: GraphNodeReferenceKind,
    ) -> Result<Option<GraphNodeTypeReference>> {
        let start = self.span();
        self.parse_after(introducer, |p| {
            Ok(GraphNodeTypeReference {
                kind,
                name: p.parse_identifier()?,
                span: start.to(p.prev_span()),
            })
        })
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
            items: declarations,
            span: start.to(parens),
        })
    }

    fn parse_graph_element_table_list(&mut self) -> Result<GraphElementTableList> {
        let start = self.expect(TokenKind::LParen)?;
        let (tables, trailing_comma) = self.comma_separated_with_trailing_comma(
            Self::parse_graph_element_table,
            Self::at_identifier,
        )?;
        if trailing_comma.is_some() && !self.at(TokenKind::RParen) {
            return Err(self.unexpected());
        }
        let end = self.expect_list_close(TokenKind::RParen)?;
        Ok(GraphElementTableList {
            items: tables,
            span: start.to(end),
        })
    }

    fn parse_graph_element_table(&mut self) -> Result<GraphElementTable> {
        let start = self.span();
        let name = self.parse_path_expression()?;
        let alias = self.parse_optional_alias_with_required_as()?;
        let key = self.parse_after(kw::KEY, Self::parse_column_list)?;
        let source = self.parse_graph_node_table(kw::SOURCE, GraphNodeReferenceKind::Source)?;
        let destination =
            self.parse_graph_node_table(kw::DESTINATION, GraphNodeReferenceKind::Destination)?;
        let options = self.parse_optional_options_list()?;
        let all_columns = GraphPropertiesKind::AllColumns { except: None };
        let label_properties = self.parse_graph_label_and_properties_clause(all_columns)?;
        let (dynamic_label, dynamic_properties) = self.parse_graph_dynamic_clauses()?;
        let mut inlined_edges = Vec::new();
        while self.at(kw::EDGE) {
            inlined_edges.push(self.parse_graph_inlined_edge_definition()?);
        }
        Ok(GraphElementTable {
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
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_node_table(
        &mut self,
        introducer: Keyword,
        kind: GraphNodeReferenceKind,
    ) -> Result<Option<GraphNodeTableReference>> {
        let start = self.span();
        self.parse_after(introducer, |p| {
            Ok(GraphNodeTableReference {
                kind,
                edge_columns: {
                    p.expect(kw::KEY)?;
                    p.parse_column_list()?
                },
                table: {
                    p.expect(kw::REFERENCES)?;
                    p.parse_identifier()?
                },
                node_columns: p.parse_at(TokenKind::LParen, Self::parse_column_list)?,
                span: start.to(p.prev_span()),
            })
        })
    }

    /// Parses the labels of an element table with their properties. Without a label or a
    /// properties clause, the default label has the properties `without_clause`.
    fn parse_graph_label_and_properties_clause(
        &mut self,
        without_clause: GraphPropertiesKind,
    ) -> Result<GraphElementLabelAndPropertiesList> {
        let mut items = Vec::new();
        while self.at([kw::DEFAULT, kw::LABEL]) {
            let start = self.span();
            let (label, options) = if self.eat(kw::DEFAULT) {
                self.expect(kw::LABEL)?;
                (None, self.parse_optional_options_list()?)
            } else {
                self.bump();
                (Some(self.parse_identifier()?), None)
            };
            items.push(GraphElementLabelAndProperties {
                label,
                options,
                properties: self.parse_graph_properties_clause(
                    GraphPropertiesKind::AllColumns { except: None },
                )?,
                span: start.to(self.prev_span()),
            });
        }
        if items.is_empty() {
            let properties = self.parse_graph_properties_clause(without_clause)?;
            items.push(GraphElementLabelAndProperties {
                label: None,
                options: None,
                span: properties.span,
                properties,
            });
        }
        let span = list_span(&items);
        Ok(GraphElementLabelAndPropertiesList { items, span })
    }

    /// Parses an optional `PROPERTIES` clause, whose absence means `without_clause`.
    fn parse_graph_properties_clause(
        &mut self,
        without_clause: GraphPropertiesKind,
    ) -> Result<GraphProperties> {
        if !self.at([kw::NO, kw::PROPERTIES]) {
            return Ok(GraphProperties {
                kind: without_clause,
                span: self.empty_span_after_prev(),
            });
        }
        let start = self.span();
        let kind = if self.eat(kw::NO) {
            self.expect(kw::PROPERTIES)?;
            GraphPropertiesKind::NoProperties
        } else if self.eat(kw::PROPERTIES) && self.at(TokenKind::LParen) {
            let (properties, _) =
                self.parenthesized(|p| p.comma_separated(Self::parse_graph_derived_property))?;
            GraphPropertiesKind::Derived(GraphDerivedPropertyList {
                span: list_span(&properties),
                items: properties,
            })
        } else {
            if self.eat(kw::ARE) {
                self.expect(kw::ALL)?;
            } else if !self.eat(kw::ALL) {
                return Err(self.expected_one_of(&["(", "ALL", "ARE"]));
            }
            self.expect(kw::COLUMNS)?;
            let has_except = self.at_pair(kw::EXCEPT, TokenKind::LParen);
            GraphPropertiesKind::AllColumns {
                except: self.parse_if(has_except, |p| {
                    p.bump();
                    p.parse_column_list()
                })?,
            }
        };
        Ok(GraphProperties {
            kind,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_derived_property(&mut self) -> Result<GraphDerivedProperty> {
        let start = self.span();
        Ok(GraphDerivedProperty {
            expr: self.parse_expr(0)?,
            alias: self.parse_optional_alias_with_required_as()?,
            options: self.parse_optional_options_list()?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_dynamic_clauses(
        &mut self,
    ) -> Result<(Option<GraphDynamicLabel>, Option<GraphDynamicProperties>)> {
        let mut label = None;
        let mut properties = None;
        while let Some(dynamic) = self.eat_span(kw::DYNAMIC) {
            let is_label = self.expect_choice(&[(kw::LABEL, true), (kw::PROPERTIES, false)])?;
            let is_repeated = if is_label {
                label.is_some()
            } else {
                properties.is_some()
            };
            if is_repeated {
                let clause = if is_label { "LABEL" } else { "PROPERTIES" };
                let message = format!(
                    "DYNAMIC {clause} cannot be used more than once in a single element table"
                );
                return Err(self.error_unprefixed(dynamic, message));
            }
            let (expr, _) = self.parse_expr_in_parens()?;
            let span = expr.span_with_parentheses();
            if is_label {
                label = Some(GraphDynamicLabel { expr, span });
            } else {
                properties = Some(GraphDynamicProperties { expr, span });
            }
        }
        Ok((label, properties))
    }

    fn parse_graph_inlined_edge_definition(&mut self) -> Result<GraphInlinedEdgeDefinition> {
        let start = self.bump();
        let as_kw = self.expect(kw::AS)?;
        let alias = Alias::after_as(as_kw, self.parse_identifier()?);
        self.expect_all(&[kw::JOIN, kw::KEY])?;
        let join_columns = self.parse_column_list()?;
        self.expect(kw::REFERENCES)?;
        let target_table = self.parse_identifier()?;
        let target_columns = self.parse_at(TokenKind::LParen, Self::parse_column_list)?;
        let direction = self.eat_choice(&[
            (kw::FORWARDS, GraphInlinedEdgeDirection::Forwards),
            (kw::BACKWARDS, GraphInlinedEdgeDirection::Backwards),
        ]);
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
