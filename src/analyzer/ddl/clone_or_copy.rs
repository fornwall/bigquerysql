use crate::analyzer::time_travel::{AcceptedSnapshot, check_snapshot_type};
use crate::analyzer::{Analyzer, range_variable_name};
use crate::ast;
use crate::bigquery::deferred_errors::Before;
use crate::error::Result;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(super) fn source_snapshot(
        &mut self,
        source: &ast::TableDataSource,
    ) -> Result<Option<AcceptedSnapshot>> {
        let clause = source.for_system_time.as_ref();
        clause
            .map(|clause| self.find_snapshot_before_type(&source.path, clause))
            .transpose()
    }

    /// Resolves the scan of `source`, whose [`source_snapshot`](Self::source_snapshot) is
    /// `snapshot`. BigQuery refuses the filter that is to choose its partitions.
    pub(super) fn resolve_clone_or_copy_source(
        &mut self,
        source: &ast::TableDataSource,
        snapshot: Option<AcceptedSnapshot>,
    ) -> Result<Box<r::TableScan>> {
        let (mut table_scan, names) = self.scan_table_at(&source.path, None, snapshot.as_ref())?;
        self.read_view_body(&source.path, &*table_scan.table)?;
        if let Some((for_system_time, snapshot)) = source.for_system_time.as_ref().zip(snapshot) {
            check_snapshot_type(&snapshot.expression, for_system_time.expr.span())?;
            table_scan.for_system_time_expr = Some(Box::new(self.snapshot_time(snapshot)));
        }
        if let Some(where_clause) = &source.where_clause {
            let scope = self.operand_scope(Some(range_variable_name(None, &source.path)), names);
            let predicate = self.resolve_expr_in("WHERE clause", &where_clause.expr, &scope)?;
            self.coerce_to_bool(predicate, "WHERE clause", where_clause.expr.span())?;
            let clause = source.keyword();
            self.deferred_errors.defer(
                Before::Query,
                invalid!("CREATE TABLE {clause} from partition not supported"),
            );
        }
        Ok(Box::new(table_scan))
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
    let Some(source) = stmt.clone_or_copy_source() else {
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
                source.keyword()
            );
        }
    }
    Ok(())
}
