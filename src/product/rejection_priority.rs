use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RejectionPriority {
    PrivacyPolicyOption,
    DifferentialPrivacyOptionValue,
    MaterializedViewExplicitColumns,
    DdlValueTable,
    DmlSurface,
    GraphPathModeSimple,
    RoutineOptionName,
    RoutineBody,
    CloneOrCopyFromPartition,
    BuiltinTvf,
    AggregateWhereInlining,
    DifferentialPrivacyFunction,
    AlteredFieldName,
}

#[derive(Default)]
pub(crate) struct CollectedRejections {
    best: Option<(RejectionPriority, usize, Error)>,
    last_raised_at: Option<RejectionPriority>,
}

impl CollectedRejections {
    pub(crate) fn note(&mut self, priority: RejectionPriority, sentence: impl Into<String>) {
        self.note_error(priority, Error::product_restriction(None, sentence));
    }

    pub(crate) fn note_error(&mut self, priority: RejectionPriority, error: Error) {
        self.note_error_written_at(priority, usize::MAX, error);
    }

    #[cold]
    pub(crate) fn note_error_written_at(
        &mut self,
        priority: RejectionPriority,
        written_at: usize,
        error: Error,
    ) {
        if self
            .best
            .as_ref()
            .is_none_or(|(held, held_at, _)| (priority, written_at) < (*held, *held_at))
        {
            self.best = Some((priority, written_at, error));
        }
    }

    pub(crate) fn raise_at(&mut self, priority: RejectionPriority) -> Result<()> {
        debug_assert!(
            self.last_raised_at < Some(priority),
            "post_resolver::validate must raise rejections in declaration order; \
             previous: {:?}, next: {priority:?}",
            self.last_raised_at,
        );
        self.last_raised_at = Some(priority);
        if let Some((_, _, error)) = self.best.take_if(|(held, _, _)| *held == priority) {
            Err(error)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{AnalysisKind, Span};

    #[test]
    fn a_higher_ranked_rejection_replaces_a_held_one_and_is_reported_at_its_own_priority() {
        let mut collected = CollectedRejections::default();
        collected.note(RejectionPriority::CloneOrCopyFromPartition, "partition");
        collected.note(
            RejectionPriority::MaterializedViewExplicitColumns,
            "columns",
        );
        assert_eq!(
            collected
                .raise_at(RejectionPriority::MaterializedViewExplicitColumns)
                .unwrap_err()
                .message(),
            "columns"
        );
        assert!(
            collected.raise_at(RejectionPriority::DdlValueTable).is_ok(),
            "a rejection handed back at any other position would answer ahead of, or behind, the \
             rules the service ranks it against"
        );
        assert!(
            collected
                .raise_at(RejectionPriority::CloneOrCopyFromPartition)
                .is_ok(),
            "the displaced rejection must not still answer at its own position"
        );
    }

    #[test]
    #[should_panic(expected = "declaration order")]
    fn reaching_the_priorities_out_of_order_is_a_bug_in_validate() {
        let mut collected = CollectedRejections::default();
        let _ = collected.raise_at(RejectionPriority::CloneOrCopyFromPartition);
        let _ = collected.raise_at(RejectionPriority::DdlValueTable);
    }

    #[test]
    fn the_first_rejection_at_one_priority_is_the_one_kept() {
        let mut collected = CollectedRejections::default();
        collected.note(RejectionPriority::MaterializedViewExplicitColumns, "first");
        collected.note(RejectionPriority::MaterializedViewExplicitColumns, "second");
        assert_eq!(
            collected
                .raise_at(RejectionPriority::MaterializedViewExplicitColumns)
                .unwrap_err()
                .message(),
            "first",
            "keeping the first is a measured contract, not a fallback: `UPDATE ... SET s.a = \
             DEFAULT ... ASSERT_ROWS_MODIFIED` notes both DmlSurface sentences and answers the \
             one resolution reaches first (smallquery's spectest update-struct-field.yml)"
        );
    }

    #[test]
    fn a_deferred_positioned_rejection_keeps_its_analysis_identity() {
        let mut collected = CollectedRejections::default();
        collected.note_error(
            RejectionPriority::RoutineOptionName,
            Error::invalid_clause_argument(Some(Span::new(4, 7)), "option"),
        );
        for priority in [
            RejectionPriority::MaterializedViewExplicitColumns,
            RejectionPriority::DdlValueTable,
            RejectionPriority::DmlSurface,
            RejectionPriority::GraphPathModeSimple,
        ] {
            assert!(collected.raise_at(priority).is_ok());
        }
        let error = collected
            .raise_at(RejectionPriority::RoutineOptionName)
            .unwrap_err();
        assert_eq!(error.span(), Some(Span::new(4, 7)));
        assert_eq!(
            error.analysis_kind(),
            Some(AnalysisKind::InvalidClauseArgument)
        );
    }
}
