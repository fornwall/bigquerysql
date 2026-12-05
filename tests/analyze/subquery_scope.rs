use super::err;

#[test]
fn the_post_grouping_scope_a_subquery_reads_is_the_boundary_the_service_draws() {
    for (sql, service_reply) in [
        (
            "SELECT (SELECT SUM(x)) FROM UNNEST([1,2]) AS x",
            "Aggregate function SUM not allowed in SELECT without FROM clause at [1:16]",
        ),
        (
            "SELECT x, (SELECT y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) GROUP BY x",
            "SELECT without FROM clause expression references column y which is neither grouped \
             nor aggregated at [1:19]",
        ),
        (
            "SELECT t.x, (SELECT t.y) FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) AS t GROUP BY t.x",
            "SELECT without FROM clause expression references t.y which is neither grouped nor \
             aggregated at [1:21]",
        ),
        (
            "SELECT t.x, (SELECT AS STRUCT t.*) FROM UNNEST([STRUCT(1 AS x, 2 AS y)]) AS t \
             GROUP BY t.x",
            "SELECT without FROM clause expression references table alias t which is neither \
             grouped nor aggregated at [1:31]",
        ),
    ] {
        let (sentence, position) = service_reply
            .rsplit_once(" at [")
            .expect("every recorded reply carries a position");
        assert_eq!(
            err(sql).upstream_string(),
            format!("ERROR: {sentence} [at {position}"),
            "for `{sql}`; real BigQuery answered `{service_reply}` on a dry run against \
             bigquerytest-503519 (2026-08-01), and these four are the boundary of the \
             post-grouping scope an expression subquery reads: an aggregate hoisted into a \
             FROM-less subquery, a column and a field path the enclosing GROUP BY left behind, \
             and a range variable, which is never visible post-grouping whatever is grouped",
        );
    }
}
