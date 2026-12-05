use super::*;

pub(super) fn file_format_and_table_format(stmt: &r::Statement) -> Result<()> {
    let options = match stmt {
        r::Statement::AlterTableSetOptions(alter) => &alter.option_list,
        _ => match TableCreation::of(stmt).map(TableCreation::base) {
            Some(base) if base.connection.is_none() => &base.option_list,
            _ => return Ok(()),
        },
    };
    for refused in ["file_format", "table_format"] {
        if names_it(options, refused) {
            return refuse(format!("{refused} is not supported"));
        }
    }
    Ok(())
}
