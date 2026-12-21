use std::borrow::Cow;

use crate::Span;
use crate::resolved::FloatLiteralId;

/// Where the statement writes each `FLOAT64` literal, so that a coercion to `NUMERIC` converts
/// the digits in the SQL and not their nearest double.
#[derive(Default)]
pub(super) struct FloatLiterals(Vec<FloatLiteral>);

struct FloatLiteral {
    digits: Span,
    negated: bool,
}

impl FloatLiterals {
    pub(super) fn record(&mut self, digits: Span, negated: bool) -> FloatLiteralId {
        self.0.push(FloatLiteral { digits, negated });
        FloatLiteralId::new(self.0.len())
    }

    /// The literal's text in `sql`, with its sign.
    pub(super) fn text<'s>(&self, sql: &'s str, id: FloatLiteralId) -> Option<Cow<'s, str>> {
        let literal = self.0.get(id.index()?.checked_sub(1)?)?;
        let digits = literal.digits.text(sql);
        Some(if literal.negated {
            Cow::Owned(format!("-{digits}"))
        } else {
            Cow::Borrowed(digits)
        })
    }
}
