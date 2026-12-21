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

/// A dry run says `No support for value tables that are not of type struct. Type is INT64`
/// instead; this is the message of an executed query.
pub(super) fn value_table_of_a_non_struct(stmt: &r::Statement) -> Result<()> {
    match result_columns(stmt) {
        Some(([output], true)) if !matches!(output.column.ty, Type::Struct(_)) => reject(format!(
            "Only value tables of type struct are supported but result type is {}",
            output.column.ty.short_type_name()
        )),
        _ => Ok(()),
    }
}
