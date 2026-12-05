use crate::catalog::{StoredBodyRead, TableKind};
use crate::error::Result;
use crate::resolved as r;
use crate::resolved::visit::{Node, Visitable};

pub(super) fn a_stored_body_the_statement_reads(
    stmt: &r::Statement,
    catalog: Option<&dyn crate::catalog::Catalog>,
) -> Result<()> {
    let Some(catalog) = catalog else {
        return Ok(());
    };
    if copies_its_source(stmt) {
        return Ok(());
    }
    for node in stmt.descendants() {
        match node {
            Node::Scan(r::Scan::Table(scan)) if scan.table.kind() == Some(TableKind::View) => {
                catalog.read_stored_body(StoredBodyRead::View(&*scan.table))?;
            }
            Node::Expr(r::Expr::FunctionCall {
                function: crate::Function::UserDefined(function),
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

fn copies_its_source(stmt: &r::Statement) -> bool {
    match stmt {
        r::Statement::CreateSnapshotTable(_) => true,
        r::Statement::CreateTable(create) => {
            create.clone_from.is_some() || create.copy_from.is_some()
        }
        _ => false,
    }
}
