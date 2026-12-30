use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::{Keyword, kw};

impl Parser<'_> {
    /// Parses the words that name a kind of schema object, such as `MATERIALIZED VIEW`, and
    /// returns their span with it.
    pub(super) fn expect_schema_object_kind(&mut self) -> (SchemaObjectKind, Span) {
        use SchemaObjectKind as Kind;
        const KINDS: &[(&[Keyword], Kind)] = &[
            (&[kw::AGGREGATE, kw::FUNCTION], Kind::AggregateFunction),
            (&[kw::AI, kw::INDEX], Kind::AiIndex),
            (&[kw::APPROX, kw::VIEW], Kind::ApproxView),
            (&[kw::CONNECTION], Kind::Connection),
            (&[kw::CONSTANT], Kind::Constant),
            (&[kw::DATABASE], Kind::Database),
            (&[kw::FUNCTION], Kind::Function),
            (&[kw::INDEX], Kind::Index),
            (&[kw::LIVE, kw::TABLE], Kind::LiveTable),
            (&[kw::MATERIALIZED, kw::VIEW], Kind::MaterializedView),
            (&[kw::MODEL], Kind::Model),
            (&[kw::PROCEDURE], Kind::Procedure),
            (&[kw::PROPERTY, kw::GRAPH], Kind::PropertyGraph),
            (&[kw::SCHEMA], Kind::Schema),
            (&[kw::SEARCH, kw::INDEX], Kind::SearchIndex),
            (&[kw::SEQUENCE], Kind::Sequence),
            (&[kw::VECTOR, kw::INDEX], Kind::VectorIndex),
            (&[kw::VIEW], Kind::View),
        ];
        let start = self.span();
        if self.eat(kw::EXTERNAL) {
            let kind = self.expect_choice(&[
                (kw::SCHEMA, Kind::ExternalSchema),
                (kw::TABLE, Kind::ExternalTable),
            ]);
            if kind == Kind::ExternalTable && self.at(kw::FUNCTION) {
                let message = "EXTERNAL TABLE FUNCTION is not supported";
                self.fail_unprefixed(start, message);
            }
            return (kind, start.to(self.prev_span()));
        }
        let Some(&(words, mut kind)) = KINDS.iter().find(|(words, _)| self.at(words[0])) else {
            self.fail_unexpected();
            return (Kind::Schema, start);
        };
        self.expect_all(words);
        if kind == Kind::PropertyGraph && self.at_graph_type_keyword() {
            self.bump();
            kind = Kind::PropertyGraphType;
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
