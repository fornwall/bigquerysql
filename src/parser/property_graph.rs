use super::Parser;
use super::create::CreateHead;
use crate::ast::*;
use crate::lexer::keyword::{Keyword, kw};
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_create_property_graph(&mut self, head: CreateHead) -> Statement {
        self.expect_all(&[kw::PROPERTY, kw::GRAPH]);
        if self.at_graph_type_keyword() {
            self.bump();
            return self.parse_create_property_graph_type(head);
        }
        let tables = |p: &mut Self| {
            p.expect(kw::TABLES);
            p.parse_graph_element_table_list()
        };
        CreatePropertyGraphStatement {
            is_if_not_exists: self.parse_if_not_exists(),
            name: self.parse_path_expression(),
            node_tables: self.eat(kw::NODE).then(|| tables(self)),
            edge_tables: self.eat(kw::EDGE).then(|| tables(self)),
            with_connection: self.parse_optional_with_connection_clause(),
            options: self.parse_optional_options_list(),
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            span: head.start.to(self.prev_span()),
        }
        .into()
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

    fn parse_graph_element_table_list(&mut self) -> GraphElementTableList {
        let start = self.expect(TokenKind::LParen);
        let (tables, trailing_comma) = self.comma_separated_with_trailing_comma(
            Self::parse_graph_element_table,
            Self::at_identifier,
        );
        if trailing_comma.is_some() && !self.at(TokenKind::RParen) {
            self.fail_unexpected();
        }
        let end = self.expect_or(TokenKind::RParen, &[","]);
        (tables, start.to(end)).into()
    }

    fn parse_graph_element_table(&mut self) -> GraphElementTable {
        let start = self.span();
        let name = self.parse_path_expression();
        let alias = self.parse_optional_alias_with_required_as();
        let key = self.eat(kw::KEY).then(|| self.parse_column_list());
        let source = self.parse_graph_node_table(kw::SOURCE, GraphNodeReferenceKind::Source);
        let destination =
            self.parse_graph_node_table(kw::DESTINATION, GraphNodeReferenceKind::Destination);
        let options = self.parse_optional_options_list();
        let all_columns = GraphPropertiesKind::AllColumns { except: None };
        let label_properties = self.parse_graph_label_and_properties_clause(all_columns);
        let (dynamic_label, dynamic_properties) = self.parse_graph_dynamic_clauses();
        let mut inlined_edges = Vec::new();
        while self.at(kw::EDGE) {
            inlined_edges.push(self.parse_graph_inlined_edge_definition());
        }
        GraphElementTable {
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
        }
    }

    fn parse_graph_node_table(
        &mut self,
        introducer: Keyword,
        kind: GraphNodeReferenceKind,
    ) -> Option<GraphNodeTableReference> {
        let start = self.span();
        self.eat(introducer).then(|| GraphNodeTableReference {
            kind,
            edge_columns: {
                self.expect(kw::KEY);
                self.parse_column_list()
            },
            table: {
                self.expect(kw::REFERENCES);
                self.parse_identifier()
            },
            node_columns: self.at(TokenKind::LParen).then(|| self.parse_column_list()),
            span: start.to(self.prev_span()),
        })
    }

    /// Parses the labels of an element table with their properties. Without a label or a
    /// properties clause, the default label has the properties `without_clause`.
    fn parse_graph_label_and_properties_clause(
        &mut self,
        without_clause: GraphPropertiesKind,
    ) -> GraphElementLabelAndPropertiesList {
        let mut items = Vec::new();
        while self.at([kw::DEFAULT, kw::LABEL]) {
            let start = self.span();
            let (label, options) = if self.eat_all(&[kw::DEFAULT, kw::LABEL]) {
                (None, self.parse_optional_options_list())
            } else {
                self.bump();
                (Some(self.parse_identifier()), None)
            };
            items.push(GraphElementLabelAndProperties {
                label,
                options,
                properties: self.parse_graph_properties_clause(GraphPropertiesKind::AllColumns {
                    except: None,
                }),
                span: start.to(self.prev_span()),
            });
        }
        if items.is_empty() {
            let properties = self.parse_graph_properties_clause(without_clause);
            items.push(GraphElementLabelAndProperties {
                label: None,
                options: None,
                span: properties.span,
                properties,
            });
        }
        items.into()
    }

    /// Parses an optional `PROPERTIES` clause, whose absence means `without_clause`.
    fn parse_graph_properties_clause(
        &mut self,
        without_clause: GraphPropertiesKind,
    ) -> GraphProperties {
        if !self.at([kw::NO, kw::PROPERTIES]) {
            return GraphProperties {
                kind: without_clause,
                span: self.empty_span_after_prev(),
            };
        }
        let start = self.span();
        let kind = if self.eat_all(&[kw::NO, kw::PROPERTIES]) {
            GraphPropertiesKind::NoProperties
        } else if self.eat(kw::PROPERTIES) && self.at(TokenKind::LParen) {
            let (properties, _) =
                self.parenthesized(|p| p.comma_separated(Self::parse_graph_derived_property));
            GraphPropertiesKind::Derived(properties.into())
        } else {
            if !self.eat_all(&[kw::ARE, kw::ALL]) && !self.eat(kw::ALL) {
                self.fail_expected(&["(", "ALL", "ARE"]);
            }
            self.expect(kw::COLUMNS);
            let has_except = self.at_pair(kw::EXCEPT, TokenKind::LParen);
            GraphPropertiesKind::AllColumns {
                except: has_except.then(|| {
                    self.bump();
                    self.parse_column_list()
                }),
            }
        };
        GraphProperties {
            kind,
            span: start.to(self.prev_span()),
        }
    }

    fn parse_graph_derived_property(&mut self) -> GraphDerivedProperty {
        let start = self.span();
        GraphDerivedProperty {
            expr: self.parse_expr(0),
            alias: self.parse_optional_alias_with_required_as(),
            options: self.parse_optional_options_list(),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_graph_dynamic_clauses(&mut self) -> (Option<ExprClause>, Option<ExprClause>) {
        let mut label = None;
        let mut properties = None;
        while let Some(dynamic) = self.eat_span(kw::DYNAMIC) {
            let is_label = self.expect_choice(&[(kw::LABEL, true), (kw::PROPERTIES, false)]);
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
                self.fail_unprefixed(dynamic, message);
            }
            let (expr, _) = self.parse_expr_in_parens();
            let span = expr.span_with_parentheses();
            let (clause, name) = if is_label {
                (&mut label, "GraphDynamicLabel")
            } else {
                (&mut properties, "GraphDynamicProperties")
            };
            *clause = Some(ExprClause { name, expr, span });
        }
        let misplaced = self.span();
        if (label.is_some() || properties.is_some())
            && (self.at([kw::LABEL, kw::PROPERTIES])
                || self.eat_all(&[kw::DEFAULT, kw::LABEL])
                || self.eat_all(&[kw::NO, kw::PROPERTIES]))
        {
            self.fail(
                misplaced,
                "LABEL or PROPERTIES clause should be moved before DYNAMIC LABEL/PROPERTIES clause",
            );
        }
        (label, properties)
    }

    fn parse_graph_inlined_edge_definition(&mut self) -> GraphInlinedEdgeDefinition {
        let start = self.bump();
        self.expect(kw::AS);
        self.parse_identifier();
        self.expect_all(&[kw::JOIN, kw::KEY]);
        self.parse_column_list();
        self.expect(kw::REFERENCES);
        self.parse_identifier();
        self.at(TokenKind::LParen).then(|| self.parse_column_list());
        self.eat([kw::FORWARDS, kw::BACKWARDS]);
        self.parse_optional_options_list();
        let label_properties =
            self.parse_graph_label_and_properties_clause(GraphPropertiesKind::NoProperties);
        let (dynamic_label, dynamic_properties) = self.parse_graph_dynamic_clauses();

        GraphInlinedEdgeDefinition {
            label_properties,
            dynamic_label,
            dynamic_properties,
            span: start.to(self.prev_span()),
        }
    }
}
