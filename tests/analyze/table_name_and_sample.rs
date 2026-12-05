use super::{assert_messages, assert_upstream_replies, catalog, err, resolved};
use bigquerysql::analyze_with;
use bigquerysql::{AnalysisKind, AnalyzeOptions, Error, QueryParameters, Type};

#[test]
fn a_dashed_table_name_resolves_as_the_qualified_path_it_spells() {
    let e = err("SELECT `my-project`.x FROM my-project.ds.t");
    assert!(
        matches!(&e, Error::Analysis { message, .. } if message == "Unrecognized name: `my-project`"),
        "{e:?}"
    );
}

#[test]
fn a_qualified_path_is_named_by_its_last_identifier_not_col_n() {
    assert_eq!(
        resolved("SELECT t.x FROM t").trim_end(),
        resolved("SELECT x FROM t").trim_end(),
    );
}

#[test]
fn a_query_without_from_cannot_have_a_where_or_order_by_clause() {
    assert_upstream_replies(&[
        (
            "SELECT 1 WHERE true",
            "ERROR: Query without FROM clause cannot have a WHERE clause [at 1:10]",
        ),
        (
            "SELECT 1 AS x ORDER BY x",
            "ERROR: Query without FROM clause cannot have an ORDER BY clause [at 1:15]",
        ),
        (
            "SELECT 1 WINDOW w AS ()",
            "ERROR: Query without FROM clause cannot have a WINDOW clause [at 1:10]",
        ),
        (
            "SELECT 1 QUALIFY true",
            "ERROR: Query without FROM clause cannot have a QUALIFY clause [at 1:10]",
        ),
    ]);

    assert!(
        resolved("SELECT 1 FROM UNNEST([1]) AS x WINDOW w AS ()").contains("ArrayScan"),
        "a WINDOW clause must still resolve with a FROM",
    );
}

#[test]
fn from_alias_replaces_the_table_name_in_scope() {
    let e = err("SELECT t.x FROM t AS t1");
    assert!(
        matches!(&e, Error::Analysis { message, .. } if message == "Unrecognized name: t"),
        "{e:?}"
    );
    let e = err("SELECT label.field FROM t");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Cannot access field field on a value with type STRING"),
        "{e:?}"
    );
}

#[test]
fn tablesample_argument_rules_are_upstreams() {
    assert_messages(&[
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1.5 ROWS)",
            "ROWS expects an integer literal or parameter",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (101 PERCENT)",
            "PERCENT value must be in the range [0, 100]",
        ),
        (
            "SELECT x FROM t TABLESAMPLE SYSTEM (1 PERCENT PARTITION BY x)",
            "The TABLESAMPLE SYSTEM method does not support PARTITION BY. Remove PARTITION BY, \
             or use the TABLESAMPLE RESERVOIR method",
        ),
    ]);

    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("rows", Type::Uint32),
        ("repeat", Type::Int64),
        ("percent", Type::Float64),
    ]));
    let refused = analyze_with(
        "SELECT x FROM t TABLESAMPLE RESERVOIR (@rows ROWS) REPEATABLE(@repeat)",
        &catalog(),
        &options,
    )
    .expect_err("BigQuery has neither the RESERVOIR method nor a REPEATABLE clause");
    assert_eq!(
        refused.message(),
        "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        "an integer parameter is a legal ROWS size and a legal REPEATABLE argument, so the \
         only complaint left is the sampling method itself",
    );

    let analysis = analyze_with(
        "SELECT x FROM t TABLESAMPLE SYSTEM (@percent PERCENT)",
        &catalog(),
        &options,
    )
    .expect("a DOUBLE parameter is a legal percentage");
    let dump = analysis.statement().debug_string();
    assert!(
        dump.contains("size: Parameter(@percent) [FLOAT64]"),
        "{dump}"
    );
}

#[test]
fn bigquery_tablesample_restrictions_are_measured_and_ordered() {
    for (sql, message) in [
        (
            "SELECT x FROM t TABLESAMPLE RESERVOIR (1 ROWS) WITH WEIGHT REPEATABLE(1)",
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
    ] {
        let error = err(sql);
        assert_eq!(error.message(), message, "{sql}");
        assert!(matches!(
            error,
            Error::Analysis {
                kind: AnalysisKind::ProductRestriction,
                span: None,
                ..
            }
        ));
    }
}

#[test]
fn a_reservoir_sample_carrying_every_optional_clause_is_still_refused_by_the_method() {
    assert_eq!(
        err("SELECT Value, w FROM KeyValue TABLESAMPLE RESERVOIR \
             (10 ROWS PARTITION BY Value) WITH WEIGHT AS w REPEATABLE(7)")
        .message(),
        "Unsupported sampling method RESERVOIR for TABLESAMPLE.",
        "repeatable_argument, weight_column and partition_by_list are the three sample-scan \
         fields only RESERVOIR reaches, and BigQuery has no such sampling method, so all three \
         are refused together and by the method rather than one clause at a time",
    );
}
