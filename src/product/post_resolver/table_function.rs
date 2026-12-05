use super::*;
use crate::ascii::NameSet;

pub(super) fn a_duplicate_output_column(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateTableFunction(function) = stmt else {
        return Ok(());
    };
    if function.create_scope == r::CreateScope::CreateTemp
        || function.has_explicit_return_schema
        || function.is_value_table
    {
        return Ok(());
    }
    let mut seen = NameSet::default();
    let columns = &function.output_column_list;
    if let Some(column) = columns.iter().find(|column| !seen.insert(&column.name)) {
        return refuse(format!(
            "Table valued function has a duplicate column: {}",
            column.name
        ));
    }
    Ok(())
}
