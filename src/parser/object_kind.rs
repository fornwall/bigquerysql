use super::Parser;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_schema_object_kind(
        &mut self,
    ) -> Result<Option<(SchemaObjectKind, crate::Span)>> {
        if let Some(start) = self.eat_unreserved_span(kw!("external")) {
            if let Some(end) = self.eat_unreserved_span(kw!("table")) {
                if self.at_unreserved(kw!("function")) {
                    return Err(
                        self.error_unprefixed(start, "EXTERNAL TABLE FUNCTION is not supported")
                    );
                }
                return Ok(Some((SchemaObjectKind::ExternalTable, start.to(end))));
            }
            if let Some(end) = self.eat_unreserved_span(kw!("schema")) {
                return Ok(Some((SchemaObjectKind::ExternalSchema, start.to(end))));
            }
            return Err(self.expected_one_of(&[
                Expectation::Keyword("schema"),
                Expectation::Keyword("table"),
            ]));
        }

        if let Some(start) = self.eat_unreserved_span(kw!("property")) {
            let end = self.expect_unreserved(kw!("graph"))?;
            if self.at_graph_type_keyword() {
                let end = self.bump();
                return Ok(Some((SchemaObjectKind::PropertyGraphType, start.to(end))));
            }
            return Ok(Some((SchemaObjectKind::PropertyGraph, start.to(end))));
        }

        const PAIRS: &[(KeywordId, KeywordId, SchemaObjectKind)] = &[
            (
                kw!("aggregate"),
                kw!("function"),
                SchemaObjectKind::AggregateFunction,
            ),
            (kw!("approx"), kw!("view"), SchemaObjectKind::ApproxView),
            (
                kw!("materialized"),
                kw!("view"),
                SchemaObjectKind::MaterializedView,
            ),
            (kw!("live"), kw!("table"), SchemaObjectKind::LiveTable),
            (kw!("search"), kw!("index"), SchemaObjectKind::SearchIndex),
            (kw!("vector"), kw!("index"), SchemaObjectKind::VectorIndex),
            (kw!("ai"), kw!("index"), SchemaObjectKind::AiIndex),
        ];
        for &(first, second, kind) in PAIRS {
            if self.at_unreserved(first) {
                let start = self.bump();
                let end = self.expect_unreserved(second)?;
                return Ok(Some((kind, start.to(end))));
            }
        }

        const SINGLE: &[(KeywordId, SchemaObjectKind)] = &[
            (kw!("connection"), SchemaObjectKind::Connection),
            (kw!("constant"), SchemaObjectKind::Constant),
            (kw!("database"), SchemaObjectKind::Database),
            (kw!("function"), SchemaObjectKind::Function),
            (kw!("index"), SchemaObjectKind::Index),
            (kw!("model"), SchemaObjectKind::Model),
            (kw!("procedure"), SchemaObjectKind::Procedure),
            (kw!("schema"), SchemaObjectKind::Schema),
            (kw!("sequence"), SchemaObjectKind::Sequence),
            (kw!("view"), SchemaObjectKind::View),
        ];
        for &(word, kind) in SINGLE {
            if self.at_unreserved(word) {
                return Ok(Some((kind, self.bump())));
            }
        }

        Ok(None)
    }

    pub(super) fn parse_optional_on_target(&mut self) -> Result<Option<(Span, PathExpression)>> {
        let Some(on) = self.eat_reserved_span(kw!("on")) else {
            return Ok(None);
        };
        let target = self.parse_path_expression()?;
        Ok(Some((on.to(target.span), target)))
    }

    pub(super) fn on_clause_not_supported(
        &self,
        statement: &str,
        at: Span,
        kind: SchemaObjectKind,
    ) -> Error {
        self.error_unprefixed(
            at,
            format!("{statement} {} does not support the ON clause", kind.name()),
        )
    }
}
