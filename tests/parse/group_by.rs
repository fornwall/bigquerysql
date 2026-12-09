use crate::support::{assert_parse_errors, assert_parses, parses_clones_and_dumps};
use bigquerysql::parse;

#[test]
fn group_by_boundaries() {
    assert_parses(&[
        "select a from t group by a + b, c",
        "select f from t having count(1) > 0",
        "select a from t group by all",
        "select a from t group by rollup(a, b)",
        "select a from t group by cube(a, b)",
        "select a from t group by grouping sets(a, b)",
        "select a from t group by ()",
        "select a from t group by (), rollup(a), grouping sets(rollup(a))",
        "select a from t group by (a)",
        "SELECT *\nFROM T\nGROUP BY `ALL`",
        "select COUNT(*) from t GROUP @{key=5} BY x",
        "select 1 |> AGGREGATE GROUP @{h=1} AND ORDER BY x",
    ]);
    assert_parse_errors(&[
        (
            "select a from t group a",
            "Syntax error: Expected @ for hint or keyword BY but got identifier \"a\" at [1:23]",
        ),
        (
            "select a from t group by",
            "Syntax error: Unexpected end of statement at [1:25]",
        ),
        (
            "select a from t group by grouping sets(grouping sets(a))",
            "Syntax error: Expected \"(\" but got keyword SETS at [1:49]",
        ),
    ]);
}

#[test]
fn a_long_grouping_item_list_parses_clones_compares_and_drops() {
    const N: usize = 100_000;

    let grouping_items = format!("select 1 from t group by {}", vec!["x"; N].join(", "));
    let stmt = parse(&grouping_items).expect("a long GROUP BY parses");
    assert!(stmt == stmt.clone(), "a clone of a long GROUP BY differs");
    drop(stmt);

    let pipe = format!(
        "select 1 |> AGGREGATE {} GROUP AND ORDER BY {},",
        vec!["count(*) ASC"; N].join(", "),
        vec!["x AS y NULLS FIRST"; N].join(", "),
    );
    let stmt = parses_clones_and_dumps(&pipe, 4 * N);
    assert!(format!("{stmt:?}").len() > N);
    drop(stmt);
}
