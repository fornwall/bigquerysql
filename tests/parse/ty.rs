use crate::nestings::ParseRoot;
use crate::support::{assert_bigquery_parse_errors, assert_rejects};
use bigquerysql::ErrorKind;

#[test]
fn measure_is_not_a_template_type_name_in_any_type_position() {
    assert_bigquery_parse_errors(
        &[
            (
                "SELECT CAST(NULL AS MEASURE<INT64>)",
                "Syntax error: Expected \")\" or keyword FORMAT but got \"<\" at [1:28]",
            ),
            (
                "CREATE TABLE sq_scratch.p (x INT64, m MEASURE<SUM(x)>)",
                "Syntax error: Expected \")\" or \",\" but got \"<\" at [1:46]",
            ),
            (
                "CREATE TABLE FUNCTION sq_scratch.tf() RETURNS TABLE<x INT64, m MEASURE<SUM(x)>> \
                 AS (SELECT 1 AS x, 2 AS m)",
                "Syntax error: Expected \",\" or \">\" but got \"<\" at [1:71]",
            ),
        ],
        "BigQuery has the MEASURE type but no written spelling for it: `MEASURE` alone is \
         `Type not found` (pinned in `analyze::cast`) and `MEASURE<...>` never reaches a \
         resolver, because MEASURE is not a template type name and the `<` is simply the next \
         token the enclosing production did not want. Measured on `bigquerytest-503519` \
         2026-08-10; `bigquerysql-compliance`'s `ENABLE_MEASURES` row carries the sweep.",
    );
}

#[test]
fn every_type_the_type_root_refuses() {
    assert_rejects(
        ParseRoot::Type,
        ErrorKind::Parse,
        &[
            "ARRAY<>",
            "RANGE<>",
            "ARRAY< >",
            "RANGE< >",
            "MAP<>",
            "MAP< >",
            "FUNCTION<>",
            "FUNCTION< >",
            "MAP<INT64>",
            "FUNCTION<()>",
            "ARRAY<a BOOL, b STRING>",
            "RANGE<DATE, DATE>",
            "prot<a.b>",
            "table<x int32>",
            "proto<a.b>",
            "enum<a.b>",
            "string(10 + 20)",
            "numeric(MAX(), 10)",
            "timestamp(0,1,)",
            "string()",
            "string collate concat('abc', 'def')",
        ],
    );
}
