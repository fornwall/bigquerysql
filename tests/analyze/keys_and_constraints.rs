use crate::schema::table;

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
