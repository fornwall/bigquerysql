//! What a stored body may name, and what the bodies that a statement reads hold.

use super::*;
use crate::catalog::StoredBodyRead;
use std::collections::BTreeSet;

/// Has the catalog analyze the stored views and functions that `stmt` reads.
pub(super) fn read(stmt: &r::Statement, catalog: &dyn crate::catalog::Catalog) -> Result<()> {
    match stmt {
        S::CreateSnapshotTable(_) => return Ok(()),
        S::CreateTable(create) if create.copied_table().is_some() => return Ok(()),
        _ => {}
    }
    for node in stmt.descendants() {
        match node {
            Node::Scan(r::Scan::Table(scan)) if scan.table.kind.is_view() => {
                catalog.read_stored_body(StoredBodyRead::View(&*scan.table))?;
            }
            Node::Expr(r::Expr::FunctionCall {
                function: Function::UserDefined(function),
                ..
            }) => {
                catalog.read_stored_body(StoredBodyRead::Function(&**function))?;
            }
            Node::Scan(r::Scan::Tvf(tvf)) => {
                if let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf {
                    catalog.read_stored_body(StoredBodyRead::TableFunction(&**function))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Refuses a variable in a stored body, and a system variable in any function.
pub(super) fn variable(stmt: &r::Statement) -> Result<()> {
    let place = match stmt {
        S::CreateView(_) | S::CreateTableFunction(_) => String::new(),
        S::CreateFunction(function) if function.is_temp => {
            (function.name_path.last()).map_or_default(|name| format!("; in function {name}"))
        }
        S::CreateFunction(_) => String::new(),
        _ => return Ok(()),
    };
    for node in nodes_except_options(Node::Statement(stmt)) {
        match node.as_expr() {
            Some(r::Expr::SystemVariable { name, .. }) => {
                reject!("Invalid reference to system variable @@{name}{place}")
            }
            Some(r::Expr::Constant { constant }) => {
                let name = &constant.name;
                return Err(Error::analysis(
                    AnalysisKind::ScriptStepRestriction,
                    format!("Invalid reference to script variable {name}{place}"),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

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
pub(super) fn temporary_objects(stmt: &r::Statement) -> Result<()> {
    let object = match stmt {
        S::CreateView(view) if !view.base.is_temp => "view",
        S::CreateMaterializedView(_) => "materialized view",
        S::CreateFunction(function) if !function.is_temp => "function",
        S::CreateTableFunction(_) => "table function",
        _ => return Ok(()),
    };
    let mut named = TemporaryObjects::default();
    for node in stmt.descendants() {
        if let Some(r::Scan::Table(scan)) = node.as_scan()
            && scan.table.is_temporary
        {
            named.tables.insert(scan.path.to_string());
        } else if let Some(function) = node.as_expr().and_then(r::Expr::user_defined_function)
            && function.is_temporary
        {
            named.functions.insert(function.name_path.join("."));
        }
    }
    named.error(object).map_or(Ok(()), Err)
}
