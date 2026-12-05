use crate::support::assert_parses;
use bigquerysql::{ast, parse};

#[test]
fn every_tvf_call_the_parser_accepts() {
    assert_parses(&[
        "select * from mytvf()",
        "select * from mytvf(1 + 2, 3 + 4)",
        "select * from mytvf((select Key from KeyValue group by Key), 1)",
        "select * from mytvf(mytvf())",
        "select * from my.dot.separated.tvf((select * from keyvalue))",
        "select * from f(table keyvalue, model m, connection c, graph g)",
        "select * from f(connection default)",
        "select * from f(table a.b.c where x > 1)",
        "select * from f(table)",
        "select * from f(table table)",
        "select * from f(model)",
        "select * from mytvf(date_string => '12/25/08', n => (select 1))",
        "select * from mytvf((select 1)) myalias",
        "select * from tvf() AS t PIVOT(sum(a) FOR b IN (1, 2, 3)) AS p",
        "select * from safe_cast(true, table k) as m \
         tablesample reservoir (100 rows) repeatable(10)",
        "select * from f(MODEL m)",
        "select * from f(s => SEQUENCE)",
        "select * from f(cols => COLUMNS(['a']))",
        "select * from mytvf(table_arg => table another_tvf(TABLE keyvalue))",
        "select * from mytvf(name => table)",
        "from f(INPUT TABLE)",
        "select 1\n|> call f(INPUT TABLE, 123, INPUT TABLE, xyx, name=>456)",
        "select 1\n|> call f(INPUT TABLE, INPUT TABLE, named=>INPUT TABLE)",
    ]);
}

#[test]
fn connection_property_lists_reach_bigquery_analysis_in_tvf_and_call_arguments() {
    for (sql, reply) in [
        (
            "SELECT * FROM EXTERNAL_QUERY(CONNECTION (k1 = 'v1', k2 = 'v2'), 'SELECT 1')",
            "Unexpected TVF argument type found, expecting literal, query parameter, or variable \
             of type STRING [at 1:30]",
        ),
        (
            "CALL BQ.REFRESH_MATERIALIZED_VIEW(CONNECTION (k1 = 'v1', k2 = 'v2'))",
            "Connection typed procedure argument is not supported [at 1:35]",
        ),
    ] {
        assert!(
            parse(sql).is_ok(),
            "`{sql}` reaches BigQuery analysis, which answered `{reply}` on a dry run against \
             bigquerytest-503519 on 2026-10-24"
        );
    }
}

#[test]
fn connection_property_lists_in_call_are_connection_clauses() {
    let sql = "call myprocedure(CONNECTION (k1 = 'v1', k2 = 123))\n";
    let statement = parse(sql).expect("the corpus input parses");
    let ast::StatementKind::Call(call) = statement.kind else {
        panic!("expected CALL");
    };
    let [argument] = call.args.as_slice() else {
        panic!("expected one procedure argument");
    };
    let ast::TvfArgumentValue::Connection(ast::ConnectionClause {
        value: ast::ConnectionClauseValue::Properties(properties),
        ..
    }) = &argument.value
    else {
        panic!(
            "BigQuery rejects this as a connection-typed procedure argument (measured 2026-10-24)"
        );
    };
    assert_eq!(properties.pairs.len(), 2);
    assert_eq!(properties.pairs[0].key.name, "k1");
    assert_eq!(properties.pairs[1].key.name, "k2");
}

#[test]
fn connection_parentheses_in_expressions_remain_function_calls() {
    assert!(matches!(
        bigquerysql::parse_expression("CONNECTION()").unwrap(),
        ast::Expr::FunctionCall { .. }
    ));
    let statement = parse("CALL proc(x => CONNECTION(k1 = 'v1'))").unwrap();
    let ast::StatementKind::Call(call) = statement.kind else {
        panic!("expected CALL")
    };
    let ast::TvfArgumentValue::Expr(ast::Expr::NamedArgument { value, .. }) = &call.args[0].value
    else {
        panic!("expected a named expression argument")
    };
    assert!(matches!(value.as_ref(), ast::Expr::FunctionCall { .. }));
}
