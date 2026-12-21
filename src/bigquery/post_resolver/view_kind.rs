use super::*;

/// BigQuery resolves a recursive or temporary view's body and then rejects the view, after
/// the body's sampling methods and path modes but before any option value, partitioning or
/// output name; a recursive view's rejection comes first.
pub(super) fn unsupported_view_kind(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateView(view) if view.base.recursive => {
            reject("CREATE RECURSIVE VIEW is not supported.")
        }
        r::Statement::CreateMaterializedView(view) if view.base.recursive => {
            reject("CREATE MATERIALIZED RECURSIVE VIEW is not supported.")
        }
        r::Statement::CreateView(view) if view.base.create_scope == r::CreateScope::CreateTemp => {
            reject("CREATE TEMP VIEW is unsupported")
        }
        _ => Ok(()),
    }
}
