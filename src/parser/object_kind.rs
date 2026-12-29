use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw};

impl Parser<'_> {
    /// Parses the words that name a kind of schema object, such as `MATERIALIZED VIEW`, and
    /// returns their span with it.
    pub(super) fn expect_schema_object_kind(&mut self) -> (SchemaObjectKind, Span) {
        const KINDS: &[(Keyword, Option<Keyword>, SchemaObjectKind)] = &[
            (
                kw::AGGREGATE,
                Some(kw::FUNCTION),
                SchemaObjectKind::AggregateFunction,
            ),
            (kw::AI, Some(kw::INDEX), SchemaObjectKind::AiIndex),
            (kw::APPROX, Some(kw::VIEW), SchemaObjectKind::ApproxView),
            (kw::CONNECTION, None, SchemaObjectKind::Connection),
            (kw::CONSTANT, None, SchemaObjectKind::Constant),
            (kw::DATABASE, None, SchemaObjectKind::Database),
            (kw::FUNCTION, None, SchemaObjectKind::Function),
            (kw::INDEX, None, SchemaObjectKind::Index),
            (kw::LIVE, Some(kw::TABLE), SchemaObjectKind::LiveTable),
            (
                kw::MATERIALIZED,
                Some(kw::VIEW),
                SchemaObjectKind::MaterializedView,
            ),
            (kw::MODEL, None, SchemaObjectKind::Model),
            (kw::PROCEDURE, None, SchemaObjectKind::Procedure),
            (
                kw::PROPERTY,
                Some(kw::GRAPH),
                SchemaObjectKind::PropertyGraph,
            ),
            (kw::SCHEMA, None, SchemaObjectKind::Schema),
            (kw::SEARCH, Some(kw::INDEX), SchemaObjectKind::SearchIndex),
            (kw::SEQUENCE, None, SchemaObjectKind::Sequence),
            (kw::VECTOR, Some(kw::INDEX), SchemaObjectKind::VectorIndex),
            (kw::VIEW, None, SchemaObjectKind::View),
        ];
        let start = self.span();
        if self.eat(kw::EXTERNAL) {
            let kind = self.expect_choice(&[
                (kw::SCHEMA, SchemaObjectKind::ExternalSchema),
                (kw::TABLE, SchemaObjectKind::ExternalTable),
            ]);
            if kind == SchemaObjectKind::ExternalTable && self.at(kw::FUNCTION) {
                let message = "EXTERNAL TABLE FUNCTION is not supported";
                self.fail_unprefixed(start, message);
            }
            return (kind, start.to(self.prev_span()));
        }
        let Some(&(first, second, mut kind)) = KINDS.iter().find(|(word, ..)| self.at(word)) else {
            self.fail_unexpected();
            return (SchemaObjectKind::Schema, start);
        };
        self.expect(first);
        if let Some(second) = second {
            self.expect(second);
        }
        if kind == SchemaObjectKind::PropertyGraph && self.at_graph_type_keyword() {
            self.bump();
            kind = SchemaObjectKind::PropertyGraphType;
        }
        (kind, start.to(self.prev_span()))
    }

    pub(super) fn fail_on_clause(&mut self, statement: &str, at: Span, kind: SchemaObjectKind) {
        let kind = kind.name();
        self.fail_unprefixed(
            at,
            format_args!("{statement} {kind} does not support the ON clause"),
        );
    }
}
