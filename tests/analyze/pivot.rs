#[test]
fn a_pivot_on_a_joined_array_scan_is_dropped_with_a_deprecation_warning() {
    let sql = "SELECT * FROM t,\nUNNEST([1, 2]) AS v PIVOT(COUNT(v) FOR label IN ('a')) AS p";
    let raised = bigquerysql::analyze(sql, &super::catalog())
        .unwrap_or_else(|e| panic!("`{sql}` should resolve: {e}"))
        .deprecation_warnings()
        .to_vec();
    let [warning] = raised.as_slice() else {
        panic!("one warning for the dropped clause: {raised:?}");
    };
    assert_eq!(
        warning.kind(),
        bigquerysql::DeprecationKind::PivotOrUnpivotOnArrayScan
    );
    assert_eq!(
        warning.caret_string(sql),
        concat!(
            "PIVOT is not allowed with array scans. This will become an error at [2:21]\n",
            "UNNEST([1, 2]) AS v PIVOT(COUNT(v) FOR label IN ('a')) AS p\n",
            "                    ^",
        ),
    );
}
