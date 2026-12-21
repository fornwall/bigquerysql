use super::{assert_outcomes, catalog, rejected, rejected_with, resolved};
use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{AnalyzeOptions, QueryParameters, Type};

#[test]
fn both_not_equal_spellings_lower_to_the_same_builtin() {
    assert_eq!(
        resolved("SELECT x <> 0 AS d FROM t"),
        resolved("SELECT x != 0 AS d FROM t"),
    );
}

#[test]
fn a_logical_chain_is_one_variadic_call() {
    let long = format!("SELECT {} AS c", vec!["true"; 500].join(" AND "));
    assert!(resolved(&long).contains("c := $query.c#1 [BOOL]"));
}

#[test]
fn safe_prefix_becomes_an_error_mode_on_the_call() {
    assert_eq!(
        resolved("SELECT saFE.SUBSTR(label, 1) AS n FROM t"),
        resolved("SELECT SAFE.SUBSTR(label, 1) AS n FROM t")
    );
}

#[test]
fn arithmetic_mismatches_list_every_overload() {
    let divide = rejected("SELECT 'a' / true").message().to_string();
    assert!(
        divide.starts_with(
            "No matching signature for operator /\n  \
             Argument types: STRING, BOOL\n  \
             Signature: FLOAT64 / FLOAT64\n    \
             Argument 1: Unable to coerce type STRING to expected type FLOAT64"
        ),
        "{divide}"
    );
}

#[test]
fn a_cast_string_operand_lists_overloads_instead_of_folding() {
    let plus = rejected("SELECT CAST('2020-01-01' AS STRING) + 1").to_string();
    let minus = rejected("SELECT CAST('2020-01-01' AS STRING) - 1").to_string();
    for (reply, head) in [
        (
            &plus,
            "No matching signature for operator +\n  \
             Argument types: STRING, INT64\n  \
             Signature: INT64 + INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64",
        ),
        (
            &minus,
            "No matching signature for operator -\n  \
             Argument types: STRING, INT64\n  \
             Signature: INT64 - INT64\n    \
             Argument 1: Unable to coerce type STRING to expected type INT64\n  \
             Signature: NUMERIC - NUMERIC",
        ),
    ] {
        assert!(
            reply.starts_with(head) && reply.ends_with(" at [1:8]"),
            "{reply}"
        );
    }
    assert_outcomes(&[
        ("SELECT CAST(NULL AS STRING) + 1", plus.as_str()),
        (
            "SELECT CAST('2020-01-02' AS STRING) - CAST('2020-01-01' AS STRING)",
            &minus.replace(
                "Argument types: STRING, INT64",
                "Argument types: STRING, STRING",
            ),
        ),
    ]);
}

#[test]
fn timestamp_from_unix_functions_are_not_implemented() {
    for name in [
        "TIMESTAMP_FROM_UNIX_SECONDS",
        "TIMESTAMP_FROM_UNIX_MILLIS",
        "TIMESTAMP_FROM_UNIX_MICROS",
    ] {
        let refusal = format!("Function {name} is not yet implemented");
        let calls = [
            format!("SELECT {name}(1)"),
            format!("SELECT {name}()"),
            format!("SELECT {name}(1, 2)"),
            format!("SELECT {name}('x')"),
            format!("SELECT {name}(nosuchcolumn)"),
            format!("SELECT {name}(nosuchfunction(1))"),
            format!("SELECT SAFE.{name}(1)"),
            format!("SELECT {name}(DISTINCT 1)"),
            format!("SELECT {name}(1) OVER () FROM UNNEST([1]) AS x"),
            format!("SELECT {name}(1), 1 + 'a'"),
            format!("CREATE VIEW v2 AS SELECT {name}(1) AS a"),
        ];
        let cases: Vec<_> = calls.iter().map(|sql| (sql, refusal.as_str())).collect();
        assert_outcomes(&cases);
        assert_outcomes(&[
            (
                format!("SELECT 1 + 'a', {name}(1)"),
                "Could not cast literal \"a\" to type DATE at [1:12]",
            ),
            (
                format!("SELECT nosuchcolumn, {name}(1)"),
                "Unrecognized name: nosuchcolumn at [1:8]",
            ),
        ]);
    }
}

#[test]
fn subscript_wrappers_are_not_functions() {
    for (name, kind, argument) in [
        ("OFFSET", "array", "position"),
        ("ORDINAL", "array", "position"),
        ("SAFE_OFFSET", "array", "position"),
        ("SAFE_ORDINAL", "array", "position"),
        ("KEY", "map", "key"),
        ("SAFE_KEY", "map", "key"),
    ] {
        assert_outcomes(&[(
            format!("SELECT {name}(0)"),
            format!(
                "{name} is not a function. It can only be used for {kind} element access \
                 using {kind}[{name}({argument})] at [1:8]"
            )
            .as_str(),
        )]);
    }
}

#[test]
fn concat_operator_lists_its_four_overloads() {
    let listing = |types: &str| {
        format!(
            "No matching signature for operator ||\n  \
             Argument types: {types}\n  \
             Signature: STRING || ([STRING, ...])\n    \
             Argument 1: Unable to coerce type BYTES to expected type STRING\n  \
             Signature: BYTES || ([BYTES, ...])\n    \
             Argument 2: Unable to coerce type STRING to expected type BYTES\n  \
             Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
             Argument 1: expected array type but found BYTES\n  \
             Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    \
             Argument 1: expected GRAPH_PATH, found BYTES at [1:8]"
        )
    };
    assert_outcomes(&[
        ("SELECT b'a' || 'b'", listing("BYTES, STRING").as_str()),
        (
            "SELECT b'a' || 'b' || 'c'",
            listing("BYTES, STRING, STRING").as_str(),
        ),
    ]);
}

#[test]
fn concat_rejections_name_the_failing_slot() {
    let supertype = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                     Unable to find common supertype for templated argument <T1>\n      \
                     Input types for <T1>: {INT64, STRING}";
    let inferred = "Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
                    Unable to coerce type ARRAY<INT64> to inferred array type \
                    ARRAY<FLOAT64> for argument <array<T1>>";
    for (sql, array_mismatch, first) in [
        ("SELECT [1] || ['a']", supertype, "ARRAY<INT64>"),
        ("SELECT ['a'] || [1]", supertype, "ARRAY<STRING>"),
        ("SELECT [1] || [1.5]", inferred, "ARRAY<INT64>"),
        ("SELECT [1.5] || [1]", inferred, "ARRAY<FLOAT64>"),
        (
            "SELECT [x] || [y] FROM (SELECT 1 AS x, 2.5 AS y)",
            inferred,
            "ARRAY<INT64>",
        ),
        (
            "SELECT [x] || [y] FROM (SELECT 'a' AS x, b'b' AS y)",
            "Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {STRING, BYTES}",
            "ARRAY<STRING>",
        ),
        (
            "SELECT [1] || [2] || 'a'",
            "Argument 3: expected array type but found STRING",
            "ARRAY<INT64>",
        ),
        (
            "SELECT STRUCT(1 AS a) || 'b'",
            "Argument 1: expected array type but found STRUCT<a INT64>",
            "STRUCT<a INT64>",
        ),
        (
            "SELECT JSON '1' || 'b'",
            "Argument 1: expected array type but found JSON",
            "JSON",
        ),
    ] {
        let tail = format!(
            "{array_mismatch}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    \
             Argument 1: expected GRAPH_PATH, found {first}"
        );
        let got = rejected(sql).message().to_string();
        assert!(got.ends_with(&tail), "for `{sql}`: {got}");
    }
    for (sql, part) in [
        (
            "SELECT 'a' || 'b' || b'c'",
            "Argument 3: Unable to coerce type BYTES to expected type STRING",
        ),
        (
            "SELECT NULL || b'a' || 'c'",
            "No matching signature for operator ||\n  Argument types: NULL, BYTES, STRING",
        ),
        (
            "SELECT ['a'] || [] || [1]",
            "Argument types: ARRAY<STRING>, [], ARRAY<INT64>",
        ),
    ] {
        let got = rejected(sql).message().to_string();
        assert!(got.contains(part), "for `{sql}`: {got}");
    }
}

#[test]
fn diagnostic_type_sets_keep_literals_and_parameters_apart() {
    let options = AnalyzeOptions::default()
        .with_query_parameters(QueryParameters::named([("p", Type::String)]));
    for (sql, tail) in [
        (
            "SELECT COALESCE(@p, x, 1) FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING, STRING} [at 1:8]",
        ),
        (
            "SELECT 1 BETWEEN @p AND x FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING, STRING} [at 1:10]",
        ),
        (
            "SELECT [@p] || [x] || [1] FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, \
             ...])\n    Argument 1: expected GRAPH_PATH, found ARRAY<STRING> [at 1:8]",
        ),
    ] {
        let got = rejected_with(&catalog(), sql, &options).upstream_string();
        assert!(got.ends_with(tail), "for `{sql}`: {got}");
    }
    for (sql, tail) in [
        (
            "SELECT COALESCE(x, y, 1) FROM (SELECT 'a' AS x, 'b' AS y)",
            "Input types for <T1>: {INT64, STRING}",
        ),
        (
            "SELECT COALESCE(ARRAY<INT64>[], [1], 'a')",
            "Input types for <T1>: {STRING, ARRAY<INT64>, ARRAY<INT64>}",
        ),
        (
            "SELECT COALESCE(CAST(NULL AS STRING), x, 1) FROM (SELECT 'a' AS x)",
            "Input types for <T1>: {INT64, STRING}",
        ),
        (
            "SELECT COALESCE(CAST(NULL AS STRING), 'a', 1)",
            "Input types for <T1>: {INT64, STRING, STRING}",
        ),
        (
            "SELECT COALESCE(CAST('a' AS STRING), x, 1) FROM (SELECT 'b' AS x)",
            "Input types for <T1>: {INT64, STRING}",
        ),
        (
            "SELECT COALESCE(DATE '2020-01-01', d, 1) FROM (SELECT CURRENT_DATE() AS d)",
            "Input types for <T1>: {INT64, DATE}",
        ),
    ] {
        let got = rejected(sql).message().to_string();
        assert!(got.ends_with(tail), "for `{sql}`: {got}");
    }
}

#[test]
fn literal_null_operands_are_refused_after_the_call_resolves() {
    // An operand no overload accepts fails the call before the literal NULL is examined.
    for (sql, head) in [
        (
            "SELECT b'a' + NULL",
            "No matching signature for operator +\n  Argument types: BYTES, NULL",
        ),
        (
            "SELECT NULL + b'a'",
            "No matching signature for operator +\n  Argument types: NULL, BYTES",
        ),
        (
            "SELECT TRUE + NULL",
            "No matching signature for operator +\n  Argument types: BOOL, NULL",
        ),
        (
            "SELECT [1] + NULL",
            "No matching signature for operator +\n  Argument types: ARRAY<INT64>, NULL",
        ),
        (
            "SELECT STRUCT(1 AS a) + NULL",
            "No matching signature for operator +\n  Argument types: STRUCT<a INT64>, NULL",
        ),
        (
            "SELECT CAST(NULL AS INT64) + b'a'",
            "No matching signature for operator +\n  Argument types: INT64, BYTES",
        ),
        (
            "SELECT 1 NOT LIKE NULL",
            "No matching signature for operator LIKE for argument types: INT64, NULL",
        ),
    ] {
        let got = rejected(sql).message().to_string();
        assert!(got.starts_with(head), "for `{sql}`: {got}");
    }
}

#[test]
fn is_true_and_is_false_list_their_bool_signature() {
    let listing = |op: &str, ty: &str| {
        format!(
            "No matching signature for operator {op}\n  \
             Argument types: {ty}\n  \
             Signature: (BOOL) {op}\n    \
             Argument 1: Unable to coerce type {ty} to expected type BOOL"
        )
    };
    let mut cases = Vec::new();
    for (sql, ty) in [
        ("SELECT 1.5 IS TRUE", "FLOAT64"),
        ("SELECT [1] IS TRUE", "ARRAY<INT64>"),
        ("SELECT STRUCT(1 AS a) IS TRUE", "STRUCT<a INT64>"),
        (
            "SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) IS TRUE",
            "STRUCT<a INT64, b INT64, c INT64, ...>",
        ),
        (
            "SELECT STRUCT(1 AS `sel ect`) IS TRUE",
            "STRUCT<`sel ect` INT64>",
        ),
        ("SELECT CAST(NULL AS INT64) IS TRUE", "INT64"),
        ("SELECT 1 IS NOT TRUE", "INT64"),
    ] {
        cases.push((sql, format!("{} at [1:8]", listing("IS TRUE", ty))));
    }
    let is_false = format!("{} at [1:8]", listing("IS FALSE", "INT64"));
    cases.push(("SELECT 1 IS FALSE", is_false.clone()));
    cases.push(("SELECT 1 IS NOT FALSE", is_false));
    assert_outcomes(&cases);
}

#[test]
fn is_distinct_from_lists_its_templated_signature() {
    let listing = |name: &str, args: &str, set: &str| {
        format!(
            "No matching signature for operator {name}\n  \
             Argument types: {args}\n  \
             Signature: T1 {name} T1\n    \
             Unable to find common supertype for templated argument <T1>\n      \
             Input types for <T1>: {set}"
        )
    };
    let mut cases = Vec::new();
    for (sql, args, set) in [
        (
            "SELECT 1.5 IS DISTINCT FROM 'a'",
            "FLOAT64, STRING",
            "{DOUBLE, STRING}",
        ),
        (
            "SELECT b'a' IS DISTINCT FROM 'a'",
            "BYTES, STRING",
            "{STRING, BYTES}",
        ),
        (
            "SELECT DATE '2020-01-01' IS DISTINCT FROM 1",
            "DATE, INT64",
            "{INT64, DATE}",
        ),
        (
            "SELECT CAST(NULL AS STRING) IS DISTINCT FROM 1",
            "STRING, INT64",
            "{INT64, STRING}",
        ),
        (
            "SELECT [1] IS DISTINCT FROM 'a'",
            "ARRAY<INT64>, STRING",
            "{STRING, ARRAY<INT64>}",
        ),
        (
            "SELECT [1] IS DISTINCT FROM STRUCT(1 AS a)",
            "ARRAY<INT64>, STRUCT<a INT64>",
            "{ARRAY<INT64>, STRUCT<a INT64>}",
        ),
        (
            "SELECT STRUCT(1 AS a, 2 AS b, 3 AS c, 4 AS d) IS DISTINCT FROM 'a'",
            "STRUCT<a INT64, b INT64, c INT64, ...>, STRING",
            "{STRING, STRUCT<a INT64, b INT64, c INT64, ...>}",
        ),
        (
            "SELECT [1] IS DISTINCT FROM ['a']",
            "ARRAY<INT64>, ARRAY<STRING>",
            "{ARRAY<INT64>, ARRAY<STRING>}",
        ),
        (
            "SELECT CAST(NULL AS GEOGRAPHY) IS DISTINCT FROM 'a'",
            "GEOGRAPHY, STRING",
            "{STRING, GEOGRAPHY}",
        ),
    ] {
        cases.push((
            sql.to_string(),
            format!("{} at [1:8]", listing("IS DISTINCT FROM", args, set)),
        ));
        cases.push((
            sql.replace(" IS DISTINCT FROM ", " IS NOT DISTINCT FROM "),
            format!("{} at [1:8]", listing("IS NOT DISTINCT FROM", args, set)),
        ));
    }
    cases.push((
        "SELECT [1] IS NOT DISTINCT FROM [1.5]".to_string(),
        format!(
            "{} at [1:8]",
            listing(
                "IS NOT DISTINCT FROM",
                "ARRAY<INT64>, ARRAY<FLOAT64>",
                "{ARRAY<DOUBLE>, ARRAY<INT64>}",
            )
        ),
    ));
    assert_outcomes(&cases);
}

#[test]
fn grouping_is_not_defined_for_ungroupable_types() {
    let mut cases = Vec::new();
    for ty in [
        "ARRAY<GEOGRAPHY>",
        "STRUCT<a GEOGRAPHY>",
        "STRUCT<s STRUCT<g GEOGRAPHY>>",
        "ARRAY<JSON>",
    ] {
        cases.push((
            format!("SELECT CAST(NULL AS {ty}) IS DISTINCT FROM CAST(NULL AS {ty})"),
            format!("Grouping is not defined for arguments of type {ty} at [1:8]"),
        ));
    }
    assert_outcomes(&cases);
}
