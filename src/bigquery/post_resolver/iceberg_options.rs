use super::*;

pub(super) fn file_format_and_table_format(stmt: &r::Statement) -> Result<()> {
    let options = match stmt {
        r::Statement::AlterTableSetOptions(alter) => &alter.option_list,
        _ => match created_table(stmt) {
            Some(table) if table.connection.is_none() => &table.option_list,
            _ => return Ok(()),
        },
    };
    for rejected in ["file_format", "table_format"] {
        if has_option(options, rejected) {
            return reject(format!("{rejected} is not supported"));
        }
    }
    Ok(())
}
