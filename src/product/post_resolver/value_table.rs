use super::*;

pub(super) fn query_value_table_element_type(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Query(query) = stmt else {
        return Ok(());
    };
    let [output] = &query.output_columns[..] else {
        return Ok(());
    };
    if !query.is_value_table || matches!(output.column.ty, Type::Struct(_)) {
        return Ok(());
    }
    let ty = output.column.ty.short_type_name();
    reject(format!(
        "Only value tables of type struct are supported but result type is {ty}"
    ))
}
