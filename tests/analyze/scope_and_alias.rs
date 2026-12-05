use super::{assert_well_formed, catalog, err, resolved};
use bigquerysql::analyze;
use bigquerysql::{AnalysisKind, Error};

#[test]
fn a_locally_claimed_name_never_reaches_the_enclosing_querys_range_variables() {
    let e = err("SELECT (SELECT KeyValue.Key FROM (SELECT 1 AS KeyValue)) FROM KeyValue");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Cannot access field Key on a value with type INT64"),
        "{e:?}"
    );

    let dump = resolved("SELECT (SELECT Value FROM (SELECT 1 AS Value)) FROM KeyValue Value");
    assert!(!dump.contains("parameter_list"), "{dump}");
    assert!(dump.contains("Value#3 := Literal(Int64(1))"), "{dump}");

    let correlated = resolved("SELECT (SELECT T.x FROM KeyValue) FROM (SELECT 1 x, 2 y) T");
    assert!(correlated.contains("parameter_list: T.x#1"), "{correlated}");
}

#[test]
fn an_enclosing_querys_alias_is_not_a_duplicate_table_alias() {
    let dump = resolved("SELECT (SELECT 1 FROM KeyValue x, t y, KeyValue w) FROM KeyValue w");
    assert_eq!(dump.matches("JoinScan(INNER)").count(), 2, "{dump}");

    let e = err("SELECT 1 FROM KeyValue w, t w");
    assert!(
        matches!(&e, Error::Analysis { message, .. }
            if message == "Duplicate table alias w in the same FROM clause"),
        "{e:?}"
    );
}

#[test]
fn a_parenthesized_group_by_item_matches_a_select_alias() {
    let dump = resolved("SELECT Value AS x, COUNT(*) AS c FROM KeyValue GROUP BY (x), Value");
    assert_eq!(dump.matches("group_by:").count(), 1, "{dump}");
    assert!(
        dump.contains("x#4 := ColumnRef(KeyValue.Value#2)"),
        "{dump}"
    );

    let computed = resolved("SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY (a)");
    assert!(computed.contains("group_by: a#4 := $add("), "{computed}");
}

#[test]
fn a_parenthesized_group_by_item_is_located_at_the_item_not_the_paren() {
    for (sql, message, column) in [
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY ('a')",
            "Cannot GROUP BY literal values",
            46,
        ),
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY 'a'",
            "Cannot GROUP BY literal values",
            45,
        ),
        (
            "SELECT Key, COUNT(*) FROM KeyValue GROUP BY (5)",
            "GROUP BY is out of SELECT column number range: 5",
            46,
        ),
        (
            "SELECT Key, COUNT(*) AS c FROM KeyValue GROUP BY (c)",
            "Column c contains an aggregation function, which is not allowed in GROUP BY",
            51,
        ),
        (
            "SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY (a.b)",
            "Cannot GROUP BY field references from SELECT list alias a",
            58,
        ),
    ] {
        let e = err(sql);
        let Error::Analysis {
            message: got,
            position,
            ..
        } = &e
        else {
            panic!("{sql}: {e:?}");
        };
        assert_eq!(got, message, "{sql}");
        assert_eq!(position.expect("located").column, column, "{sql}");
    }

    for sql in [
        "SELECT Key, COUNT(*) FROM KeyValue GROUP BY (Key) ORDER BY ('a')",
        "SELECT Key, COUNT(*) FROM KeyValue GROUP BY (Key) ORDER BY 'a'",
    ] {
        let e = err(sql);
        let Error::Analysis {
            message, position, ..
        } = &e
        else {
            panic!("{sql}: {e:?}");
        };
        assert_eq!(message, "Cannot ORDER BY literal values", "{sql}");
        assert_eq!(position.expect("located").column, 60, "{sql}");
    }
    let dump = resolved("SELECT Key, COUNT(*) FROM KeyValue GROUP BY (Key) ORDER BY (2)");
    assert!(
        dump.contains("order_by: ColumnRef($aggregate.$agg1#3)"),
        "{dump}"
    );
}

#[test]
fn a_computed_select_alias_is_readable_inside_an_aggregate_in_having_and_order_by() {
    for sql in [
        "SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY a HAVING SUM(a) > 5",
        "SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY a ORDER BY SUM(a)",
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains("group_by: a#5 := ColumnRef($pre_groupby.a#4)"),
            "{sql}: {dump}"
        );
        assert!(
            dump.contains("$agg2#6 := sum(ColumnRef($pre_groupby.a#4) [INT64])"),
            "{sql}: {dump}"
        );
        assert!(
            dump.contains("a#4 := $add(ColumnRef(KeyValue.Key#1) [INT64], Literal(Int64(1))"),
            "{sql}: {dump}"
        );
    }

    let passthrough =
        resolved("SELECT Key AS a, COUNT(*) AS c FROM KeyValue GROUP BY a HAVING SUM(a) > 5");
    assert!(!passthrough.contains("$pre_groupby"), "{passthrough}");
    assert!(
        passthrough.contains("$agg2#5 := sum(ColumnRef(KeyValue.Key#1) [INT64])"),
        "{passthrough}"
    );

    let ungated = resolved("SELECT Key+1 AS a, COUNT(*) AS c FROM KeyValue GROUP BY a");
    assert!(!ungated.contains("$pre_groupby"), "{ungated}");
    assert!(ungated.contains("group_by: a#4 := $add("), "{ungated}");

    let internal = resolved("SELECT Key+1, COUNT(*) AS c FROM KeyValue GROUP BY 1 ORDER BY c");
    assert!(!internal.contains("$pre_groupby"), "{internal}");
    assert!(
        internal.contains("group_by: $col1#4 := $add("),
        "{internal}"
    );
}

#[test]
fn a_bare_correlated_column_is_not_recomputed() {
    let grouped = resolved(
        "SELECT (SELECT o.x AS c FROM KeyValue GROUP BY c ORDER BY o.x LIMIT 1) \
         FROM (SELECT 1 AS x) o",
    );
    assert!(!grouped.contains("$pre_groupby"), "{grouped}");
    assert!(
        grouped.contains("group_by: c#4 := ColumnRef(o.x#1, correlated)"),
        "{grouped}"
    );

    let analytic = resolved(
        "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x) FROM KeyValue LIMIT 1) \
         FROM (SELECT 1 AS x) o",
    );
    assert!(!analytic.contains("$partitionby"), "{analytic}");
    assert!(analytic.contains("parameter_list: o.x#1"), "{analytic}");
    assert!(analytic.contains("group PARTITION BY o.x#1"), "{analytic}");

    let correlated_key = resolved(
        "SELECT ARRAY(SELECT o.x + 1 FROM (SELECT 1) GROUP BY o.x) FROM (SELECT 1 AS x) o",
    );
    assert!(
        correlated_key.contains("group_by: x#3 := ColumnRef(o.x#1, correlated)")
            && correlated_key.contains("$col1#4 := $add(ColumnRef(o.x#1, correlated)"),
        "a GROUP BY over a column correlated to the enclosing query groups by the correlated \
         reference itself, and the subquery's own body keeps reading that reference rather than \
         the key it just made — upstream builds exactly this tree, checked through \
         `bigquerysql-compliance`'s `tests/upstream_analyze`:\n{correlated_key}"
    );
}

#[test]
fn a_group_by_expression_reuses_the_column_the_precompute_already_built() {
    let dump =
        resolved("SELECT x + x AS c FROM (SELECT 1 AS x, 2 AS y) T GROUP BY x + x ORDER BY 1 DESC");
    assert!(
        dump.contains("group_by: $groupbycol1#") && dump.contains("ColumnRef($pre_groupby.c#"),
        "{dump}"
    );
    assert_eq!(dump.matches("$add(").count(), 1, "{dump}");
}

#[test]
fn a_duplicated_select_alias_is_ambiguous_inside_an_aggregates_arguments() {
    for sql in [
        "select count(Key) as b, Key as b from KeyValue group by Key having sum(b) > 5",
        "select Key as b, count(Key) as b from KeyValue group by Key having sum(b) > 5",
        "select sum(Key) as b, count(Key) as b from KeyValue having sum(b) > 5",
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message, .. } if message == "Column name b is ambiguous"),
            "{sql}: {e:?}"
        );
    }
}

#[test]
fn an_order_by_after_a_set_operation_sees_the_enclosing_query() {
    let dump =
        resolved("SELECT (SELECT 1 a UNION ALL SELECT 2 ORDER BY Key LIMIT 1) FROM KeyValue");
    assert!(dump.contains("parameter_list: KeyValue.Key#1"), "{dump}");
    assert!(
        dump.contains("$orderbycol1#6 := ColumnRef(KeyValue.Key#1, correlated)"),
        "{dump}"
    );
    let local = resolved("SELECT (SELECT 1 a UNION ALL SELECT 2 ORDER BY a LIMIT 1) FROM KeyValue");
    assert!(!local.contains("parameter_list"), "{local}");
}

#[test]
fn except_all_and_intersect_all_are_refused_the_way_the_service_refuses_them() {
    for (sql, message) in [
        (
            "SELECT 1 EXCEPT ALL SELECT 2",
            "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
        ),
        (
            "SELECT 1 INTERSECT ALL SELECT 2",
            "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
        ),
    ] {
        let e = err(sql);
        let Error::Analysis {
            message: got,
            span,
            position,
            kind,
            ..
        } = &e
        else {
            panic!("{sql}: {e:?}");
        };
        assert_eq!(got, message, "{sql}");
        assert!(span.is_none() && position.is_none(), "{sql}: {e:?}");
        assert_eq!(*kind, AnalysisKind::FeatureNotEnabled, "{sql}");
    }

    for sql in [
        "SELECT 1 UNION ALL SELECT 2",
        "SELECT 1 EXCEPT DISTINCT SELECT 2",
        "SELECT 1 INTERSECT DISTINCT SELECT 2",
    ] {
        assert!(analyze(sql, &catalog()).is_ok(), "{sql}");
    }

    for (sql, message) in [
        (
            "SELECT 1 EXCEPT ALL SELECT 'a'",
            "Column 1 in EXCEPT ALL has incompatible types: INT64, STRING",
        ),
        (
            "SELECT 1 EXCEPT ALL SELECT 2, 3",
            "Queries in EXCEPT ALL have mismatched column count; query 1 has 1 column, query 2 \
             has 2 columns",
        ),
        (
            "SELECT 1 EXCEPT ALL SELECT 2 ORDER BY nonesuch",
            "Unrecognized name: nonesuch",
        ),
    ] {
        let e = err(sql);
        assert!(
            matches!(&e, Error::Analysis { message: got, .. } if got == message),
            "{sql}: {e:?}"
        );
    }
}

#[test]
fn service_verified_acceptances_the_engines_ffi_configuration_refuses() {
    for sql in [
        "SELECT CAST(1 AS BIGNUMERIC)",
        "SELECT BIGNUMERIC '1'",
        "SELECT SAFE_ADD(BIGNUMERIC '1', BIGNUMERIC '2')",
        "SELECT CAST(BIGNUMERIC '1e30' AS NUMERIC)",
        "CREATE TABLE ds.bn (x BIGNUMERIC)",
        "SELECT x FROM UNNEST([1,2,3]) AS x QUALIFY ROW_NUMBER() OVER (ORDER BY x) = 1",
    ] {
        let stmt = analyze(sql, &catalog())
            .unwrap_or_else(|e| panic!("{sql}: the service accepts this, and it answered {e:?}"))
            .into_statement();
        assert_well_formed(sql, &stmt);
    }
}

#[test]
fn a_with_entrys_body_cannot_reach_the_enclosing_query() {
    let e = err("select (WITH q AS (select T.x) select * from q) from (select 1 x, 2 y) T");
    assert!(
        matches!(&e, Error::Analysis { message, .. } if message == "Unrecognized name: T"),
        "{e:?}"
    );

    let dump =
        resolved("select (WITH q AS (select 1 z) select z + T.x from q) from (select 1 x, 2 y) T");
    assert!(dump.contains("parameter_list: T.x#1"), "{dump}");
}
