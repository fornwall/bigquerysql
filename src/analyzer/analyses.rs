use crate::{Analysis, AnalyzeOptions, Catalog, Result, Statements};

/// Successive statement analyses that stop permanently at the first parse or analysis error.
///
/// Advancing requires [`crate::REQUIRED_STACK_SIZE`] bytes of stack. The catalog is
/// shared across statements; this iterator does not execute them or apply their DDL.
pub struct Analyses<'sql, 'catalog> {
    sql: &'sql str,
    catalog: &'catalog dyn Catalog,
    options: AnalyzeOptions,
    statements: Statements<'sql>,
    done: bool,
}

impl std::fmt::Debug for Analyses<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Analyses")
            .field("sql", &self.sql)
            .field("options", &self.options)
            .field("statements", &self.statements)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl<'sql, 'catalog> Analyses<'sql, 'catalog> {
    pub(crate) fn new(
        sql: &'sql str,
        catalog: &'catalog dyn Catalog,
        options: AnalyzeOptions,
    ) -> Self {
        Analyses {
            sql,
            catalog,
            options,
            statements: crate::parse_statements(sql),
            done: false,
        }
    }

    /// Parses and analyzes the next statement, returning `None` once the iterator has stopped.
    pub fn next_analysis(&mut self) -> Result<Option<Analysis>> {
        if self.done {
            return Ok(None);
        }
        self.done = true;
        let Some(statement) = self.statements.next_statement()? else {
            return Ok(None);
        };
        let analysis = crate::analyze_parsed(
            crate::ParsedIn::new(&statement, self.sql),
            self.catalog,
            &self.options,
        )?;
        self.done = false;
        Ok(Some(analysis))
    }

    /// Returns the parser's byte offset, which advances even if that statement fails analysis.
    pub fn resume_offset(&self) -> usize {
        self.statements.resume_offset()
    }

    /// Reports whether parsing reached input end, independently of analysis success.
    pub fn at_end_of_input(&self) -> bool {
        self.statements.at_end_of_input()
    }
}

impl Iterator for Analyses<'_, '_> {
    type Item = Result<Analysis>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_analysis().transpose()
    }
}

impl std::iter::FusedIterator for Analyses<'_, '_> {}
