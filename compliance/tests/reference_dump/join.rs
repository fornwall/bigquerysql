use super::upstream;
#[test]
fn join_using_builds_its_condition_and_output_namelist() {
    assert_eq!(
        upstream("SELECT * FROM KeyValue kv1 JOIN KeyValue kv2 USING (value)"),
        "\
QueryStmt
+-output_column_list=
| +-KeyValue.Value#2 AS value [STRING]
| +-KeyValue.Key#1 AS Key [INT64]
| +-KeyValue.Key#3 AS Key [INT64]
+-query=
  +-ProjectScan
    +-column_list=KeyValue.[Value#2, Key#1, Key#3]
    +-input_scan=
      +-JoinScan
        +-column_list=KeyValue.[Key#1, Value#2, Key#3, Value#4]
        +-left_scan=
        | +-TableScan(column_list=KeyValue.[Key#1, Value#2], table=KeyValue, column_index_list=[0, 1], alias=\"kv1\")
        +-right_scan=
        | +-TableScan(column_list=KeyValue.[Key#3, Value#4], table=KeyValue, column_index_list=[0, 1], alias=\"kv2\")
        +-join_expr=
        | +-FunctionCall(GoogleSQL:$equal(STRING, STRING) -> BOOL)
        |   +-ColumnRef(type=STRING, column=KeyValue.Value#2)
        |   +-ColumnRef(type=STRING, column=KeyValue.Value#4)
        +-has_using=TRUE
"
    );

    let right = upstream(
        "SELECT Key, kv1.Key, kv2.Key FROM KeyValue kv1 RIGHT JOIN KeyValue kv2 USING (Key)",
    );
    assert!(right.contains("KeyValue.Key#3 AS Key [INT64]"));
    assert!(right.contains("KeyValue.Key#1 AS Key [INT64]"));
    assert!(right.contains("join_type=RIGHT"));

    let duplicate =
        upstream("SELECT * FROM KeyValue a JOIN KeyValue b USING (Key, Key, Value, Key)");
    assert!(
        duplicate.contains("$and(BOOL, repeated(3) BOOL)"),
        "`$and` takes one required BOOL and a repeated tail, so four conjuncts spell as \
         1 + repeated(3) rather than repeated(4): {duplicate}",
    );
    assert_eq!(duplicate.matches("$equal").count(), 4);
    assert_eq!(duplicate.matches(" AS Key [INT64]").count(), 1);
    assert_eq!(duplicate.matches(" AS Value [STRING]").count(), 1);
}

#[test]
fn full_join_using_coalesces_supertype_casts_above_the_join() {
    let dump = upstream(
        "SELECT * FROM (SELECT Key AS k FROM KeyValue) a FULL JOIN \
         (SELECT CAST(Key AS FLOAT64) AS k FROM KeyValue) b USING (k)",
    );
    assert!(dump.contains("$full_join.k#6 AS k [DOUBLE]"), "{dump}");
    assert!(
        dump.contains("FunctionCall(GoogleSQL:coalesce(repeated(2) DOUBLE) -> DOUBLE)"),
        "{dump}"
    );
    assert!(dump.contains("Cast(INT64 -> DOUBLE)"), "{dump}");
    assert!(dump.contains("join_type=FULL"), "{dump}");
    assert!(dump.contains("has_using=TRUE"), "{dump}");
}

#[test]
fn join_using_handles_value_table_fields_and_array_scans() {
    let field = upstream(
        "SELECT * FROM UNNEST([STRUCT('x' AS a, 1 AS b)]) u \
         JOIN (SELECT 2 AS b, 'y' AS c) v USING (b)",
    );
    assert!(field.contains("$join_left.b"), "{field}");
    assert!(field.contains("GetStructField"), "{field}");
    assert_eq!(field.matches(" AS b [INT64]").count(), 1, "{field}");
    assert!(field.contains(" AS a [STRING]"), "{field}");
    assert!(field.contains(" AS c [STRING]"), "{field}");

    let array = upstream("SELECT * FROM UNNEST([1]) t1 JOIN UNNEST([2]) t1 USING (t1)");
    assert!(array.contains("ArrayScan"), "{array}");
    assert!(array.contains("$equal(INT64, INT64)"), "{array}");
    assert_eq!(array.matches(" AS t1 [INT64]").count(), 1, "{array}");

    let chained = upstream(
        "SELECT * FROM UNNEST([STRUCT(1 AS b, 'x' AS a)]) u \
         JOIN (SELECT 2 AS b) v USING (b) \
         CROSS JOIN UNNEST([STRUCT(3 AS b, 'z' AS c)]) w",
    );
    assert_eq!(chained.matches(" AS b [INT64]").count(), 2, "{chained}");
    assert!(chained.contains(" AS a [STRING]"), "{chained}");
    assert!(chained.contains(" AS c [STRING]"), "{chained}");

    let unmaterialized = upstream(
        "select t1, t2, '--', * \
         from UNNEST([1]) t1 JOIN UNNEST([(select AS STRUCT 'x' a, 2 t1)]) t2 USING (t1)",
    );
    for expected in [
        "$query.$col3#7 AS `$col3` [STRING]",
        "$query.a#8 AS a [STRING]",
    ] {
        assert!(
            unmaterialized.contains(expected),
            "an array-scan USING key that is a field of the unnested value table still costs a \
             column id: upstream's ResolveColumnInUsing allocates $join_right.t1#6 for it and \
             ResolveUsing then uses the field expression directly, so #6 never appears and the \
             next id is #7. analyzer/testdata/join_using.test:1891 is this query (upstream \
             breaks the line before FROM) and its recording names $query.$col3#7 and \
             $query.a#8. Missing {expected} in:\n{unmaterialized}"
        );
    }
}
