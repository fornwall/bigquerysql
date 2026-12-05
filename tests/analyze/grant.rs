use super::{
    ACCEPTED_OUTRIGHT, assert_replies_with, assert_resolves, assert_service_replies, catalog,
    resolved,
};
use bigquerysql::{AnalyzeOptions, Error, QueryParameters, Type};

#[test]
fn a_dcl_statement_keeps_its_object_type_as_written() {
    // BigQuery compares the object type case-insensitively but echoes it verbatim.
    assert_eq!(
        resolved("GRANT `roles/bigquery.dataViewer` ON table KeyValue TO 'user:a@b.c'"),
        "GrantStmt ON table KeyValue\n  \
         Privilege roles/bigquery.dataViewer\n  \
         grantee: Literal(String(\"user:a@b.c\")) [STRING]\n",
    );
    // ALL is the empty privilege list, not a privilege named `ALL`.
    assert_eq!(
        resolved("REVOKE ALL ON PROJECT p FROM 'user:a@b.c'"),
        "RevokeStmt ON PROJECT p\n  \
         privilege_list: ALL\n  \
         grantee: Literal(String(\"user:a@b.c\")) [STRING]\n",
    );
}

#[test]
fn the_five_object_types_bigquery_accepts_resolve() {
    assert_resolves(&[
        "GRANT SELECT ON TABLE KeyValue TO 'g'",
        "GRANT SELECT ON VIEW KeyValue TO 'g'",
        "GRANT SELECT ON MATERIALIZED VIEW KeyValue TO 'g'",
        "GRANT SELECT ON SCHEMA ds TO 'g'",
        "GRANT SELECT ON PROJECT p TO 'g'",
        "REVOKE SELECT ON TABLE KeyValue FROM 'g'",
        "REVOKE SELECT ON MATERIALIZED VIEW KeyValue FROM 'g'",
    ]);
}

#[test]
fn another_object_type_is_refused_at_the_statement_start() {
    assert_service_replies(&[
        (
            "REVOKE SELECT ON MODEL ds.m FROM 'g'",
            "Invalid object type for REVOKE statement: MODEL at [1:1]",
        ),
        (
            "GRANT SELECT ON EXTERNAL TABLE ds.t TO 'g'",
            "Invalid object type for GRANT statement: EXTERNAL TABLE at [1:1]",
        ),
        (
            "GRANT SELECT ON `TA``BLE` ds.t TO 'g'",
            "Invalid object type for GRANT statement: TA BLE at [1:1]",
        ),
        (
            "REVOKE SELECT ON ds.t FROM 'g'",
            "object_type is required, but missing at [1:1]",
        ),
    ]);
}

#[test]
fn a_privilege_may_name_columns_but_not_fields_inside_one() {
    assert_service_replies(&[
        (
            "REVOKE SELECT (a.b) ON TABLE KeyValue FROM 'g'",
            "Privileges on nested fields are not supported in REVOKE at [1:16]",
        ),
        // The object type is checked before the privilege list.
        (
            "GRANT SELECT(a.b) ON MODEL ds.m TO 'g'",
            "Invalid object type for GRANT statement: MODEL at [1:1]",
        ),
        // A privilege's columns need not exist.
        (
            "GRANT SELECT(no_such_column) ON TABLE KeyValue TO 'g'",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_non_string_grantee_is_refused_only_once_declared() {
    let sql = "GRANT SELECT ON TABLE KeyValue TO @p";
    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    assert_replies_with(
        &catalog(),
        &declared,
        &[(
            sql,
            "Query parameters in the GRANTEE list must be STRING type at [1:35]",
        )],
        Error::bigquery_string,
    );
    let undeclared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::undeclared_named::<String>([]));
    assert_replies_with(
        &catalog(),
        &undeclared,
        &[(sql, ACCEPTED_OUTRIGHT)],
        Error::bigquery_string,
    );
}
