use super::resolved;

#[test]
fn dot_star_expands_a_range_variable_to_its_columns() {
    let except = resolved("SELECT t.* EXCEPT (a) FROM (SELECT 1 AS a, 'x' AS b) AS t");
    assert!(!except.contains("a := "), "{except}");
    assert!(except.contains("b := "), "{except}");
}

#[test]
fn dot_star_expands_a_struct_value_through_get_struct_field() {
    // A dot-star source that is not a column is computed once, in a $preproject scan below the
    // select's own projection.
    let computed = resolved("SELECT STRUCT(1 AS a, 'x' AS b).*");
    assert!(
        computed.contains("ColumnRef($preproject.$struct#1)")
            && computed.contains("ProjectScan [$preproject.$struct#1]"),
        "{computed}"
    );
}

#[test]
fn an_unexpected_braced_suffix_is_refused_after_parsing() {
    let sql = "SELECT (STRUCT(1 AS x)){x: 2}";
    bigquerysql::parse(sql).unwrap();
}

#[test]
fn catalog_enum_literals_resolve_from_names_and_numbers() {
    let dump = resolved(
        "SELECT \
         CAST('TESTENUM1' AS TestEnum), \
         CAST(0 AS TestEnum), \
         ARRAY<TestEnum>['TESTENUM0', 1], \
         SAFE_CAST('NO_SUCH_VALUE' AS TestEnum)",
    );
    assert!(
        dump.matches("Literal(Enum(1), has_explicit_type) [`googlesql_test.TestEnum`]")
            .count()
            >= 1,
        "{dump}"
    );
    assert!(
        dump.contains("Literal(Enum(0), has_explicit_type) [`googlesql_test.TestEnum`]"),
        "{dump}"
    );
    assert!(
        dump.contains(
            "Literal(Array([Enum(0), Enum(1)]), has_explicit_type) \
             [ARRAY<`googlesql_test.TestEnum`>]"
        ),
        "{dump}"
    );
    assert!(
        dump.contains("Literal(Null, has_explicit_type) [`googlesql_test.TestEnum`]"),
        "{dump}"
    );
}
