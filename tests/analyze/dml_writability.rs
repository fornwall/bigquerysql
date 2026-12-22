use crate::schema::table;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};

fn unwritable(column: Column) -> Column {
    Column {
        is_writable: false,
        ..column
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "stamped",
            vec![
                Column::new("a", Type::Int64),
                unwritable(Column::pseudo("_PARTITIONTIME", Type::Timestamp)),
            ],
        ))
        .with_table(table("source", "a INT64"))
        .with_table(SimpleTable::new(
            "generated",
            vec![
                Column::new("a", Type::Int64),
                unwritable(Column::new("computed", Type::Int64)),
                Column::new("b", Type::Int64),
            ],
        ))
        .with_table(table("source_pair", "a INT64, b INT64"))
        .with_table(SimpleTable::new(
            "locked",
            vec![unwritable(Column::new("computed", Type::Int64))],
        ))
        .with_table(SimpleTable::new(
            "open",
            vec![
                Column::new("a", Type::Int64),
                Column::pseudo("_OPEN", Type::Int64),
            ],
        ))
        .with_table(SimpleTable::new(
            "p",
            vec![
                Column::new("a", Type::Int64),
                Column::new("b", Type::String),
                Column::new(
                    "arr",
                    Type::Array(
                        Type::Struct(vec![StructField::named("x", Type::Int64)].into()).into(),
                    ),
                ),
                Column::pseudo("_PARTITIONTIME", Type::Timestamp),
                unwritable(Column::pseudo("_PARTITIONDATE", Type::Date)),
            ],
        ))
}
