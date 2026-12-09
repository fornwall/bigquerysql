use std::borrow::Cow;

use crate::Span;

#[derive(Default)]
pub(super) struct FloatLiteralImages {
    written: Vec<WrittenFloat>,
}

struct WrittenFloat {
    digits: Span,
    negated: bool,
}

impl WrittenFloat {
    fn image<'s>(&self, src: &'s str) -> Cow<'s, str> {
        let digits = self.digits.text(src);
        if self.negated {
            Cow::Owned(format!("-{digits}"))
        } else {
            Cow::Borrowed(digits)
        }
    }
}

impl FloatLiteralImages {
    pub(super) fn record(
        &mut self,
        digits: Span,
        negated: bool,
    ) -> crate::resolved::FloatLiteralId {
        self.written.push(WrittenFloat { digits, negated });
        crate::resolved::FloatLiteralId::new(self.written.len())
    }

    /// The literal `id` names as written in `src`, with its sign.
    pub(super) fn spelling<'s>(
        &self,
        src: &'s str,
        id: crate::resolved::FloatLiteralId,
    ) -> Option<Cow<'s, str>> {
        let index = id.index()?.checked_sub(1)?;
        self.written.get(index).map(|written| written.image(src))
    }
}
