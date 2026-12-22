use crate::schema::table;
use bigquerysql::SimpleCatalog;

pub(crate) fn catalog() -> SimpleCatalog {
    let ci = "v FLOAT64, s STRING COLLATE 'und:ci', arr ARRAY<STRING COLLATE 'und:ci'>";
    super::catalog()
        .with_table(table("m", "a INT64"))
        .with_table(table("plain", "v FLOAT64, s STRING"))
        .with_table(table("ci", ci))
}
