use super::tree;
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type};

#[test]
fn a_float64_literal_to_a_catalog_float32_is_unsupported() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "floats",
        vec![Column::new("f", Type::Float32)],
    ));
    for sql in [
        "SELECT f = 1.5 FROM floats",
        "INSERT INTO floats VALUES (1.5)",
        "UPDATE floats SET f = 1.5 WHERE true",
        "SELECT IF(true, f, 1.5) FROM floats",
        "SELECT [f, 1.5] FROM floats",
        "SELECT f FROM floats UNION ALL SELECT 1.5",
    ] {
        assert_eq!(
            tree(&catalog, sql).unwrap_err().to_string(),
            "unsupported: coercing a FLOAT64 literal to FLOAT32 (FLOAT32 is not a BigQuery type; \
             only a catalog column can have it)",
        );
    }
}
