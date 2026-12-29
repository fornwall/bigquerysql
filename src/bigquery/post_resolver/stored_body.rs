use crate::catalog::{StoredBodyRead, TableKind};
use crate::error::Result;
use crate::function::Function;
use crate::resolved as r;
use crate::resolved::visit::{Node, Visitable};

pub(super) fn read_stored_bodies(
    stmt: &r::Statement,
    catalog: &dyn crate::catalog::Catalog,
) -> Result<()> {
    match stmt {
        r::Statement::CreateSnapshotTable(_) => return Ok(()),
        r::Statement::CreateTable(create) if super::is_clone_or_copy(create) => return Ok(()),
        _ => {}
    }
    for node in stmt.descendants() {
        match node {
            Node::Scan(r::Scan::Table(scan)) if scan.table.kind == TableKind::View => {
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
