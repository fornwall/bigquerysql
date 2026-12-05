use super::*;

/// BigQuery resolves a recursive view's body and then refuses the view, after the body's
/// sampling methods and path modes but before any option value, partitioning or output name.
pub(super) fn recursive_view(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateView(view) if view.base.recursive => {
            refuse("CREATE RECURSIVE VIEW is not supported.")
        }
        r::Statement::CreateMaterializedView(view) if view.base.recursive => {
            refuse("CREATE MATERIALIZED RECURSIVE VIEW is not supported.")
        }
        _ => Ok(()),
    }
}
