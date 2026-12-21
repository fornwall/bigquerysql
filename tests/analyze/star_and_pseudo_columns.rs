use super::{catalog, tree};

#[test]
fn wide_star_modifiers_cover_columns_structs_and_value_table_fields() {
    let fields = (0..96)
        .map(|at| format!("{at} AS f{at}"))
        .collect::<Vec<_>>()
        .join(", ");
    let except = (0..32)
        .map(|at| format!("F{at}"))
        .collect::<Vec<_>>()
        .join(", ");
    let replace = (32..64)
        .map(|at| format!("-{at} AS F{at}"))
        .collect::<Vec<_>>()
        .join(", ");
    let modifiers = format!("EXCEPT ({except}) REPLACE ({replace})");
    let sqls = [
        format!("SELECT * {modifiers} FROM (SELECT {fields})"),
        format!("SELECT s.* {modifiers} FROM (SELECT STRUCT({fields}) AS s)"),
        format!("SELECT * {modifiers} FROM UNNEST([STRUCT({fields})])"),
    ];
    let expected = (32..96)
        .map(|at| format!("{}{at}", if at < 64 { "F" } else { "f" }))
        .collect::<Vec<_>>();
    for sql in sqls {
        let bigquerysql::resolved::Statement::Query(query) = super::analyzed(&sql) else {
            unreachable!("a SELECT resolves to a query statement")
        };
        let actual = query
            .output_columns
            .into_iter()
            .map(|output| output.name.to_string())
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{sql}");
    }
}

#[test]
fn value_table_star_modifiers_behave_the_same_on_both_sides_of_the_name_index_threshold() {
    for width in [63usize, 64] {
        let fields = (0..width)
            .map(|at| format!("{at} AS f{at}"))
            .collect::<Vec<_>>()
            .join(", ");
        let duplicated = (0..width)
            .map(|at| format!("{at} AS f{}", if at + 1 == width { 0 } else { at }))
            .collect::<Vec<_>>()
            .join(", ");
        let kept = format!("SELECT * EXCEPT (f0) FROM UNNEST([STRUCT({fields})])");
        let bigquerysql::resolved::Statement::Query(query) = super::analyzed(&kept) else {
            unreachable!("a SELECT resolves to a query statement")
        };
        let expanded = query
            .output_columns
            .into_iter()
            .map(|output| output.name.to_string())
            .collect::<Vec<_>>();
        let expected = (1..width).map(|at| format!("f{at}")).collect::<Vec<_>>();
        assert_eq!(expanded, expected, "{kept}");
        let missing = format!("SELECT * EXCEPT (nope) FROM UNNEST([STRUCT({fields})])");
        assert_eq!(
            tree(&catalog(), &missing).unwrap_err().message(),
            "Column nope in SELECT * EXCEPT list does not exist",
            "{missing}"
        );
        let ambiguous = format!("SELECT * REPLACE (-1 AS f0) FROM UNNEST([STRUCT({duplicated})])");
        assert_eq!(
            tree(&catalog(), &ambiguous).unwrap_err().message(),
            "Column f0 in SELECT * REPLACE list is ambiguous",
            "{ambiguous}"
        );
    }
}
