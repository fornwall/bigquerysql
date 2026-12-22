use crate::bigquery::ddl_pseudo_column::is_unwritable_partition_date;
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

fn is_partition_date(scan: &r::TableScan, column: &r::ResolvedColumn) -> bool {
    let mut columns = scan.column_list.iter().zip(&scan.column_index_list);
    columns.any(|(scanned, index)| {
        scanned.id == column.id && is_unwritable_partition_date(&scan.table.columns()[*index])
    })
}

fn insert_columns(scan: &r::TableScan, columns: &[r::ResolvedColumn], clause: &str) -> Result<()> {
    for column in columns {
        if is_partition_date(scan, column) {
            return Err(Error::bigquery_restriction(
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
            && is_partition_date(scan, column)
        {
            return Err(Error::bigquery_restriction(
                None,
                "Unsupported column in UPDATE statement.",
            ));
        }
    }
    Ok(())
}
