use super::{analyzed, resolved};
use bigquerysql::resolved::Statement;

#[test]
fn create_table_resolves_its_column_definitions() {
    assert!(!resolved("CREATE TABLE t1 (x INT64)").contains("not_null"));
}

#[test]
fn a_column_carries_the_type_parameters_of_itself_and_its_subfields() {
    let accepted = [
        "CREATE TABLE sq_scratch.tp10 (s BIGNUMERIC(5, 2))",
        "CREATE TABLE sq_scratch.tp18 (n BIGNUMERIC(5))",
        "CREATE TABLE sq_scratch.s21 (n NUMERIC(29, 0))",
        "CREATE TABLE sq_scratch.s23 (n NUMERIC(38, 9))",
        "CREATE TABLE sq_scratch.t6 (s STRING(0x5))",
        "CREATE TABLE sq_scratch.q17 (s STRING(10)) AS (SELECT 'abcdefghijklmn' AS s)",
        "CREATE TABLE sq_scratch.rm (n NUMERIC(5, 2) OPTIONS(rounding_mode = 'ROUND_HALF_EVEN'))",
    ];
    for sql in accepted {
        assert!(resolved(sql).contains(" type_parameters=("), "for `{sql}`");
    }
    assert!(!resolved("CREATE TABLE t1 (x STRING)").contains("type_parameters"));
}

#[test]
fn an_external_table_keeps_its_options_for_execution() {
    for option in ["skip_leading_rows", "SKIP_LEADING_ROWS"] {
        let Statement::CreateExternalTable(create) = analyzed(&format!(
            "CREATE EXTERNAL TABLE et OPTIONS(format='CSV', uris=['gs://bucket/y'], {option}=5)"
        )) else {
            panic!("expected an external table statement");
        };
        assert_eq!(create.base.option_list.len(), 3);
        assert_eq!(create.base.option_list[2].name, option);
    }
}
