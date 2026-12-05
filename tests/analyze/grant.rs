use super::{assert_upstream_replies_with_evidence, catalog, err, resolved};
use bigquerysql::{AnalyzeOptions, QueryParameters, Type, analyze_with};

#[test]
fn a_dcl_statement_keeps_its_object_type_as_written_and_its_grantees_as_expressions() {
    assert_eq!(
        resolved("GRANT `roles/bigquery.dataViewer` ON table KeyValue TO 'user:a@b.c'"),
        "GrantStmt ON table KeyValue\n  \
         Privilege roles/bigquery.dataViewer\n  \
         grantee: Literal(String(\"user:a@b.c\")) [STRING]\n",
        "the object type is read as an identifier and kept in the spelling the query wrote, \
         because BigQuery compares it case-insensitively but echoes it back verbatim in the \
         refusal a wrong one draws",
    );
    assert_eq!(
        resolved("REVOKE ALL ON PROJECT p FROM 'user:a@b.c'"),
        "RevokeStmt ON PROJECT p\n  \
         privilege_list: ALL\n  \
         grantee: Literal(String(\"user:a@b.c\")) [STRING]\n",
        "ALL is the empty privilege list rather than a privilege named `ALL`",
    );
}

#[test]
fn the_five_object_types_bigquery_accepts_are_the_ones_that_resolve() {
    for sql in [
        "GRANT SELECT ON TABLE KeyValue TO 'g'",
        "GRANT SELECT ON VIEW KeyValue TO 'g'",
        "GRANT SELECT ON MATERIALIZED VIEW KeyValue TO 'g'",
        "GRANT SELECT ON SCHEMA ds TO 'g'",
        "GRANT SELECT ON PROJECT p TO 'g'",
        "REVOKE SELECT ON TABLE KeyValue FROM 'g'",
        "REVOKE SELECT ON MATERIALIZED VIEW KeyValue FROM 'g'",
    ] {
        assert!(
            resolved(sql).starts_with(if sql.starts_with("GRANT") {
                "GrantStmt"
            } else {
                "RevokeStmt"
            }),
            "{sql}",
        );
    }
}

#[test]
fn an_object_type_outside_that_list_is_refused_at_the_statement_and_not_at_the_word() {
    assert_upstream_replies_with_evidence(
        &[
            (
                "REVOKE SELECT ON MODEL ds.m FROM 'g'",
                "ERROR: Invalid object type for REVOKE statement: MODEL [at 1:1]",
            ),
            (
                "GRANT SELECT ON EXTERNAL TABLE ds.t TO 'g'",
                "ERROR: Invalid object type for GRANT statement: EXTERNAL TABLE [at 1:1]",
            ),
            (
                "GRANT SELECT ON `TA``BLE` ds.t TO 'g'",
                "ERROR: Invalid object type for GRANT statement: TA BLE [at 1:1]",
            ),
            (
                "REVOKE SELECT ON ds.t FROM 'g'",
                "ERROR: object_type is required, but missing [at 1:1]",
            ),
        ],
        "measured against bigquerytest-503519 on 2026-09-11, dry runs. Both \
         sentences sit at the statement's own start, not at the object type: the same \
         statements written after a newline and three spaces answer [2:4]",
    );
}

#[test]
fn a_privilege_may_name_columns_but_not_fields_inside_one() {
    assert_upstream_replies_with_evidence(
        &[(
            "REVOKE SELECT (a.b) ON TABLE KeyValue FROM 'g'",
            "ERROR: Privileges on nested fields are not supported in REVOKE [at 1:16]",
        )],
        "upstream's wording, and the service's too -- \
         `GRANT SELECT(a.b) ON TABLE sq_scratch.lcc_data TO 'user:a@b.c'` answers it at \
         the path (bigquerytest-503519, dry run 2026-09-11)",
    );
    assert_eq!(
        err("GRANT SELECT(a.b) ON MODEL ds.m TO 'g'").upstream_string(),
        "ERROR: Invalid object type for GRANT statement: MODEL [at 1:1]",
        "the object type is read before the privilege list, so a statement carrying both faults \
         answers for the object type; the same privileges written with no object type at all \
         answer `object_type is required, but missing` and not the nested-field sentence \
         (bigquerytest-503519, dry runs 2026-09-11)",
    );
    assert!(
        !resolved("GRANT SELECT(no_such_column) ON TABLE KeyValue TO 'g'").is_empty(),
        "a privilege names columns without their existing: real BigQuery accepts \
         `GRANT SELECT(no_such_column) ON TABLE sq_scratch.lcc_data` outright \
         (dry run, 2026-09-11)",
    );
}

#[test]
fn a_grantee_of_a_non_string_type_is_refused_only_where_parameters_are_declared() {
    let declared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::Int64)]));
    let sql = "GRANT SELECT ON TABLE KeyValue TO @p";
    assert_eq!(
        analyze_with(sql, &catalog(), &declared)
            .unwrap_err()
            .upstream_string(),
        "ERROR: Query parameters in the GRANTEE list must be STRING type [at 1:35]",
    );
    let undeclared = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::undeclared_named::<String>([]));
    assert!(
        analyze_with(sql, &catalog(), &undeclared).is_ok(),
        "an undeclared parameter carries a placeholder type rather than the caller's, so the \
         rule waits for a declaration -- which is what a row access policy's GRANT TO clause \
         has always done, and the two now share one resolver",
    );
}
