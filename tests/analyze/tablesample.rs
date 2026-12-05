use super::{assert_product_restrictions, assert_upstream_replies, catalog};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type, analyze_with};

#[test]
fn tablesample_size_and_partition_rules_are_upstreams() {
    assert_upstream_replies(&[
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1.5 ROWS)",
            "ERROR: ROWS expects an integer literal or parameter [at 1:37]",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (101 PERCENT)",
            "ERROR: PERCENT value must be in the range [0, 100] [at 1:37]",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT PARTITION BY x)",
            "ERROR: The TABLESAMPLE SYSTEM method does not support PARTITION BY. Remove \
             PARTITION BY, or use the TABLESAMPLE RESERVOIR method [at 1:47]",
        ),
    ]);
}

#[test]
fn tablesample_takes_parameters_for_its_size_and_seed() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("rows", Type::Uint32),
        ("repeat", Type::Int64),
        ("percent", Type::Float64),
    ]));
    // An integer parameter is a legal ROWS size and REPEATABLE seed, so only the method is refused.
    let refused = analyze_with(
        "SELECT x FROM t TABLESAMPLE RESERVOIR (@rows ROWS) REPEATABLE(@repeat)",
        &catalog(),
        &options,
    )
    .expect_err("BigQuery has neither the RESERVOIR method nor a REPEATABLE clause");
    assert_eq!(
        refused.bigquery_string(),
        "Unsupported sampling method RESERVOIR for TABLESAMPLE."
    );

    let dump = analyze_with(
        "SELECT x FROM t TABLESAMPLE SYSTEM (@percent PERCENT)",
        &catalog(),
        &options,
    )
    .expect("a DOUBLE parameter is a legal percentage")
    .statement()
    .debug_string();
    assert!(
        dump.contains("size: Parameter(@percent) [FLOAT64]"),
        "{dump}"
    );
}

// The method answers first, then the units, then REPEATABLE, then WITH WEIGHT.
#[test]
fn bigquery_tablesample_restrictions_answer_in_order() {
    assert_product_restrictions(&[
        (
            "SELECT x FROM t TABLESAMPLE RESERVOIR (1 ROWS) WITH WEIGHT REPEATABLE(1)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT Value, w FROM KeyValue TABLESAMPLE RESERVOIR \
             (10 ROWS PARTITION BY Value) WITH WEIGHT AS w REPEATABLE(7)",
            "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 ROWS) WITH WEIGHT REPEATABLE(1)",
            "Units for SYSTEM sampling must be PERCENT.",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT) WITH WEIGHT REPEATABLE(1)",
            "REPEATABLE clause is unsupported.",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT) WITH WEIGHT",
            "WITH WEIGHT is unsupported with TABLESAMPLE.",
        ),
        (
            "SELECT a FROM (SELECT 1 AS a) TABLESAMPLE SYSTEM (1 PERCENT)",
            "TABLESAMPLE SYSTEM can only be applied directly to base tables.",
        ),
    ]);
}

#[test]
fn a_table_subquery_resolves_before_its_sample_or_pivot_is_refused() {
    assert_upstream_replies(&[
        (
            "SELECT 1 FROM (SELECT nosuchcol FROM KeyValue) TABLESAMPLE SYSTEM (1 PERCENT)",
            "ERROR: Unrecognized name: nosuchcol [at 1:23]",
        ),
        (
            "SELECT 1 FROM (SELECT nosuchcol FROM KeyValue) PIVOT(SUM(Key) FOR Key IN (1))",
            "ERROR: Unrecognized name: nosuchcol [at 1:23]",
        ),
    ]);
}
