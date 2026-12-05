use crate::support::assert_parse_errors;

#[test]
fn create_view_forms_real_googlesql_also_rejects() {
    assert_parse_errors(&[
        "create temporary approx view tt as select 2",
        "create RECURSIVE TEMP view t1 as select * from t1",
        "create view as select 1",
        "create view xyz if not exists as select 1",
        "create view t1 with connection `c` as select * from t2",
        "create view v (a int64, b int64) as select 1 a, 2 b",
        "create view vw sql security CREATOR options (a=b) as select 1",
        "create materialized view mv cluster by c1 partition by c2 as select 1",
    ]);
}
