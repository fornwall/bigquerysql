use super::upstream;

#[test]
fn indexed_with_lookup_preserves_duplicate_and_shadowing_semantics() {
    let duplicate = upstream("WITH q AS (SELECT Key a, Key b FROM KeyValue) SELECT * FROM q");
    assert!(
        duplicate.contains("+-output_column_list=\n| +-q.a#4 AS a [INT64]\n| +-q.a#4 AS b [INT64]"),
        "first-name/last-column behavior moved:\n{duplicate}",
    );
    assert!(
        duplicate.contains("WithRefScan(column_list=q.[a#3, a#4], with_query_name=\"q\")"),
        "fresh WITH reference columns moved:\n{duplicate}",
    );

    let shadowed = upstream(
        "WITH q AS (SELECT 1 a) SELECT * FROM \
         (WITH Q_1 AS (SELECT 2 b), Q AS (SELECT b FROM Q_1) SELECT * FROM q), q",
    );
    assert!(
        shadowed.contains("with_query_name=\"Q_2\""),
        "unique alias collision numbering or spelling moved:\n{shadowed}",
    );
    assert!(
        shadowed.contains("Q_2.b") && shadowed.contains("q.a"),
        "inner shadow or restored outer definition moved:\n{shadowed}",
    );
}

#[test]
fn with_recursive_resolves_its_entries_into_the_scans_upstream_names() {
    let ordinary = upstream("WITH RECURSIVE q AS (SELECT 1 AS a) SELECT * FROM q");
    assert!(ordinary.contains("+-recursive=TRUE"));
    assert!(!ordinary.contains("RecursiveScan"));

    let forward =
        upstream("WITH RECURSIVE r AS (SELECT a FROM s), s AS (SELECT 2 a) SELECT a FROM r");
    assert!(
        forward.find("with_query_name=\"s\"") < forward.find("with_query_name=\"r\""),
        "dependency order, not written order:\n{forward}",
    );
    assert!(!forward.contains("RecursiveScan"));

    let recursive = upstream(
        "WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL \
         SELECT a + 1 FROM q WHERE a < 3) SELECT * FROM q",
    );
    for shape in [
        "RecursiveScan",
        "+-op_type=UNION_ALL",
        "RecursiveRefScan",
        "WithRefScan",
        "+-recursive=TRUE",
    ] {
        assert!(recursive.contains(shape), "missing {shape}:\n{recursive}");
    }
}
