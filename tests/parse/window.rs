use bigquerysql::ast::{BoundaryType, Expr};
use bigquerysql::parse_expression;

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
