use super::*;
use crate::product::temporary_table::StoredBody;

fn stored_body(stmt: &r::Statement) -> Option<StoredBody> {
    match stmt {
        r::Statement::CreateView(view)
            if view.base.create_scope == r::CreateScope::CreateDefaultScope =>
        {
            Some(StoredBody::View)
        }
        r::Statement::CreateMaterializedView(_) => Some(StoredBody::MaterializedView),
        r::Statement::CreateFunction(function)
            if function.create_scope == r::CreateScope::CreateDefaultScope =>
        {
            Some(StoredBody::Function)
        }
        r::Statement::CreateTableFunction(function)
            if function.create_scope == r::CreateScope::CreateDefaultScope =>
        {
            Some(StoredBody::TableFunction)
        }
        _ => None,
    }
}

pub(super) fn a_stored_body_reading_a_temporary_table(stmt: &r::Statement) -> Result<()> {
    let Some(body) = stored_body(stmt) else {
        return Ok(());
    };
    let temporary = r::visit::Node::Statement(stmt)
        .descendants()
        .find_map(|node| match node.as_scan() {
            Some(r::Scan::Table(scan)) if scan.table.is_temporary() => Some(scan),
            _ => None,
        });
    match temporary {
        Some(scan) => refuse(body.reads_a_temporary_table(&scan.written_path)),
        None => Ok(()),
    }
}
