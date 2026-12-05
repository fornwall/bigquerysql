use crate::support::{assert_parses, assert_unsupported};

#[test]
fn create_model_accepts_every_clause_at_once() {
    assert_parses(&[
        "create model t1 input (i1 INT64) output (o1 BOOL) transform(a) \
         remote with connection c options (abc = def) as select * from t2",
        "create model m as (select * from t1)",
        "create model m as (with a1 as (select 1) select * from a1)",
        "create model m as (a1 as (with aa1 as (select 1) select * from aa1))",
        "create model options options(x=y) as select 1 x",
        "create model t1 options ()",
    ]);
}

#[test]
fn create_model_body_can_be_a_graph_query() {
    assert_parses(&[
        "create model m as graph aml return 1 as x",
        "create model m as graph aml match (a) let x = 1 return *",
        "create model m as graph aml insert (a)",
    ]);
    assert_unsupported(&["create model m as select COUNT() WITHIN (RANGE FROM 1 TO 2)"]);
}
