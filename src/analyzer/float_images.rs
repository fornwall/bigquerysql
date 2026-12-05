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
}

#[derive(Clone, Copy)]
pub(super) struct WrittenFloats<'a> {
    src: &'a str,
    images: &'a FloatLiteralImages,
}

impl<'a> WrittenFloats<'a> {
    pub(super) fn new(src: &'a str, images: &'a FloatLiteralImages) -> Self {
        WrittenFloats { src, images }
    }

    pub(super) fn spelling(self, id: crate::resolved::FloatLiteralId) -> Option<Cow<'a, str>> {
        let index = id.index()?.checked_sub(1)?;
        self.images
            .written
            .get(index)
            .map(|written| written.image(self.src))
    }
}
