use crate::schema::table;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

pub(crate) fn catalog() -> SimpleCatalog {
    super::catalog()
        .with_table(table("self_ref", "x INT64").with_primary_key(vec![0]))
        .with_table(table("no_stated_key", "x INT64"))
        .with_table(SimpleTable::new(
            "narrow",
            vec![Column::new("u64", Type::Uint64)],
        ))
}

#[test]
#[should_panic(expected = "a stated primary key has at least one column")]
fn simple_table_refuses_an_empty_primary_key() {
    let _ = table("t", "a INT64").with_primary_key(vec![]);
}

#[test]
#[should_panic(expected = "primary key offset out of range")]
fn simple_table_refuses_a_primary_key_offset_past_its_columns() {
    let _ = table("t", "a INT64").with_primary_key(vec![1]);
}

#[test]
#[should_panic(expected = "primary key names a column twice")]
fn simple_table_refuses_a_primary_key_naming_a_column_twice() {
    let _ = table("t", "a INT64").with_primary_key(vec![0, 0]);
}
