use super::*;

pub(super) fn stored_body_reading_a_temporary_table(stmt: &r::Statement) -> Result<()> {
    use r::CreateScope::CreateDefaultScope;
    let object = match stmt {
        r::Statement::CreateView(view) if view.base.create_scope == CreateDefaultScope => "view",
        r::Statement::CreateMaterializedView(_) => "materialized view",
        r::Statement::CreateFunction(function) if function.create_scope == CreateDefaultScope => {
            "function"
        }
        r::Statement::CreateTableFunction(function)
            if function.create_scope == CreateDefaultScope =>
        {
            "table function"
        }
        _ => return Ok(()),
    };
    let mut nodes = r::visit::Node::Statement(stmt).descendants();
    reject_if(nodes.find_map(|node| match node.as_scan() {
        Some(r::Scan::Table(scan)) if scan.table.is_temporary() => Some(format!(
            "Standard SQL {object} cannot reference temporary tables/views: \"{}\"",
            scan.written_path
        )),
        _ => None,
    }))
}
