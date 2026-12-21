use super::Parser;
use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{Keyword, kw};

impl Parser<'_> {
    pub(super) fn parse_schema_object_kind(
        &mut self,
    ) -> Result<Option<(SchemaObjectKind, crate::Span)>> {
        if let Some(start) = self.eat_span(kw::EXTERNAL) {
            if let Some(end) = self.eat_span(kw::TABLE) {
                if self.at(kw::FUNCTION) {
                    return Err(
                        self.error_unprefixed(start, "EXTERNAL TABLE FUNCTION is not supported")
                    );
                }
                return Ok(Some((SchemaObjectKind::ExternalTable, start.to(end))));
            }
            if let Some(end) = self.eat_span(kw::SCHEMA) {
                return Ok(Some((SchemaObjectKind::ExternalSchema, start.to(end))));
            }
            return Err(self.expected_one_of(&["SCHEMA", "TABLE"]));
        }

        if let Some(start) = self.eat_span(kw::PROPERTY) {
            let end = self.expect(kw::GRAPH)?;
            if self.at_graph_type_keyword() {
                let end = self.bump();
                return Ok(Some((SchemaObjectKind::PropertyGraphType, start.to(end))));
            }
            return Ok(Some((SchemaObjectKind::PropertyGraph, start.to(end))));
        }

        const PAIRS: &[(Keyword, Keyword, SchemaObjectKind)] = &[
            (
                kw::AGGREGATE,
                kw::FUNCTION,
                SchemaObjectKind::AggregateFunction,
            ),
            (kw::APPROX, kw::VIEW, SchemaObjectKind::ApproxView),
            (
                kw::MATERIALIZED,
                kw::VIEW,
                SchemaObjectKind::MaterializedView,
            ),
            (kw::LIVE, kw::TABLE, SchemaObjectKind::LiveTable),
            (kw::SEARCH, kw::INDEX, SchemaObjectKind::SearchIndex),
            (kw::VECTOR, kw::INDEX, SchemaObjectKind::VectorIndex),
            (kw::AI, kw::INDEX, SchemaObjectKind::AiIndex),
        ];
        for &(first, second, kind) in PAIRS {
            if self.at(first) {
                let start = self.bump();
                let end = self.expect(second)?;
                return Ok(Some((kind, start.to(end))));
            }
        }

        const SINGLE: &[(Keyword, SchemaObjectKind)] = &[
            (kw::CONNECTION, SchemaObjectKind::Connection),
            (kw::CONSTANT, SchemaObjectKind::Constant),
            (kw::DATABASE, SchemaObjectKind::Database),
            (kw::FUNCTION, SchemaObjectKind::Function),
            (kw::INDEX, SchemaObjectKind::Index),
            (kw::MODEL, SchemaObjectKind::Model),
            (kw::PROCEDURE, SchemaObjectKind::Procedure),
            (kw::SCHEMA, SchemaObjectKind::Schema),
            (kw::SEQUENCE, SchemaObjectKind::Sequence),
            (kw::VIEW, SchemaObjectKind::View),
        ];
        for &(word, kind) in SINGLE {
            if self.at(word) {
                return Ok(Some((kind, self.bump())));
            }
        }

        Ok(None)
    }

    pub(super) fn parse_optional_on_target(&mut self) -> Result<Option<(Span, PathExpression)>> {
        let Some(on) = self.eat_span(kw::ON) else {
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
