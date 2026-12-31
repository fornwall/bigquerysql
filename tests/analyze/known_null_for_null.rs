use bigquerysql::resolved::Expr;
use bigquerysql::{AnalyzeOptions, SimpleCatalog, analyze_expression, parse_expression};

/// Whether the outermost operation of `sql` is known to be NULL for a NULL.
fn is_known(sql: &str) -> bool {
    let parsed = parse_expression(sql).expect("parses");
    let options = AnalyzeOptions::default();
    let analysis = analyze_expression(&parsed, sql, &SimpleCatalog::new(), &options, None, None);
    let analysis = analysis.unwrap_or_else(|error| panic!("{sql}: {error}"));
    let Expr::WithExpr(with) = analysis.expression() else {
        panic!("{sql} binds its operands")
    };
    with.expr.is_known_null_for_null()
}

/// `expr` over an operand of each type, none of which is a constant that the analyzer folds.
fn over_operands(expr: &str) -> String {
    format!(
        "WITH(s AS CONCAT('a'), i AS ABS(1), o AS NOT TRUE, j AS PARSE_JSON('1'), \
         d AS DATE_FROM_UNIX_DATE(1), ts AS TIMESTAMP_SECONDS(1), st AS STRUCT(i AS a, s AS b), \
         {expr})"
    )
}

#[test]
fn what_the_planner_knows_to_be_null_for_a_null() {
    for expr in [
        "ABS(i)",
        "i + 1",
        "i = 1",
        "s LIKE 'a'",
        "s || 'a'",
        "SAFE.SUBSTR(s, 1)",
        "CHAR_LENGTH(s)",
        "CEILING(i)",
        "STRING(j)",
        "j.a",
        "j[0]",
        "st.a",
        "EXTRACT(DATE FROM ts)",
        "TIMESTAMP(d)",
        "CAST(i AS FLOAT64)",
        "CAST(d AS STRING)",
        "CAST(s AS BYTES)",
        "SAFE_CAST(i AS BOOL)",
        "SAFE_CAST(d AS TIMESTAMP)",
        "CAST(st AS STRUCT<a FLOAT64, b INT64>).a",
    ] {
        assert!(is_known(&over_operands(expr)), "{expr}");
    }
}

#[test]
fn what_the_planner_does_not_know_to_be_null_for_a_null() {
    for expr in [
        "i",
        "POW(i, 2)",
        "NOT o",
        "o AND o",
        "i IN (1, 2)",
        "i IS NULL",
        "IF(o, i, i)",
        "IFNULL(i, 1)",
        "s LIKE ANY ('a', 'b')",
        "[i] || [i]",
        "[i][0]",
        "TO_JSON(i)",
        // The functions that these are other names of are known.
        "SUBSTRING(s, 1)",
        "CHARACTER_LENGTH(s)",
        "OCTET_LENGTH(s)",
        "STRING(d)",
        "EXTRACT(TIME FROM ts)",
        "DATETIME(ts)",
        "CAST(i AS BOOL)",
        "CAST(o AS INT64)",
        "CAST(s AS INT64)",
        "CAST(d AS TIMESTAMP)",
        "CAST(ts AS TIME)",
        "CAST(st AS STRUCT<a FLOAT64, b INT64>).b",
        "st = STRUCT(1, 'a')",
    ] {
        assert!(!is_known(&over_operands(expr)), "{expr}");
    }
}
