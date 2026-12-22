use crate::analyzer::{Analyzer, wrap_in_filter};
use crate::ast;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::error::{Error, Result};
use crate::resolved as r;

/// The table that `CLONE` or `COPY` creates a table from.
#[derive(Clone, Copy)]
pub(super) struct CloneOrCopySource<'a> {
    pub(super) keyword: &'static str,
    path: &'a ast::PathExpression,
    for_system_time: Option<&'a ast::ForVersionClause>,
    where_clause: Option<&'a ast::WhereClause>,
}

impl<'a> From<&'a ast::CloneDataSource> for CloneOrCopySource<'a> {
    fn from(source: &'a ast::CloneDataSource) -> Self {
        CloneOrCopySource {
            keyword: "CLONE",
            path: &source.path,
            for_system_time: source.for_system_time.as_ref(),
            where_clause: source.where_clause.as_ref(),
        }
    }
}

impl<'a> CloneOrCopySource<'a> {
    pub(super) fn of(stmt: &'a ast::CreateTableStatement) -> Option<Self> {
        let copy = || {
            stmt.copy_from.as_ref().map(|source| CloneOrCopySource {
                keyword: "COPY",
                path: &source.path,
                for_system_time: source.for_system_time.as_ref(),
                where_clause: source.where_clause.as_ref(),
            })
        };
        stmt.clone_from.as_ref().map(Self::from).or_else(copy)
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_ddl_snapshot_expression(
        &mut self,
        for_system_time: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        let scope = crate::analyzer::Scope::default().correlated_by(self.correlation.clone());
        self.resolve_expr_in_clause(
            "FOR SYSTEM_TIME AS OF clause",
            &for_system_time.expr,
            &scope,
        )
    }

    pub(super) fn source_snapshot(
        &mut self,
        source: CloneOrCopySource<'_>,
    ) -> Result<Option<r::Expr>> {
        let Some(for_system_time) = source.for_system_time else {
            return Ok(None);
        };
        let resolved = self.resolve_ddl_snapshot_expression(for_system_time)?;
        self.read_table_snapshot_before_type(
            source.path,
            &resolved,
            crate::catalog::SnapshotChecks::TimeAndTable,
        )?;
        Ok(Some(resolved))
    }

    /// Resolves the scan of `source`, whose [`source_snapshot`](Self::source_snapshot) is
    /// `snapshot`.
    pub(super) fn resolve_clone_or_copy_source(
        &mut self,
        source: CloneOrCopySource<'_>,
        snapshot: Option<r::Expr>,
    ) -> Result<r::Scan> {
        if source.where_clause.is_some() {
            self.deferred_errors.defer(
                ErrorPriority::CloneOrCopyFromPartition,
                format!(
                    "CREATE TABLE {} from partition not supported",
                    source.keyword
                ),
            );
        }
        let (mut table_scan, scope) = self.scan_table_operand(source.path, None)?;
        self.read_view_body(source.path, &*table_scan.table)?;
        if let Some((for_system_time, resolved)) = source.for_system_time.zip(snapshot) {
            table_scan.for_system_time_expr = Some(Box::new(
                self.table_snapshot_as_timestamp(resolved, for_system_time.expr.span())?,
            ));
        }
        let scan = r::Scan::Table(Box::new(table_scan));
        let Some(where_clause) = source.where_clause else {
            return Ok(scan);
        };
        let resolved = self.resolve_expr_in_clause("WHERE clause", &where_clause.expr, &scope)?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", where_clause.expr.span())?;
        Ok(wrap_in_filter(scan, predicate))
    }

    /// Reports a catalog failure to look up the table to create, which need not exist.
    pub(super) fn report_lookup_failure(&self, name: &ast::PathExpression) -> Result<()> {
        let names = crate::analyzer::name_strs(name);
        crate::analyzer::catalog_hit(self.catalog.find_table(&names), Some(name.span))
            .map_err(|error| error.with_object_path(names.iter().copied()))?;
        Ok(())
    }
}

pub(super) fn reject_conflicting_sources(stmt: &ast::CreateTableStatement) -> Result<()> {
    let like = stmt.like_path.is_some();
    let clone = stmt.clone_from.is_some();
    let copy = stmt.copy_from.is_some();
    for (conflict, clauses) in [
        (clone && like, "CLONE and LIKE"),
        (copy && like, "COPY and LIKE"),
        (copy && clone, "COPY and CLONE"),
    ] {
        if conflict {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                format!("{clauses} cannot both be used for CREATE TABLE"),
            ));
        }
    }
    let Some(source) = CloneOrCopySource::of(stmt) else {
        return Ok(());
    };
    for (span, clause) in [
        (stmt.query.as_ref().map(|q| q.span), "AS SELECT"),
        (stmt.partition_by.as_ref().map(|p| p.span), "PARTITION BY"),
        (stmt.cluster_by.as_ref().map(|c| c.span), "CLUSTER BY"),
    ] {
        if span.is_some() {
            return Err(Error::invalid_clause(
                span,
                format!(
                    "CREATE TABLE {} cannot be used together with {clause}",
                    source.keyword
                ),
            ));
        }
    }
    Ok(())
}
