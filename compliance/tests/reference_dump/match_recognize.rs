use super::upstream;
#[test]
fn upstream_format_matches_match_recognize_state_lowering() {
    assert_eq!(
        upstream(
            "SELECT first_a, match_no FROM KeyValue MATCH_RECOGNIZE(
               ORDER BY Key
               MEASURES first(A.Key) AS first_a, match_number() AS match_no
               PATTERN (A+)
               DEFINE A AS Key > PREV(Key)
               OPTIONS(use_longest_match = true))"
        ),
        "\
QueryStmt
+-output_column_list=
| +-$match_recognize.first_a#8 AS first_a [INT64]
| +-$match_recognize.match_no#9 AS match_no [INT64]
+-query=
  +-ProjectScan
    +-column_list=$match_recognize.[first_a#8, match_no#9]
    +-input_scan=
      +-ProjectScan
        +-column_list=$match_recognize.[first_a#8, match_no#9]
        +-expr_list=
        | +-first_a#8 := ColumnRef(type=INT64, column=$aggregate.$agg1#7)
        | +-match_no#9 := ColumnRef(type=INT64, column=$match_recognize.$match_number#4)
        +-input_scan=
          +-MatchRecognizeScan
            +-column_list=[$aggregate.$agg1#7, $match_recognize.$match_number#4, $match_recognize.$match_row_number#5]
            +-input_scan=
            | +-TableScan(column_list=[KeyValue.Key#1], table=KeyValue, column_index_list=[0])
            +-option_list=
            | +-use_longest_match := Literal(type=BOOL, value=true)
            +-analytic_function_group_list=
            | +-AnalyticFunctionGroup
            |   +-order_by=
            |   | +-WindowOrdering
            |   |   +-order_by_item_list=
            |   |     +-OrderByItem
            |   |       +-column_ref=
            |   |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            |   +-analytic_function_list=
            |     +-$analytic1#3 :=
            |       +-AnalyticFunctionCall(GoogleSQL:lag(INT64, optional(0) INT64) -> INT64)
            |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            +-pattern_variable_definition_list=
            | +-MatchRecognizeVariableDefinition
            |   +-name=\"A\"
            |   +-predicate=
            |     +-FunctionCall(GoogleSQL:$greater(INT64, INT64) -> BOOL)
            |       +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            |       +-ColumnRef(type=INT64, column=$analytic.$analytic1#3)
            +-pattern=
            | +-MatchRecognizePatternQuantification
            |   +-operand=
            |   | +-MatchRecognizePatternVariableRef(name=\"A\")
            |   +-lower_bound=
            |   | +-Literal(type=INT64, value=1)
            |   +-is_reluctant=FALSE
            +-after_match_skip_mode=END_OF_MATCH
            +-measure_group_list=
            | +-MeasureGroup
            |   +-pattern_variable_ref=
            |   | +-MatchRecognizePatternVariableRef(name=\"A\")
            |   +-aggregate_list=
            |     +-$agg1#7 :=
            |       +-AggregateFunctionCall(GoogleSQL:first(INT64) -> INT64)
            |         +-ColumnRef(type=INT64, column=KeyValue.Key#1)
            |         +-order_by_item_list=
            |           +-OrderByItem
            |             +-column_ref=
            |               +-ColumnRef(type=INT64, column=$match_recognize.$match_row_number#5)
            +-match_number_column=$match_recognize.$match_number#4
            +-match_row_number_column=$match_recognize.$match_row_number#5
            +-classifier_column=$match_recognize.$classifier#6
"
    );
}

#[test]
fn match_recognize_navigation_state_groups_and_options_resolve() {
    let sql = "SELECT * FROM t MATCH_RECOGNIZE(
        PARTITION BY x
        ORDER BY x
        MEASURES
          x AS partition_value,
          first(A.x) AS first_a,
          last(B.x) AS last_b,
          min(A.x) + max(B.x) AS extrema,
          match_number() AS match_no,
          any_value(match_row_number()) AS row_no,
          any_value(classifier()) AS class
        PATTERN (A+ B+)
        DEFINE
          A AS x > PREV(x),
          B AS x < NEXT(x, 2)
        OPTIONS(use_longest_match = true))";
    let dump = upstream(sql);
    assert!(
        dump.contains("use_longest_match := Literal(type=BOOL, value=true)"),
        "{dump}"
    );
    assert!(
        dump.contains("AnalyticFunctionCall(GoogleSQL:lag"),
        "{dump}"
    );
    assert!(
        dump.contains("AnalyticFunctionCall(GoogleSQL:lead"),
        "{dump}"
    );
    assert!(
        dump.contains("MatchRecognizePatternVariableRef(name=\"A\")"),
        "{dump}"
    );
    assert!(
        dump.contains("MatchRecognizePatternVariableRef(name=\"B\")"),
        "{dump}"
    );
    assert!(dump.contains("$match_number"), "{dump}");
    assert!(dump.contains("$match_row_number"), "{dump}");
    assert!(dump.contains("$classifier"), "{dump}");
}
