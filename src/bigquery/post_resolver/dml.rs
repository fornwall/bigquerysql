use crate::bigquery::ddl_pseudo_column::write_is_rejected_after_resolution;
use crate::error::{Error, Result};
use crate::resolved as r;

pub(super) fn column_writes(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::Insert(insert) => {
            insert_columns(&insert.table_scan, &insert.insert_column_list, "statement")
        }
        r::Statement::Update(update) => {
            update_columns(&update.table_scan, &update.update_item_list)
        }
        r::Statement::Merge(merge) => {
            for clause in &merge.when_clause_list {
                update_columns(&merge.table_scan, &clause.update_item_list)?;
            }
            for clause in &merge.when_clause_list {
                insert_columns(&merge.table_scan, &clause.insert_column_list, "clause")?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn rejected_column<'a>(
    scan: &'a r::TableScan,
    column: &r::ResolvedColumn,
) -> Option<&'a crate::Column> {
    scan.column_list
        .iter()
        .position(|scanned| scanned.id == column.id)
        .map(|position| &scan.table.columns()[scan.column_index_list[position]])
        .filter(|column| write_is_rejected_after_resolution(column))
}

fn insert_columns(scan: &r::TableScan, columns: &[r::ResolvedColumn], clause: &str) -> Result<()> {
    for column in columns {
        if rejected_column(scan, column).is_some() {
            return Err(Error::product_restriction(
                None,
                format!("Unsupported column '_PARTITIONDATE' in INSERT {clause}."),
            ));
        }
    }
    Ok(())
}

fn update_columns(scan: &r::TableScan, items: &[r::UpdateItem]) -> Result<()> {
    for item in items {
        if let r::Expr::ColumnRef { column, .. } = &item.target
            && rejected_column(scan, column).is_some()
        {
            return Err(Error::product_restriction(
                None,
                "Unsupported column in UPDATE statement.",
            ));
        }
    }
    Ok(())
}
