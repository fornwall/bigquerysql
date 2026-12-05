use super::{assert_upstream_replies, err, resolved};

#[test]
fn a_pseudo_column_is_refused_wherever_the_star_list_is_what_is_read() {
    assert_upstream_replies(&[
        (
            "SELECT * FROM AllPseudoColumns",
            "ERROR: SELECT * would expand to zero columns [at 1:8]",
        ),
        (
            "SELECT * EXCEPT (_PSEUDO) FROM PassthroughTableWithPseudoColumn",
            "ERROR: Column _PSEUDO in SELECT * EXCEPT list does not exist [at 1:18]",
        ),
        (
            "SELECT * REPLACE (5 AS _PSEUDO) FROM PassthroughTableWithPseudoColumn",
            "ERROR: Column _PSEUDO in SELECT * REPLACE list does not exist [at 1:24]",
        ),
        (
            "SELECT _PSEUDO FROM PassthroughTableWithPseudoColumn a, \
             PassthroughTableWithPseudoColumn c",
            "ERROR: Column name _PSEUDO is ambiguous [at 1:8]",
        ),
        (
            "SELECT _PSEUDO FROM (SELECT * FROM PassthroughTableWithPseudoColumn)",
            "ERROR: Unrecognized name: _PSEUDO [at 1:8]",
        ),
        (
            "WITH w AS (SELECT * FROM PassthroughTableWithPseudoColumn) \
             SELECT _PSEUDO FROM w",
            "ERROR: Unrecognized name: _PSEUDO [at 1:67]",
        ),
        (
            "SELECT b FROM PassthroughTableWithPseudoColumn GROUP BY b HAVING _PSEUDO > 1",
            "ERROR: HAVING clause expression references column _PSEUDO which is neither grouped \
             nor aggregated [at 1:66]",
        ),
        (
            "SELECT _PSEUD FROM PassthroughTableWithPseudoColumn",
            "ERROR: Unrecognized name: _PSEUD; Did you mean _PSEUDO? [at 1:8]",
        ),
    ]);
}

#[test]
fn a_using_key_hides_the_pseudo_column_it_names_on_both_sides_of_the_join() {
    let why = "the USING exclusion set is applied to the lhs merge and the rhs merge alike, so \
               a pseudo-column whose name is a USING key survives on neither side and the key's \
               own output column is an ordinary one. Real BigQuery agrees on its own \
               pseudo-columns: `SELECT _PARTITIONTIME FROM t x JOIN t y USING (_PARTITIONTIME)` \
               is accepted on every join type.";
    assert_eq!(
        resolved(
            "SELECT * FROM PassthroughTableWithPseudoColumn x \
             JOIN PassthroughTableWithPseudoColumn y USING (_PSEUDO)"
        )
        .trim_end(),
        "\
QueryStmt
  output_columns:
    _PSEUDO := PassthroughTableWithPseudoColumn._PSEUDO#2 [INT64]
    b := PassthroughTableWithPseudoColumn.b#1 [INT64]
    b := PassthroughTableWithPseudoColumn.b#3 [INT64]
  ProjectScan [PassthroughTableWithPseudoColumn._PSEUDO#2, PassthroughTableWithPseudoColumn.b#1, PassthroughTableWithPseudoColumn.b#3]
    JoinScan(INNER) [PassthroughTableWithPseudoColumn.b#1, PassthroughTableWithPseudoColumn._PSEUDO#2, PassthroughTableWithPseudoColumn.b#3, PassthroughTableWithPseudoColumn._PSEUDO#4]
      join_expr: $equal(ColumnRef(PassthroughTableWithPseudoColumn._PSEUDO#2) [INT64], ColumnRef(PassthroughTableWithPseudoColumn._PSEUDO#4) [INT64]) [BOOL]
      has_using
      left:
        TableScan(PassthroughTableWithPseudoColumn AS x) [PassthroughTableWithPseudoColumn.b#1, PassthroughTableWithPseudoColumn._PSEUDO#2] column_index_list=[0, 1]
      right:
        TableScan(PassthroughTableWithPseudoColumn AS y) [PassthroughTableWithPseudoColumn.b#3, PassthroughTableWithPseudoColumn._PSEUDO#4] column_index_list=[0, 1]",
        "a pseudo-column is invisible to a star, but the USING key's output column is not one \
         and leads the star list. `SELECT _PARTITIONTIME FROM (SELECT * FROM t x JOIN t y \
         USING (_PARTITIONTIME)) s` is accepted where `SELECT _PARTITIONTIME FROM (SELECT * \
         FROM t x) s` answers `Unrecognized name: _PARTITIONTIME at [1:8]`, dry runs \
         2026-07-31. {why}"
    );
    assert_eq!(
        resolved(
            "SELECT _PSEUDO FROM PassthroughTableWithPseudoColumn x \
             JOIN UNNEST([1]) AS _PSEUDO USING (_PSEUDO)"
        )
        .trim_end(),
        "\
QueryStmt
  output_columns:
    _PSEUDO := PassthroughTableWithPseudoColumn._PSEUDO#2 [INT64]
  ProjectScan [PassthroughTableWithPseudoColumn._PSEUDO#2]
    ArrayScan [PassthroughTableWithPseudoColumn._PSEUDO#2, $array._PSEUDO#3]
      element: _PSEUDO#3 := Literal(Array([Int64(1)])) [ARRAY<INT64>]
      join_expr: $equal(ColumnRef(PassthroughTableWithPseudoColumn._PSEUDO#2) [INT64], ColumnRef($array._PSEUDO#3) [INT64]) [BOOL]
      TableScan(PassthroughTableWithPseudoColumn AS x) [PassthroughTableWithPseudoColumn._PSEUDO#2] column_index_list=[1]",
        "the array path resolves its own USING through `resolve_array_using`, a second call \
         site no other assertion here reaches: without the range-variable exclusion the array \
         element's range variable `_PSEUDO` wins this lookup, and without the pseudo-column \
         one the name is ambiguous. The service runs the same shape (`… JOIN \
         UNNEST([TIMESTAMP '2020-01-01']) AS _PARTITIONTIME USING (_PARTITIONTIME)`, accepted \
         outright, dry run 2026-07-31). {why}"
    );
    for (sql, expected, control) in [
        (
            "SELECT _PSEUDO FROM PassthroughTableWithPseudoColumn x \
             JOIN PassthroughTableWithPseudoColumn y USING (b)",
            "ERROR: Column name _PSEUDO is ambiguous [at 1:8]",
            "only a listed USING name is excluded; both sides' `_PSEUDO` still merge. The \
             service answers this sentence for `USING (a)`, dry run 2026-07-31",
        ),
        (
            "SELECT Key, Value FROM AllPseudoColumns x JOIN AllPseudoColumns y USING (Key)",
            "ERROR: Column name Value is ambiguous [at 1:13]",
            "the excluded key resolves and the position moves to the next pseudo-column",
        ),
        (
            "SELECT RepeatedValue FROM AllPseudoColumnsWithRepeated x \
             JOIN AllPseudoColumnsWithRepeated y USING (Key)",
            "ERROR: Column name RepeatedValue is ambiguous [at 1:8]",
            "the same on an ARRAY-typed pseudo-column",
        ),
    ] {
        assert_eq!(err(sql).upstream_string(), expected, "{control}. {why}");
    }
}

#[test]
fn an_insert_refuses_a_name_the_target_carries_twice_in_both_branches() {
    assert_upstream_replies(&[
        (
            "INSERT INTO DuplicateColumns (DuplicateColumn) VALUES (1)",
            "ERROR: Column DuplicateColumn is ambiguous and cannot be referenced [at 1:31]",
        ),
        (
            "INSERT INTO DuplicateColumns (duplicatecolumn) VALUES (1)",
            "ERROR: Column duplicatecolumn is ambiguous and cannot be referenced [at 1:31]",
        ),
        (
            "INSERT INTO DuplicateColumns VALUES (1)",
            "ERROR: Column DuplicateColumn is ambiguous and cannot be referenced [at 1:1]",
        ),
    ]);
}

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
        let super::r::Statement::Query(query) = super::analyzed(&sql) else {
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
fn star_modifier_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "SELECT * EXCEPT (nope) FROM KeyValue",
            "ERROR: Column nope in SELECT * EXCEPT list does not exist [at 1:18]",
        ),
        (
            "SELECT * EXCEPT (Key, Value) FROM KeyValue",
            "ERROR: SELECT * expands to zero columns after applying EXCEPT [at 1:8]",
        ),
        (
            "SELECT * EXCEPT (Key, key) FROM KeyValue",
            "ERROR: Duplicate column key in SELECT * EXCEPT list [at 1:23]",
        ),
        (
            "SELECT * REPLACE (1 AS nope) FROM KeyValue",
            "ERROR: Column nope in SELECT * REPLACE list does not exist [at 1:24]",
        ),
        (
            "SELECT * REPLACE (1 AS Key, 2 AS Key) FROM KeyValue",
            "ERROR: Duplicate column Key in SELECT * REPLACE list [at 1:34]",
        ),
        (
            "SELECT * EXCEPT (Key) REPLACE (1 AS Key) FROM KeyValue",
            "ERROR: Column Key cannot occur in both SELECT * EXCEPT and REPLACE [at 1:37]",
        ),
        (
            "SELECT * EXCEPT (c) FROM dup",
            "ERROR: SELECT * expands to zero columns after applying EXCEPT [at 1:8]",
        ),
        (
            "SELECT * REPLACE (1 AS c) FROM dup",
            "ERROR: Column c in SELECT * REPLACE list is ambiguous [at 1:24]",
        ),
        (
            "SELECT * EXCEPT (`$col1`) FROM (SELECT 1, 2 AS b)",
            "ERROR: Cannot use EXCEPT with internal alias `$col1` [at 1:18]",
        ),
        (
            "SELECT * REPLACE (1 AS `$col1`) FROM (SELECT 1, 2 AS b)",
            "ERROR: Cannot use REPLACE with internal alias `$col1` [at 1:19]",
        ),
        (
            "SELECT * EXCEPT (a)",
            "ERROR: SELECT * must have a FROM clause [at 1:8]",
        ),
    ]);
}

#[test]
fn value_table_star_modifiers_answer_the_same_on_both_sides_of_the_name_index_threshold() {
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
        let super::r::Statement::Query(query) = super::analyzed(&kept) else {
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
            err(&missing).message(),
            "Column nope in SELECT * EXCEPT list does not exist",
            "{missing}"
        );
        let ambiguous = format!("SELECT * REPLACE (-1 AS f0) FROM UNNEST([STRUCT({duplicated})])");
        assert_eq!(
            err(&ambiguous).message(),
            "Column f0 in SELECT * REPLACE list is ambiguous",
            "{ambiguous}"
        );
    }
}
