use crate::support::assert_parse_errors;

#[test]
fn create_view_forms_real_googlesql_also_rejects() {
    assert_parse_errors(&[
        (
            "create temporary approx view tt as select 2",
            "Syntax error: Unexpected keyword APPROX at [1:18]",
        ),
        (
            "create RECURSIVE TEMP view t1 as select * from t1",
            "Syntax error: Expected keyword VIEW but got keyword TEMP at [1:18]",
        ),
        (
            "create view as select 1",
            "Syntax error: Unexpected keyword AS at [1:13]",
        ),
        (
            "create view xyz if not exists as select 1",
            "Syntax error: Expected keyword AS but got keyword IF at [1:17]",
        ),
        (
            "create view t1 with connection `c` as select * from t2",
            "Syntax error: Expected keyword AS but got keyword WITH at [1:16]",
        ),
        (
            "create view v (a int64, b int64) as select 1 a, 2 b",
            "Syntax error: Expected \")\" or \",\" but got identifier \"int64\" at [1:18]",
        ),
        (
            "create view vw sql security CREATOR options (a=b) as select 1",
            "Syntax error: Expected keyword DEFINER or keyword INVOKER but got identifier \
             \"CREATOR\" at [1:29]",
        ),
        (
            "create materialized view mv cluster by c1 partition by c2 as select 1",
            "Syntax error: Expected keyword AS but got keyword PARTITION at [1:43]",
        ),
    ]);
}
