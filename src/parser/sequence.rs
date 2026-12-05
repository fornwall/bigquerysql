use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};

impl Parser<'_> {
    pub(super) fn parse_create_sequence_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let (is_if_not_exists, name, options, span) = self.parse_replaceable_named_object(start)?;
        Ok(CreateSequenceStatement {
            name,
            options,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }
}
