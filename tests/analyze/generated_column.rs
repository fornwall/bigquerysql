use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

/// The table that the cases were measured against, with the columns they read.
pub(crate) fn catalog() -> SimpleCatalog {
    let columns = vec![
        Column::new("c_string", Type::String),
        Column::new("c_int64", Type::Int64),
        Column::pseudo("_PARTITIONTIME", Type::Timestamp),
    ];
    SimpleCatalog::new()
        .with_table(SimpleTable::new("sweep", columns))
        .with_table_alias(&["sq_scratch", "sweep"], "sweep")
}
