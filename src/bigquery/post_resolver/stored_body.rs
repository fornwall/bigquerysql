use super::*;
use crate::catalog::StoredBodyRead;

pub(super) fn read_stored_bodies(
    stmt: &r::Statement,
    catalog: &dyn crate::catalog::Catalog,
) -> Result<()> {
    match stmt {
        S::CreateSnapshotTable(_) => return Ok(()),
        S::CreateTable(create) if super::is_clone_or_copy(create) => return Ok(()),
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
