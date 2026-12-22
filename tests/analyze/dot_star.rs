use super::resolved;

#[test]
fn dot_star_expands_a_range_variable_to_its_columns() {
    let except = resolved("SELECT t.* EXCEPT (a) FROM (SELECT 1 AS a, 'x' AS b) AS t");
    assert!(!except.contains("name=a "), "{except}");
    assert!(except.contains("name=b "), "{except}");
}

#[test]
fn dot_star_expands_a_struct_value_through_get_struct_field() {
    // A dot-star source that is not a column is computed once, in a $preproject scan below the
    // select's own projection.
    let computed = resolved("SELECT STRUCT(1 AS a, 'x' AS b).*");
    assert!(
        computed.contains("ColumnRef($preproject.$struct#1 ")
            && computed.contains("ProjectScan column_list=[$preproject.$struct#1]"),
        "{computed}"
    );
}
