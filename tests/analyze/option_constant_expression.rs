use super::{assert_cases, catalog, tree, udf_stub::StubFunction};
use bigquerysql::{SimpleCatalog, Type, catalog::UserDefinedFunctionSignature};

#[test]
fn a_udf_call_is_refused_by_name_whatever_its_volatility() {
    let udf = |name: &str, volatile| {
        StubFunction::new(
            [name],
            vec![UserDefinedFunctionSignature {
                arguments: Vec::new(),
                result_type: Type::String,
            }],
        )
        .volatile(volatile)
    };
    let catalog = SimpleCatalog::new()
        .with_function(udf("sq_option_deterministic", false))
        .with_function(udf("sq_option_volatile", true));

    assert_cases(
        |sql| tree(&catalog, sql),
        "
        CREATE TABLE opt_udf (a INT64) OPTIONS(description = sq_option_deterministic())
          Found unsupported function call 'sq_option_deterministic'; failed to evaluate 'description' in table OPTIONS
        CREATE TABLE opt_udf (a INT64) OPTIONS(description = sq_option_volatile())
          Found unsupported function call 'sq_option_volatile'; failed to evaluate 'description' in table OPTIONS
        ",
    );
}

#[test]
fn no_query_rule_reaches_an_option_value() {
    // A query rule makes each value an error in a SELECT.
    const VALUES: &[&str] = &[
        "COLLATE('a', 'binary')",
        "IF(ARRAY_INCLUDES([1], 1), 'a', 'b')",
        "IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([1.0, 2.0]), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([STRUCT(1 AS a)]), 'a', 'b')",
        "IF(SAFE.ASCII(b'a') = 97, 'a', 'b')",
        "IF(SAFE.JSON_VALUE('{\"a\":1}', '$.a') = '1', 'a', 'b')",
        "IF(COLLATE('a', 'und:ci') IS DISTINCT FROM 'b', 'a', 'b')",
    ];
    const SITES: &[&str] = &[
        "ALTER TABLE KeyValue ADD COLUMN zq_c STRING OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value (c STRING OPTIONS(description = VALUE))",
        "CREATE TABLE opt_value (c STRING) OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue SET OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS(description = VALUE)",
        "CREATE VIEW opt_view OPTIONS(description = VALUE) AS SELECT 1 AS x",
        "CREATE VIEW opt_view (x OPTIONS(description = VALUE)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW opt_mv OPTIONS(description = VALUE) AS SELECT Key FROM KeyValue",
        "CREATE SCHEMA opt_schema OPTIONS(description = VALUE)",
        "ALTER SCHEMA opt_schema SET OPTIONS(description = VALUE)",
        "CREATE FUNCTION opt_function() AS (1) OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value OPTIONS(description = VALUE) AS SELECT 1 AS x",
    ];
    for site in SITES {
        for value in VALUES {
            let sql = site.replace("VALUE", value);
            tree(&catalog(), &sql).unwrap_or_else(|error| panic!("`{sql}`: {error}"));
        }
    }
}
