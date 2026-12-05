use crate::support::{assert_parse_error_messages, assert_parse_errors, assert_parses};
use bigquerysql::Span;
use bigquerysql::ast::{GqlSetOperation, SetOperation, visit::Visitable};

#[test]
fn every_set_operation_the_parser_accepts() {
    assert_parses(&[
        "TABLE t1 where x > 1",
        "TABLE t1 order by x",
        "TABLE t1 limit 3",
        "TABLE t1 |> where x",
        "(table t2)",
        "select * from (table t)",
        "TABLE t1 UNION ALL TABLE t2",
        "TABLE t1 UNION ALL CORRESPONDING TABLE t2",
        "TABLE t1 UNION ALL CORRESPONDING BY (x) TABLE t2",
        "TABLE t1 UNION ALL STRICT CORRESPONDING TABLE t2",
        "TABLE t1 UNION ALL BY NAME ON (x) TABLE t2",
        "select 1 INNER UNION ALL select 2",
        "select 1 OUTER UNION ALL select 2",
        "select 1 UNION ALL CORRESPONDING select 2",
        "select 1 UNION ALL BY NAME select 2",
        "select 1 UNION ALL STRICT select 2",
        "select 1 UNION ALL select 2 INTERSECT ALL (table t)",
        "SELECT 3 UNION @5 ALL SELECT 2",
        "SELECT 3 INTERSECT @{ key = 5 } DISTINCT SELECT 2",
        "SELECT 3 EXCEPT @5 @{ key = 5 } ALL SELECT 2",
        "SELECT * EXCEPT ALL SELECT 3",
        "SELECT 1 FROM a OUTER UNION ALL SELECT 2",
        "SELECT 1 FROM a FULL OUTER UNION ALL SELECT 2",
        "SELECT 1 FROM a LEFT OUTER UNION ALL SELECT 2",
        "SELECT 1 OUTER UNION ALL SELECT 2",
        "SELECT ((SELECT 1) OUTER UNION ALL (SELECT 2))",
        "select 1 union all corresponding by (a) table t",
        "SELECT 1 UNION ALL BY NAME ((TABLE t))",
        "SELECT 1 UNION ALL (TABLE pivot(1))",
        "SELECT 1 UNION ALL CORRESPONDING (TABLE pivot(1))",
        "SELECT 1 UNION ALL CORRESPONDING BY (a) (TABLE pivot(1))",
        "SELECT 1 UNION ALL BY NAME ON (a) (TABLE pivot(1))",
    ]);
}

#[test]
fn every_set_operation_the_parser_refuses() {
    assert_parse_errors(&[
        "select 1 UNION select 2",
        "select 1 INTERSECT select 2",
        "select 1 EXCEPT select 2",
        "select 1 FULL UNION ALL STRICT select 2",
        "select 1 LEFT OUTER EXCEPT DISTINCT STRICT CORRESPONDING select 2",
        "select 1 UNION ALL STRICT BY NAME ON (a) select 2",
        "select 1 UNION ALL CORRESPONDING BY select 2",
        "select 1 UNION ALL CORRESPONDING BY () select 2",
        "select 1 UNION ALL CORRESPONDING BY (*) select 2",
        "select 1 UNION ALL BY NAME ON (* cols) select 2",
        "select 1 UNION ALL from t",
    ]);
}

#[test]
fn empty_set_operation_metadata_uses_the_owning_nodes_span() {
    let span = Span::new(2, 5);
    let set_op = SetOperation {
        metadata: Vec::new(),
        inputs: Vec::new(),
        span,
    };
    let gql_set_op = GqlSetOperation {
        metadata: Vec::new(),
        inputs: Vec::new(),
        span,
    };

    assert_eq!(
        set_op.debug_string_without_snippets(""),
        "SetOperation [2-5]\n  SetOperationMetadataList [2-5]\n",
    );
    assert_eq!(
        gql_set_op.debug_string_without_snippets(""),
        "GqlSetOperation [2-5]\n  SetOperationMetadataList [2-5]\n",
    );
}

#[test]
fn except_outside_its_two_roles_is_reported_at_the_except() {
    for tail in [
        "select 2",
        "Garbage",
        "5",
        "'abc'",
        "FROM",
        ";",
        "+",
        "CORRESPONDING",
    ] {
        assert_parse_error_messages(&[(
            &format!("SELECT * FROM Table\nEXCEPT\n{tail}"),
            "ERROR: EXCEPT must be followed by ALL, DISTINCT, or \"(\" [at 2:1]",
        )]);
    }
    assert_parses(&[
        "select * EXCEPT (a) from t",
        "select 1 EXCEPT DISTINCT select 2",
        "select 1 EXCEPT @{key=5} ALL select 2",
        "select 1 EXCEPT @5 ALL select 2",
    ]);
}
