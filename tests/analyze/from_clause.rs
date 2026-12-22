use crate::schema::table;
use bigquerysql::SimpleCatalog;

pub(crate) fn catalog() -> SimpleCatalog {
    super::catalog()
        .with_table(table("ints", "value INT64").value_table())
        .with_table(table("pairs", "value STRUCT<a INT64, b STRING>").value_table())
}
