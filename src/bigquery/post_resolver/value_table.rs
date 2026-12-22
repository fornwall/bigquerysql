use super::*;

/// The result columns of a query, or of the query whose result EXPORT DATA writes, and whether
/// they are a value table.
pub(super) fn result_columns(stmt: &r::Statement) -> Option<(&[r::OutputColumn], bool)> {
    match stmt {
        r::Statement::Query(query) => Some((&query.output_columns, query.is_value_table)),
        r::Statement::ExportData(export) => {
            Some((&export.output_column_list, export.is_value_table))
        }
        _ => None,
    }
}

/// The message for a query is that of its execution: a dry run answers it as EXPORT DATA.
pub(super) fn value_table_of_a_non_struct(stmt: &r::Statement) -> Result<()> {
    let ty = match result_columns(stmt) {
        Some(([output], true)) if !matches!(output.column.ty, Type::Struct(_)) => {
            output.column.ty.short_type_name()
        }
        _ => return Ok(()),
    };
    Err(invalid!(
        "{}",
        if matches!(stmt, r::Statement::ExportData(_)) {
            format!("No support for value tables that are not of type struct. Type is {ty}")
        } else {
            format!("Only value tables of type struct are supported but result type is {ty}")
        }
    ))
}
