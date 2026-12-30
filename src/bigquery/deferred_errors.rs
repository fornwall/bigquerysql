use crate::error::{Error, Result};

/// What `post_resolver::validate` checks next when it reports a deferred error.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Before {
    /// Every other rule.
    Rules,
    /// What the statement declares.
    Declaration,
    /// The rules on its query.
    Query,
    /// The names and labels of the statement.
    Names,
}

/// The errors that BigQuery reports only after those that stop the resolver, the first of each
/// place.
#[derive(Default)]
pub(crate) struct DeferredErrors([Option<Error>; 4]);

impl DeferredErrors {
    pub(crate) fn defer(&mut self, before: Before, error: impl Into<Option<Error>>) {
        let first = &mut self.0[before as usize];
        *first = first.take().or_else(|| error.into());
    }

    /// Reports an error deferred to `before` or to an earlier place.
    pub(crate) fn report(&mut self, before: Before) -> Result<()> {
        let mut due = self.0[..=before as usize].iter_mut();
        due.find_map(Option::take).map_or(Ok(()), Err)
    }
}
