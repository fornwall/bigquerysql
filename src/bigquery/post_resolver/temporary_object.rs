use super::*;
use std::collections::BTreeSet;

/// The temporary objects that the body of a view or function names. BigQuery stores no such body.
#[derive(Default)]
pub(crate) struct TemporaryObjects {
    pub(crate) tables: BTreeSet<String>,
    pub(crate) functions: BTreeSet<String>,
}

impl TemporaryObjects {
    /// The error that BigQuery gives for the body of `object`, such as a `materialized view`.
    pub(crate) fn error(&self, object: &str) -> Option<Error> {
        let (kind, names) = if !self.tables.is_empty() {
            ("tables/views", &self.tables)
        } else if !self.functions.is_empty() {
            ("functions/procedures", &self.functions)
        } else {
            return None;
        };
        let names: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
        let names = names.join(", ");
        Some(invalid!(
            "Standard SQL {object} cannot reference temporary {kind}: {names}"
        ))
    }
}

/// Refuses a body that names temporary objects. One with an `ANY TYPE` argument is not in the tree,
/// and the analyzer defers its error.
pub(super) fn stored_body(stmt: &r::Statement) -> Result<()> {
    let object = match stmt {
        r::Statement::CreateView(view) if !view.base.is_temp => "view",
        r::Statement::CreateMaterializedView(_) => "materialized view",
        r::Statement::CreateFunction(function) if !function.is_temp => "function",
        r::Statement::CreateTableFunction(_) => "table function",
        _ => return Ok(()),
    };
    let mut named = TemporaryObjects::default();
    for node in r::visit::Node::Statement(stmt).descendants() {
        if let Some(r::Scan::Table(scan)) = node.as_scan()
            && scan.table.is_temporary
        {
            named.tables.insert(scan.path.to_string());
        } else if let Some(function) = node.as_expr().and_then(r::Expr::user_defined_function)
            && function.is_temporary()
        {
            named.functions.insert(function.name_path().join("."));
        }
    }
    named.error(object).map_or(Ok(()), Err)
}
