use crate::support::{assert_parse_errors, assert_parses};
use bigquerysql::ast::{BoundaryType, Expr};
use bigquerysql::parse_expression;

#[test]
fn an_analytic_call_parses_wherever_an_expression_may_and_its_frame_offset_swallows_and() {
    assert_parse_errors(&["select f() over (rows between a and b) from T"]);

    assert_parses(&[
        "select (f() over ())+1 from T",
        "select * from T where f() over ()",
        "select * from T group by f() over ()",
        "select * from T order by f() over ()",
        "select f(f() over ()) over (partition by f() over ()) from T",
        "select f(distinct a, b ignore nulls order by c limit 1) over () from T",
        "select count(*) over (range between unbounded preceding and current row)",
    ]);
}

#[test]
fn window_frame_bounds_retain_their_boundary_offset_and_span() {
    for (bound, boundary, offset) in [
        ("CURRENT ROW", BoundaryType::CurrentRow, None),
        (
            "UNBOUNDED PRECEDING",
            BoundaryType::UnboundedPreceding,
            None,
        ),
        (
            "UNBOUNDED FOLLOWING",
            BoundaryType::UnboundedFollowing,
            None,
        ),
        ("1 PRECEDING", BoundaryType::OffsetPreceding, Some("1")),
        (
            "(1 + 2) FOLLOWING",
            BoundaryType::OffsetFollowing,
            Some("(1 + 2)"),
        ),
    ] {
        for prefix in ["ROWS ", "RANGE BETWEEN CURRENT ROW AND "] {
            let frame_sql = format!("{prefix}{bound}");
            let sql = format!("f() OVER ({frame_sql})");
            let Expr::AnalyticFunctionCall { ref window, .. } =
                parse_expression(&sql).expect("a frame bound parses")
            else {
                panic!("expected an analytic call for {sql}");
            };
            let frame = window.frame.as_ref().expect("the window has a frame");
            assert_eq!(frame.span.text(&sql), frame_sql, "{sql}");
            let parsed = frame.end.as_ref().unwrap_or(&frame.start);
            assert_eq!(parsed.boundary, boundary, "{sql}");
            assert_eq!(parsed.span.text(&sql), bound, "{sql}");
            assert_eq!(
                parsed.offset.as_ref().map(|expr| expr.span().text(&sql)),
                offset,
                "{sql}"
            );
        }
    }
}

#[test]
fn window_frame_direction_errors_point_to_the_unconsumed_token() {
    for offset in ["UNBOUNDED", "1", "(1 + 2)"] {
        let sql = format!("f() OVER (ROWS {offset} invalid)");
        let column = sql.find("invalid").expect("the direction is invalid") + 1;
        let err = parse_expression(&sql).expect_err("a frame bound needs a direction");
        assert_eq!(
            err.upstream_string(),
            format!(
                "ERROR: Syntax error: Expected keyword FOLLOWING or keyword PRECEDING \
                 but got identifier \"invalid\" [at 1:{column}]"
            ),
            "{sql}"
        );
    }
}
