use crate::analyzer::time_travel::{AcceptedSnapshot, check_snapshot_type};
use crate::analyzer::{Analyzer, range_variable_name, wrap_in_filter};
use crate::ast;
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::tables_before_analysis::unsupported_version;
use crate::error::Result;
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
    pub(crate) fn resolve_ddl_snapshot_expression(
        &mut self,
        for_system_time: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        if let Some(error) = unsupported_version(for_system_time) {
            return Err(error);
        }
        let scope = self.scope_of(crate::analyzer::no_columns());
        self.resolve_expr_in(
            "FOR SYSTEM_TIME AS OF clause",
            &for_system_time.expr,
            &scope,
        )
    }

    pub(super) fn source_snapshot(
        &mut self,
        source: CloneOrCopySource<'_>,
    ) -> Result<Option<AcceptedSnapshot>> {
        let Some(for_system_time) = source.for_system_time else {
            return Ok(None);
        };
        let resolved = self.in_request_time_zone(|analyzer| {
            analyzer.resolve_ddl_snapshot_expression(for_system_time)
        })?;
        self.read_table_snapshot_before_type(
            source.path,
            resolved,
            crate::catalog::SnapshotChecks::TimeAndTable,
        )
        .map(Some)
    }

    /// Resolves the scan of `source`, whose [`source_snapshot`](Self::source_snapshot) is
    /// `snapshot`.
    pub(super) fn resolve_clone_or_copy_source(
        &mut self,
        source: CloneOrCopySource<'_>,
        snapshot: Option<AcceptedSnapshot>,
    ) -> Result<r::Scan> {
        if source.where_clause.is_some() {
            self.deferred_errors.defer(
                Before::Names,
                invalid!(
                    "CREATE TABLE {} from partition not supported",
                    source.keyword
                ),
            );
        }
        let (mut table_scan, names) = self.scan_table_at(source.path, None, snapshot.as_ref())?;
        self.read_view_body(source.path, &*table_scan.table)?;
        if let Some((for_system_time, snapshot)) = source.for_system_time.zip(snapshot) {
            check_snapshot_type(&snapshot.expression, for_system_time.expr.span())?;
            table_scan.for_system_time_expr = Some(Box::new(self.snapshot_time(snapshot)));
        }
        let scan = r::Scan::Table(Box::new(table_scan));
        let Some(where_clause) = source.where_clause else {
            return Ok(scan);
        };
        let table_name = source.path.names.last().map(ast::Identifier::as_str);
        let scope = self.operand_scope(Some(range_variable_name(None, table_name)), names);
        let resolved = self.resolve_expr_in("WHERE clause", &where_clause.expr, &scope)?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", where_clause.expr.span())?;
        Ok(wrap_in_filter(scan, predicate))
    }

    /// Reports a catalog failure to look up the table to create, which need not exist.
    pub(super) fn report_lookup_failure(&self, name: &ast::PathExpression) -> Result<()> {
        let names = name.name_strs();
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
            reject!(stmt.span, "{clauses} cannot both be used for CREATE TABLE");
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
            reject!(
                span,
                "CREATE TABLE {} cannot be used together with {clause}",
                source.keyword
            );
        }
    }
    Ok(())
}
