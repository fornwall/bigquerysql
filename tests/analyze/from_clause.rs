use crate::schema::table;
use bigquerysql::{SimpleCatalog, SimpleTable};

pub(crate) fn catalog() -> SimpleCatalog {
    let value_table = |name, schema| SimpleTable {
        is_value_table: true,
        ..table(name, schema)
    };
    super::catalog()
        .with_table(value_table("ints", "value INT64"))
        .with_table(value_table("pairs", "value STRUCT<a INT64, b STRING>"))
}
