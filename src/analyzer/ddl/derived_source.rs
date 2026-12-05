use crate::analyzer::{Analyzer, ExprContext, wrap_in_filter};
use crate::ast;
use crate::error::{Error, Result};
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(super) fn note_a_partition_filtered_source(
        &mut self,
        derived_from: DerivedFrom,
        where_clause: Option<&ast::WhereClause>,
    ) {
        if where_clause.is_none() {
            return;
        }
        self.collected_rejections.note(
            RejectionPriority::CloneOrCopyFromPartition,
            format!(
                "CREATE TABLE {} from partition not supported",
                derived_from.word()
            ),
        );
    }

    pub(in crate::analyzer) fn resolve_ddl_snapshot_expression(
        &mut self,
        for_system_time: &ast::ForVersionClause,
    ) -> Result<r::Expr> {
        let scope = crate::analyzer::Scope::empty().correlated_by(self.correlation.clone());
        self.in_context(
            ExprContext::clause("FOR SYSTEM_TIME AS OF clause"),
            |analyzer| analyzer.resolve_expr(&for_system_time.expr, &scope),
        )
    }

    pub(super) fn a_derived_source_snapshot_bigquery_evaluates_first(
        &mut self,
        stmt: &ast::CreateTableStatement,
    ) -> Result<Option<r::Expr>> {
        let (path, for_system_time) = match (&stmt.clone_from, &stmt.copy_from) {
            (Some(clone), _) => (&clone.path, clone.for_system_time.as_ref()),
            (None, Some(copy)) => (&copy.path, copy.for_system_time.as_ref()),
            (None, None) => return Ok(None),
        };
        self.a_source_snapshot_bigquery_evaluates_first(path, for_system_time)
    }

    pub(super) fn a_source_snapshot_bigquery_evaluates_first(
        &mut self,
        path: &ast::PathExpression,
        for_system_time: Option<&ast::ForVersionClause>,
    ) -> Result<Option<r::Expr>> {
        let Some(for_system_time) = for_system_time else {
            return Ok(None);
        };
        let resolved = self.resolve_ddl_snapshot_expression(for_system_time)?;
        self.read_a_table_snapshot_before_its_type(
            path,
            &resolved,
            crate::catalog::SnapshotReading::TimeAndTable,
        )?;
        Ok(Some(resolved))
    }

    pub(super) fn resolve_clone_or_copy_source(
        &mut self,
        path: &ast::PathExpression,
        snapshot: Option<(&ast::ForVersionClause, r::Expr)>,
        where_clause: Option<&ast::WhereClause>,
    ) -> Result<r::Scan> {
        let (mut table_scan, scope) = self.scan_table_operand(path, None)?;
        self.read_the_view_named(path, &*table_scan.table)?;
        if let Some((for_system_time, resolved)) = snapshot {
            table_scan.for_system_time_expr = Some(Box::new(
                self.a_table_snapshot_read_as_a_timestamp(resolved, for_system_time.expr.span())?,
            ));
        }
        let scan = r::Scan::Table(Box::new(table_scan));
        let Some(where_clause) = where_clause else {
            return Ok(scan);
        };
        let resolved = self.in_context(ExprContext::clause("WHERE clause"), |analyzer| {
            analyzer.resolve_expr(&where_clause.expr, &scope)
        })?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", where_clause.expr.span())?;
        Ok(wrap_in_filter(scan, predicate))
    }

    pub(super) fn a_target_name_the_catalog_refuses(
        &self,
        name: &ast::PathExpression,
    ) -> Result<()> {
        let names = crate::analyzer::name_strs(name);
        crate::analyzer::catalog_hit(self.catalog.find_table(&names), Some(name.span))
            .map_err(|error| error.naming_the_unresolved_object_path(&names))?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum DerivedFrom {
    Clone,
    Copy,
}

impl DerivedFrom {
    fn word(self) -> &'static str {
        match self {
            Self::Clone => "CLONE",
            Self::Copy => "COPY",
        }
    }
}

pub(super) fn reject_conflicting_derived_sources(stmt: &ast::CreateTableStatement) -> Result<()> {
    for (present, message) in [
        (
            stmt.like_path.is_some() && stmt.clone_from.is_some(),
            "CLONE and LIKE cannot both be used for CREATE TABLE",
        ),
        (
            stmt.like_path.is_some() && stmt.copy_from.is_some(),
            "COPY and LIKE cannot both be used for CREATE TABLE",
        ),
        (
            stmt.clone_from.is_some() && stmt.copy_from.is_some(),
            "COPY and CLONE cannot both be used for CREATE TABLE",
        ),
    ] {
        if present {
            return Err(Error::invalid_clause(Some(stmt.span), message));
        }
    }
    let derived = match (&stmt.clone_from, &stmt.copy_from) {
        (Some(_), _) => DerivedFrom::Clone,
        (_, Some(_)) => DerivedFrom::Copy,
        (None, None) => return Ok(()),
    };
    let word = derived.word();
    for (at, clause) in [
        (stmt.query.as_ref().map(|q| q.span), "AS SELECT"),
        (stmt.partition_by.as_ref().map(|p| p.span), "PARTITION BY"),
        (stmt.cluster_by.as_ref().map(|c| c.span), "CLUSTER BY"),
    ] {
        if let Some(at) = at {
            return Err(Error::invalid_clause(
                Some(at),
                format!("CREATE TABLE {word} cannot be used together with {clause}"),
            ));
        }
    }
    Ok(())
}

pub(super) fn reject_a_column_list_beside(
    derived: DerivedFrom,
    stmt: &ast::CreateTableStatement,
    base: &r::CreateTableBase,
) -> Result<()> {
    if base.column_definition_list.is_empty() {
        return Ok(());
    }
    Err(Error::invalid_clause(
        stmt.elements.as_ref().map(|list| list.span),
        format!("CREATE TABLE {} cannot define column list", derived.word()),
    ))
}
