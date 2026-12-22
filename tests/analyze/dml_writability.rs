use crate::schema::table;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};

pub(crate) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "stamped",
            vec![
                Column::new("a", Type::Int64),
                Column::pseudo("_PARTITIONTIME", Type::Timestamp).with_writable(false),
            ],
        ))
        .with_table(table("source", "a INT64"))
        .with_table(SimpleTable::new(
            "generated",
            vec![
                Column::new("a", Type::Int64),
                Column::new("computed", Type::Int64).with_writable(false),
                Column::new("b", Type::Int64),
            ],
        ))
        .with_table(table("source_pair", "a INT64, b INT64"))
        .with_table(SimpleTable::new(
            "locked",
            vec![Column::new("computed", Type::Int64).with_writable(false)],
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
                Column::pseudo("_PARTITIONDATE", Type::Date).with_writable(false),
            ],
        ))
        .with_table(SimpleTable::new(
            "to_default",
            vec![
                Column::new("a", Type::Int64)
                    .with_writable(false)
                    .with_update_unwritable_to_default(true),
            ],
        ))
}
