use super::*;

pub(super) fn stored_body_reading_a_temporary_table(stmt: &r::Statement) -> Result<()> {
    let object = match stmt {
        r::Statement::CreateView(view) if !view.base.is_temp => "view",
        r::Statement::CreateMaterializedView(_) => "materialized view",
        r::Statement::CreateFunction(function) if !function.is_temp => "function",
        r::Statement::CreateTableFunction(function) if !function.is_temp => "table function",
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
