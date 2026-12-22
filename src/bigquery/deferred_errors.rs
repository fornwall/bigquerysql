use crate::error::{Error, Result};

/// The points in `post_resolver::validate` at which it reports the errors the resolver
/// deferred, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ErrorPriority {
    PrivacyPolicy,
    DifferentialPrivacy,
    MaterializedViewExplicitColumns,
    DdlValueTable,
    DmlFeature,
    GraphPathModeSimple,
    RoutineOptionName,
    AlteredIdentity,
    RoutineBody,
    CloneOrCopyFromPartition,
    BuiltinTvf,
    AggregateWhereInlining,
    AlteredFieldName,
    PrimaryKeyName,
    AlteredPartitionOption,
}

/// The first, by priority and then source offset, of the errors that BigQuery reports only
/// after later resolver errors and some of the post-resolver rules.
#[derive(Default)]
pub(crate) struct DeferredErrors {
    first: Option<(ErrorPriority, usize, Error)>,
    /// The ids of the `HIDDEN` columns.
    hidden_columns: Vec<usize>,
    /// The error of each generated column, by the column's id.
    generated_columns: Vec<(usize, &'static str)>,
    /// What each key constraint declares that BigQuery does not support, in the order in which
    /// the keys resolve.
    key_constraints: Vec<Option<&'static str>>,
}

impl DeferredErrors {
    pub(crate) fn defer(&mut self, priority: ErrorPriority, message: impl Into<String>) {
        self.defer_error(priority, Error::bigquery_restriction(None, message));
    }

    pub(crate) fn defer_error(&mut self, priority: ErrorPriority, error: Error) {
        self.defer_error_at(priority, usize::MAX, error);
    }

    #[cold]
    pub(crate) fn defer_error_at(&mut self, priority: ErrorPriority, offset: usize, error: Error) {
        if self
            .first
            .as_ref()
            .is_none_or(|(first, first_offset, _)| (priority, offset) < (*first, *first_offset))
        {
            self.first = Some((priority, offset, error));
        }
    }

    pub(crate) fn defer_hidden_column(&mut self, column_id: usize) {
        self.hidden_columns.push(column_id);
    }

    pub(crate) fn is_hidden(&self, column_id: usize) -> bool {
        self.hidden_columns.contains(&column_id)
    }

    pub(crate) fn defer_generated_column(&mut self, column_id: usize, message: &'static str) {
        self.generated_columns.push((column_id, message));
    }

    /// The error of the column, if it is a generated one.
    pub(crate) fn generated_column(&self, column_id: usize) -> Option<Error> {
        let mut columns = self.generated_columns.iter();
        let (_, message) = columns.find(|(id, _)| *id == column_id)?;
        Some(Error::bigquery_restriction(None, *message))
    }

    pub(crate) fn defer_key_constraint(&mut self, error: Option<&'static str>) {
        self.key_constraints.push(error);
    }

    pub(crate) fn key_constraints(&self) -> &[Option<&'static str>] {
        &self.key_constraints
    }

    /// Raises the first error, unless its priority is after `priority`.
    pub(crate) fn report(&mut self, priority: ErrorPriority) -> Result<()> {
        match self.first.take_if(|(first, ..)| *first <= priority) {
            Some((_, _, error)) => Err(error),
            None => Ok(()),
        }
    }
}
