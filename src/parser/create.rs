use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;
use crate::product::entity::Entity;

impl Parser<'_> {
    pub(super) fn parse_replaceable_named_object(
        &mut self,
        start: Span,
    ) -> Result<(bool, PathExpression, Option<OptionsList>, Span)> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        let options = self.parse_optional_options_list()?;
        Ok((is_if_not_exists, name, options, start.to(self.prev_span())))
    }

    pub(super) fn parse_create_statement(&mut self) -> Result<Statement> {
        let (start, is_or_replace, scope, scope_span) = self.parse_create_head()?;

        if self.at_unreserved(kw!("external")) {
            if self.peek_unreserved(1, kw!("table")) && self.peek_unreserved(2, kw!("function")) {
                return Err(self.error(
                    self.span(),
                    "CREATE EXTERNAL TABLE FUNCTION is not supported",
                ));
            }
            self.bump();
            if self.eat_unreserved(kw!("table")) {
                return self.parse_create_external_table_tail(start, scope, is_or_replace);
            }
            if self.eat_unreserved(kw!("schema")) {
                return self.parse_create_external_schema_tail(start, scope, is_or_replace);
            }
            return Err(self.expected_one_of(&[
                Expectation::Keyword("schema"),
                Expectation::Keyword("table"),
            ]));
        }

        if self.at_reserved(kw!("recursive")) || self.at_unreserved(kw!("view")) {
            return self.parse_create_view_tail(start, ViewKind::View, scope, is_or_replace);
        }
        if self.at_unreserved(kw!("materialized")) || self.at_unreserved(kw!("approx")) {
            self.reject_create_scope(scope)?;
            let kind = if self.at_unreserved(kw!("materialized")) {
                ViewKind::Materialized
            } else {
                ViewKind::Approx
            };
            self.bump();
            return self.parse_create_view_tail(start, kind, scope, is_or_replace);
        }

        if self.eat_unreserved(kw!("function")) {
            return self.parse_create_function_tail(start, scope, is_or_replace, false);
        }
        if self.eat_unreserved(kw!("aggregate")) {
            self.expect_unreserved(kw!("function"))?;
            return self.parse_create_function_tail(start, scope, is_or_replace, true);
        }

        if self.eat_unreserved(kw!("procedure")) {
            return self.parse_create_procedure_tail(start, scope, is_or_replace);
        }

        if self.eat_unreserved(kw!("model")) {
            return self.parse_create_model_tail(start, scope, is_or_replace);
        }

        if self.eat_unreserved(kw!("live")) {
            self.expect_unreserved(kw!("table"))?;
            return self.parse_create_live_table_tail(start, scope_span, is_or_replace);
        }

        if self.eat_unreserved(kw!("constant")) {
            return self.parse_create_constant_tail(start, scope, is_or_replace);
        }

        if self.at_unreserved(kw!("row")) {
            self.reject_create_scope(scope)?;
            return self.parse_create_row_access_policy_tail(start, is_or_replace);
        }

        if self.at_create_index_head() {
            self.reject_create_scope(scope)?;
            return self.parse_create_index_tail(start, is_or_replace);
        }

        if self.at_unreserved(kw!("schema")) || self.at_unreserved(kw!("sequence")) {
            self.reject_create_scope(scope)?;
            let is_schema = self.at_unreserved(kw!("schema"));
            self.bump();
            return if is_schema {
                self.parse_create_schema_tail(start, is_or_replace)
            } else {
                self.parse_create_sequence_tail(start, is_or_replace)
            };
        }
        if self.at_unreserved(kw!("database")) {
            self.reject_create_scope(scope)?;
            if is_or_replace {
                return Err(self.unexpected());
            }
            self.bump();
            return self.parse_create_database_tail(start);
        }
        if self.at_unreserved(kw!("connection")) {
            self.reject_create_scope(scope)?;
            self.bump();
            return self.parse_create_connection_tail(start, is_or_replace);
        }

        if self.at_unreserved(kw!("locality")) {
            return self.parse_create_locality_group(scope, is_or_replace);
        }
        if self.at_unreserved(kw!("privilege")) {
            self.reject_create_scope(scope)?;
            return self.parse_create_privilege_restriction_tail(start, is_or_replace);
        }
        if self.at_unreserved(kw!("property")) {
            return self.parse_create_property_graph_tail(start, scope, is_or_replace);
        }
        if self.at_unreserved(kw!("snapshot")) {
            self.reject_create_scope(scope)?;
            self.bump();
            return self.parse_create_snapshot_tail(start, is_or_replace);
        }

        if !self.at_unreserved(kw!("table")) {
            if self.at_generic_entity_type() {
                if scope != CreateScope::Default
                    && Entity::of(self.text(self.span()))
                        .is_some_and(|entity| !entity.create_parses_a_scope())
                {
                    return Err(self.unexpected());
                }
                return self.parse_create_entity_tail(start, scope, is_or_replace);
            }
            return Err(self.unexpected());
        }
        self.bump();

        if self.eat_unreserved(kw!("function")) {
            return self.parse_create_table_function_tail(start, scope, is_or_replace);
        }

        self.parse_create_table_tail(start, scope, is_or_replace)
    }

    pub(super) fn parse_create_head(&mut self) -> Result<(Span, bool, CreateScope, Option<Span>)> {
        let start = self.expect_reserved(kw!("create"))?;
        let is_or_replace = if self.eat_reserved(kw!("or")) {
            self.expect_unreserved(kw!("replace"))?;
            true
        } else {
            false
        };
        let (scope, scope_span) =
            if self.at_unreserved(kw!("temp")) || self.at_unreserved(kw!("temporary")) {
                (CreateScope::Temporary, Some(self.bump()))
            } else if self.at_unreserved(kw!("public")) {
                (CreateScope::Public, Some(self.bump()))
            } else if self.at_unreserved(kw!("private")) {
                (CreateScope::Private, Some(self.bump()))
            } else {
                (CreateScope::Default, None)
            };
        Ok((start, is_or_replace, scope, scope_span))
    }

    fn parse_create_locality_group(
        &mut self,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        self.reject_create_scope(scope)?;
        if is_or_replace {
            return Err(self.unexpected());
        }
        let locality = self.bump();
        self.expect_reserved(kw!("group"))?;
        self.parse_path_expression()?;
        self.parse_optional_options_list()?;
        Err(self.error_unprefixed(locality, "CREATE LOCALITY GROUP is not supported"))
    }

    fn reject_create_scope(&self, scope: CreateScope) -> Result<()> {
        if scope == CreateScope::Default {
            return Ok(());
        }
        Err(self.unexpected())
    }
}
