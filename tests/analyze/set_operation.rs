use super::{
    ACCEPTED_OUTRIGHT, assert_messages, assert_service_replies, assert_unsupported,
    assert_upstream_replies, catalog, err, resolved,
};
use bigquerysql::resolved as r;
use bigquerysql::{AnalysisKind, analyze};

#[test]
fn a_set_operation_resolves_into_one_scan_with_an_item_per_branch() {
    let three = resolved("SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3");
    assert_eq!(three.matches("SetOperationScan").count(), 1);
    assert_eq!(three.matches("input:").count(), 3);

    for (sql, label, producer) in [
        (
            "SELECT 1 UNION DISTINCT SELECT 2",
            "UNION_DISTINCT",
            "$union_distinct",
        ),
        (
            "SELECT 1 INTERSECT DISTINCT SELECT 2",
            "INTERSECT_DISTINCT",
            "$intersect_distinct",
        ),
        (
            "SELECT 1 EXCEPT DISTINCT SELECT 2",
            "EXCEPT_DISTINCT",
            "$except_distinct",
        ),
    ] {
        let dump = resolved(sql);
        assert!(
            dump.contains(&format!("SetOperationScan({label})")),
            "{sql}"
        );
        assert!(dump.contains(&format!("{producer}.$col1")), "{sql}");
    }
}

#[test]
fn set_operation_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "SELECT 1, 2 UNION ALL SELECT 1, 2, 3",
            "ERROR: Queries in UNION ALL have mismatched column count; query 1 has 2 columns, \
             query 2 has 3 columns [at 1:23]",
        ),
        (
            "SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 1, 2",
            "ERROR: Queries in UNION ALL have mismatched column count; query 1 has 1 column, \
             query 3 has 2 columns [at 1:39]",
        ),
        (
            "SELECT 1 UNION ALL SELECT 'a'",
            "ERROR: Column 1 in UNION ALL has incompatible types: INT64, STRING [at 1:20]",
        ),
        (
            "SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 'a'",
            "ERROR: Column 1 in UNION ALL has incompatible types: INT64, INT64, STRING [at 1:20]",
        ),
        (
            "SELECT 1 UNION ALL SELECT 2 INTERSECT ALL SELECT 3",
            "ERROR: Syntax error: Different set operations cannot be used in the same query \
             without using parentheses for grouping [at 1:29]",
        ),
        (
            "SELECT 1 UNION ALL SELECT 2 UNION DISTINCT SELECT 3",
            "ERROR: Syntax error: Different set operations cannot be used in the same query \
             without using parentheses for grouping [at 1:29]",
        ),
        (
            "SELECT 1 UNION @{key=3} ALL SELECT 2 UNION @{key=4} ALL SELECT 3",
            "ERROR: Syntax error: Hints on set operations must appear on the first  operation. \
             [at 1:44]",
        ),
        (
            "SELECT 1 LEFT UNION ALL SELECT 2",
            "ERROR: LEFT in set operations cannot be used without CORRESPONDING [at 1:10]",
        ),
    ]);
}

#[test]
fn by_name_set_operation_rejections_match_upstream() {
    assert_upstream_replies(&[
        (
            "SELECT 1 UNION ALL CORRESPONDING SELECT 2",
            "ERROR: Anonymous columns are not allowed in set operations when CORRESPONDING is \
             used: query 1, column 1 [at 1:1]",
        ),
        (
            "SELECT 1 UNION ALL BY NAME SELECT 2",
            "ERROR: Anonymous columns are not allowed in set operations when BY NAME is used: \
             query 1, column 1 [at 1:1]",
        ),
        (
            "SELECT 1 AS a, 2 AS a UNION ALL CORRESPONDING SELECT 3 AS a",
            "ERROR: Duplicate columns found when using CORRESPONDING in set operations: a in \
             query 1 [at 1:1]",
        ),
        (
            "SELECT 1 AS a UNION ALL CORRESPONDING SELECT 2 AS b",
            "ERROR: Queries of the set operation using CORRESPONDING do not have any columns in \
             common [at 1:15]",
        ),
        (
            "SELECT 1 AS a UNION ALL BY NAME SELECT 2 AS b",
            "ERROR: BY NAME requires all input queries to have identical column names, but query \
             1 has [a] and query 2 has [b] [at 1:15]",
        ),
        (
            "SELECT 1 AS a, 2 AS b UNION ALL STRICT CORRESPONDING SELECT 2 AS b, 3 AS c",
            "ERROR: STRICT CORRESPONDING requires all input queries to have identical column \
             names, but query 1 has [a, b] and query 2 has [b, c] [at 1:23]",
        ),
        (
            "SELECT 1 AS a LEFT UNION ALL CORRESPONDING SELECT 2 AS b",
            "ERROR: Query 2 of the set operation with LEFT mode does not share any common columns \
             with query 1 [at 1:20]",
        ),
        (
            "SELECT 1 AS a UNION ALL CORRESPONDING SELECT 'x' AS a",
            "ERROR: Column a in UNION ALL has incompatible types: INT64, STRING [at 1:39]",
        ),
        (
            "SELECT 1 AS a UNION ALL CORRESPONDING BY (a, a) SELECT 2 AS a",
            "ERROR: Duplicate identifiers are not allowed in the CORRESPONDING BY list: a \
             [at 1:46]",
        ),
        (
            "SELECT 1 AS a, 2 AS a UNION ALL CORRESPONDING BY (a) SELECT 3 AS a",
            "ERROR: The column name a from the CORRESPONDING BY list appears multiple times in \
             query 1 [at 1:1]",
        ),
        (
            "SELECT 1 UNION ALL CORRESPONDING BY (a) SELECT 2 AS a",
            "ERROR: The column name a from the CORRESPONDING BY list does not appear in query 1. \
             All columns in the BY list must appear in each input query unless FULL CORRESPONDING \
             or LEFT CORRESPONDING is specified [at 1:38]",
        ),
        (
            "SELECT 1 AS a FULL UNION ALL CORRESPONDING BY (c) SELECT 2 AS b",
            "ERROR: The column name c from the CORRESPONDING BY list does not appear in any input \
             queries. [at 1:48]",
        ),
        (
            "SELECT 1 AS a LEFT UNION ALL CORRESPONDING BY (b) SELECT 2 AS b",
            "ERROR: The column name 'b' from the LEFT CORRESPONDING BY list must appear in \
             query 1 [at 1:48]",
        ),
        (
            "SELECT 1 AS a UNION ALL BY NAME ON (b) SELECT 2 AS a",
            "ERROR: Query 1 must share the same set of column names as the ON list when using \
             BY NAME ON [at 1:1]",
        ),
        (
            "SELECT 1 AS a UNION ALL CORRESPONDING SELECT 2 AS a UNION ALL SELECT 3 AS a",
            "ERROR: Different set operation modifiers cannot be used in the same query without \
             using parentheses for grouping [at 1:25]",
        ),
        (
            "SELECT 1 AS a UNION ALL BY NAME SELECT 2 AS a UNION ALL CORRESPONDING SELECT 3 AS a",
            "ERROR: Different set operation modifiers cannot be used in the same query without \
             using parentheses for grouping [at 1:57]",
        ),
        (
            "SELECT 1 AS a LEFT UNION ALL CORRESPONDING SELECT 2 AS a \
             UNION ALL CORRESPONDING SELECT 3 AS a",
            "ERROR: Different set operation modifiers (LEFT and INNER) cannot be used in the same \
             query without using parentheses for grouping [at 1:15]",
        ),
        (
            "SELECT 1 AS a UNION ALL CORRESPONDING BY (a) SELECT 2 AS a \
             UNION ALL CORRESPONDING BY (b) SELECT 3 AS b",
            "ERROR: Different CORRESPONDING BY lists cannot be used in the same query without \
             using parentheses for grouping [at 1:87]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS a UNION ALL CORRESPONDING \
             SELECT a + 1 AS a FROM t WHERE a < 3) SELECT * FROM t",
            "ERROR: Only STRICT CORRESPONDING is supported in recursive queries [at 1:36]",
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS a UNION ALL BY NAME ON (a) \
             SELECT a + 1 AS a FROM t WHERE a < 3) SELECT * FROM t",
            "ERROR: Only BY NAME is supported in recursive queries [at 1:36]",
        ),
    ]);
}

#[test]
fn except_all_and_intersect_all_are_refused_unpositioned() {
    assert_service_replies(&[
        (
            "SELECT 1 EXCEPT ALL SELECT 2",
            "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
        ),
        (
            "SELECT 1 INTERSECT ALL SELECT 2",
            "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
        ),
        ("SELECT 1 UNION ALL SELECT 2", ACCEPTED_OUTRIGHT),
        ("SELECT 1 EXCEPT DISTINCT SELECT 2", ACCEPTED_OUTRIGHT),
        ("SELECT 1 INTERSECT DISTINCT SELECT 2", ACCEPTED_OUTRIGHT),
    ]);
    for sql in [
        "SELECT 1 EXCEPT ALL SELECT 2",
        "SELECT 1 INTERSECT ALL SELECT 2",
    ] {
        assert_eq!(
            err(sql).analysis_kind(),
            Some(AnalysisKind::FeatureNotEnabled)
        );
    }
}

#[test]
fn the_all_quantifier_is_refused_once_the_statement_resolves_where_the_query_walk_meets_it() {
    const INTERSECT_ALL: &str =
        "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.";
    const EXCEPT_ALL: &str = "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.";
    const SAFE_MD5: &str = "SAFE with function md5 is not supported.";
    // dry runs against bigquerytest-503519, 2026-12-08: every resolver error and the refusals
    // checked before the query walk outrank the quantifier; the walk refuses it on reaching
    // the operation, before its inputs, so an earlier sibling's violation wins and a later or
    // inner one loses, as do the rules checked after the walk
    assert_service_replies(&[
        (
            "SELECT x FROM (SELECT 1 x INTERSECT ALL SELECT 1) WHERE nope",
            "Unrecognized name: nope at [1:57]",
        ),
        (
            "SELECT 1 INTERSECT ALL SELECT 1 ORDER BY nope",
            "Unrecognized name: nope at [1:42]",
        ),
        (
            "SELECT 1 x |> INTERSECT ALL (SELECT 1) |> WHERE nope",
            "Unrecognized name: nope at [1:49]",
        ),
        (
            "SELECT x FROM (SELECT 1 x INTERSECT ALL SELECT 1) ORDER BY 1 LIMIT -1",
            "LIMIT expects a non-negative integer literal or parameter at [1:68]",
        ),
        (
            "SELECT COUNT(*) FROM (SELECT 1 x INTERSECT ALL SELECT 1) \
             GROUP BY CUBE(x,x,x,x,x,x,x,x,x,x,x,x,x)",
            "At most 4096 grouping sets are allowed, but 8192 were provided",
        ),
        (
            "WITH RECURSIVE r AS (SELECT 1 AS x UNION DISTINCT SELECT x + 1 FROM r WHERE x < 3) \
             SELECT x FROM r INTERSECT ALL SELECT 1",
            "Only UNION ALL is supported for WITH RECURSIVE.",
        ),
        (
            "SELECT * FROM (SELECT SAFE.MD5('a') AS m), (SELECT 1 INTERSECT ALL SELECT 1)",
            SAFE_MD5,
        ),
        (
            "SELECT SAFE.MD5('a') AS m, (SELECT 1 INTERSECT ALL SELECT 1) AS n",
            SAFE_MD5,
        ),
        (
            "SELECT * FROM (SELECT 1 INTERSECT ALL SELECT 1), (SELECT SAFE.MD5('a') AS m)",
            INTERSECT_ALL,
        ),
        (
            "SELECT 1 x INTERSECT ALL SELECT 1 FROM (SELECT SAFE.MD5('a') AS m)",
            INTERSECT_ALL,
        ),
        (
            "SELECT 1 x |> WHERE SAFE.MD5('a') IS NOT NULL |> INTERSECT ALL (SELECT 1)",
            INTERSECT_ALL,
        ),
        (
            "SELECT 1 x INTERSECT ALL SELECT 1 |> WHERE SAFE.MD5('a') IS NOT NULL",
            INTERSECT_ALL,
        ),
        (
            "SELECT 1 x EXCEPT ALL (SELECT 1 INTERSECT ALL SELECT 1)",
            EXCEPT_ALL,
        ),
        (
            "SELECT 1 x |> INTERSECT ALL (SELECT 1) |> EXCEPT ALL (SELECT 1)",
            EXCEPT_ALL,
        ),
        (
            "SELECT (SELECT 1 EXCEPT ALL SELECT 1) FROM (SELECT 1 INTERSECT ALL SELECT 1)",
            INTERSECT_ALL,
        ),
        (
            "WITH w AS (SELECT 1 EXCEPT ALL SELECT 1) SELECT 1 INTERSECT ALL SELECT 1",
            EXCEPT_ALL,
        ),
        (
            "WITH w AS (SELECT 1 x INTERSECT ALL SELECT 1) SELECT 1",
            INTERSECT_ALL,
        ),
        (
            "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL (SELECT n FROM t INTERSECT ALL \
             SELECT 1)) SELECT * FROM t",
            INTERSECT_ALL,
        ),
        (
            "SELECT AS VALUE 1 FROM (SELECT 1 x INTERSECT ALL SELECT 1)",
            INTERSECT_ALL,
        ),
        (
            "SELECT IS_FIRST(-1) OVER (ORDER BY x) FROM (SELECT 1 x INTERSECT ALL SELECT 1)",
            INTERSECT_ALL,
        ),
        (
            "SELECT ELEMENTWISE_SUM([x]) FROM (SELECT 1 x INTERSECT ALL SELECT 1)",
            INTERSECT_ALL,
        ),
        (
            "SELECT x FROM (SELECT 1 x INTERSECT ALL SELECT 1) JOIN (SELECT 1 k) ON EXISTS \
             (SELECT 1)",
            INTERSECT_ALL,
        ),
        (
            "CREATE TABLE sq_scratch.zz_ia_t AS SELECT 1 x INTERSECT ALL SELECT 1",
            INTERSECT_ALL,
        ),
        (
            "CREATE TABLE sq_scratch.zz_ia_t3 CLUSTER BY a, a AS SELECT 1 a INTERSECT ALL \
             SELECT 1",
            INTERSECT_ALL,
        ),
        (
            "CREATE TABLE sq_scratch.zz_ia_t3 OPTIONS (description = 1) AS SELECT 1 a \
             INTERSECT ALL SELECT 1",
            "Option description value has type INT64 which cannot be coerced to expected type \
             STRING at [1:57]",
        ),
        (
            "CREATE VIEW sq_scratch.zz_ia_v2 OPTIONS (description = 'a', description = 'b') AS \
             SELECT 1 a INTERSECT ALL SELECT 1",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "EXPORT DATA OPTIONS (uri = 'gs://x/*.csv', format = 'CSV') AS SELECT 1 a \
             INTERSECT ALL SELECT 1",
            INTERSECT_ALL,
        ),
        // a stored body answers it when read or called
        (
            "CREATE VIEW sq_scratch.zz_ia_v AS SELECT 1 x INTERSECT ALL SELECT 1",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE TABLE FUNCTION sq_scratch.zz_ia_tvf() AS SELECT 1 x INTERSECT ALL SELECT 1",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE FUNCTION sq_scratch.zz_ia_f() AS ((SELECT 1 x INTERSECT ALL SELECT 1))",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_graph_set_operation_refuses_the_all_quantifier_like_a_query() {
    const INTERSECT_ALL: &str =
        "INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.";
    // dry runs against bigquerytest-503519, 2026-12-08, over the fixture graph sq_scratch.g2,
    // whose nodes have an id property like these
    assert_service_replies(&[
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id INTERSECT ALL MATCH (b) RETURN b.id",
            INTERSECT_ALL,
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id EXCEPT ALL MATCH (b) RETURN b.id",
            "EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id UNION ALL MATCH (b) RETURN b.id",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id INTERSECT DISTINCT MATCH (b) RETURN \
             b.id",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id INTERSECT ALL MATCH (b) RETURN b.id \
             NEXT RETURN SAFE.MD5('a') AS m",
            INTERSECT_ALL,
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN SAFE.MD5('a') AS id INTERSECT ALL MATCH (b) \
             RETURN SAFE.MD5('b') AS id",
            INTERSECT_ALL,
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id, SAFE.MD5('a') AS m NEXT MATCH (b) \
             RETURN b.id INTERSECT ALL MATCH (c) RETURN c.id",
            "SAFE with function md5 is not supported.",
        ),
        (
            "SELECT SAFE.MD5('a') AS m FROM GRAPH_TABLE(graph_properties MATCH (a) RETURN a.id \
             INTERSECT ALL MATCH (b) RETURN b.id)",
            INTERSECT_ALL,
        ),
        (
            "SELECT * FROM (SELECT SAFE.MD5('a') AS m), GRAPH_TABLE(graph_properties MATCH (a) \
             RETURN a.id INTERSECT ALL MATCH (b) RETURN b.id)",
            "SAFE with function md5 is not supported.",
        ),
    ]);
    // positioned there at [1:91] and [1:43]
    assert_messages(&[
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id INTERSECT ALL MATCH (b) RETURN b.id \
             NEXT RETURN nope AS x",
            "Unrecognized name: nope",
        ),
        (
            "GRAPH graph_properties MATCH (a) RETURN a.id INTERSECT ALL MATCH (b) RETURN b.id \
             AS other",
            "GQL set operation requires all input queries to have identical column names, but \
             the first query has [id] and query 2 has [other]",
        ),
    ]);
}

#[test]
fn an_except_all_reports_its_inputs_errors_first() {
    assert_upstream_replies(&[
        (
            "SELECT 1 EXCEPT ALL SELECT 'a'",
            "ERROR: Column 1 in EXCEPT ALL has incompatible types: INT64, STRING [at 1:21]",
        ),
        (
            "SELECT 1 EXCEPT ALL SELECT 2, 3",
            "ERROR: Queries in EXCEPT ALL have mismatched column count; query 1 has 1 column, \
             query 2 has 2 columns [at 1:21]",
        ),
        (
            "SELECT 1 EXCEPT ALL SELECT 2 ORDER BY nonesuch",
            "ERROR: Unrecognized name: nonesuch [at 1:39]",
        ),
    ]);
}

#[test]
fn corresponding_unpack_lists_remain_unported() {
    assert_unsupported(&["SELECT 1 AS a UNION ALL CORRESPONDING BY (**a) SELECT 2 AS a"]);
}

#[test]
fn select_as_a_type_name_is_refused_where_the_type_is_not_a_struct() {
    assert_service_replies(&[
        (
            "SELECT AS MyProto x FROM t",
            "Type not found: MyProto at [1:11]",
        ),
        (
            "SELECT AS INT64 x FROM t",
            "SELECT AS TypeName can only be used for type STRUCT at [1:11]",
        ),
    ]);
}

#[test]
fn a_long_set_operation_resolves_dumps_clones_and_drops() {
    let branches = 5_000;
    let sql = (1..=branches)
        .map(|i| format!("SELECT {i}"))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let stmt = analyze(&sql, &catalog())
        .expect("should analyze")
        .into_statement();

    let r::Statement::Query(query) = &stmt else {
        panic!("a set operation is a query statement")
    };
    let r::Scan::SetOperation(set_op) = &query.query else {
        panic!("a set operation resolves into one scan, not a nesting of them");
    };
    assert_eq!(set_op.input_item_list.len(), branches);
    assert_eq!(set_op.op_type, r::SetOperationType::UnionAll);

    assert_eq!(
        stmt.debug_string().matches("SetOperationScan").count(),
        1,
        "one scan, not one per operator"
    );
    let clone = stmt.clone();
    assert_eq!(clone, stmt);
    assert!(format!("{stmt:?}").contains("SetOperation"));
    drop(clone);
    drop(stmt);
}

#[test]
fn recursive_by_name_terms_map_columns_and_collations_in_seed_order() {
    for modifier in ["BY NAME", "STRICT CORRESPONDING"] {
        let sql = format!(
            "WITH RECURSIVE t AS (SELECT 1 AS a, COLLATE('x', 'und:ci') AS b \
             UNION ALL {modifier} SELECT b, a + 1 AS a FROM t WHERE a < 2) SELECT * FROM t"
        );
        let statement = super::analyzed(&sql);
        let r::Statement::Query(query) = &statement else {
            panic!("query")
        };
        let r::Scan::With(with) = &query.query else {
            panic!("WITH")
        };
        let r::Scan::Recursive(recursive) = &with.entries[0].subquery else {
            panic!("recursive")
        };
        for columns in [
            &recursive.column_list,
            &recursive.non_recursive_term.output_column_list,
            &recursive.recursive_term.output_column_list,
        ] {
            assert_eq!(
                columns
                    .iter()
                    .map(|column| column.name.as_ref())
                    .collect::<Vec<_>>(),
                ["a", "b"]
            );
            assert_eq!(columns[0].ty, bigquerysql::Type::Int64);
            assert_eq!(columns[1].ty, bigquerysql::Type::String);
            assert_eq!(columns[1].collation, recursive.column_list[1].collation);
        }
        assert_ne!(
            recursive.column_list[1].collation,
            bigquerysql::types::Collation::Unspecified
        );
        let r::Scan::Project(project) = &*recursive.recursive_term.scan else {
            panic!("reordered project")
        };
        assert_eq!(
            project.node_source,
            Some(r::NodeSource::SetOperationCorresponding)
        );
        assert!(project.exprs.is_empty());

        let mut broken = statement.clone();
        let r::Statement::Query(query) = &mut broken else {
            unreachable!()
        };
        let r::Scan::With(with) = &mut query.query else {
            unreachable!()
        };
        let r::Scan::Recursive(recursive) = &mut with.entries[0].subquery else {
            unreachable!()
        };
        recursive.recursive_term.output_column_list.swap(0, 1);
        assert!(!r::validate::validate(&broken).is_empty());
    }
}

#[test]
fn recursive_by_name_seed_union_retains_matching_metadata_and_casts_by_name() {
    let statement = super::analyzed(
        "WITH RECURSIVE t AS (SELECT 1 AS a, 'x' AS b UNION ALL BY NAME \
         SELECT 'y' AS b, 2.5 AS a UNION ALL BY NAME \
         SELECT b, a + 1 AS a FROM t WHERE a < 2) SELECT * FROM t",
    );
    let r::Statement::Query(query) = &statement else {
        panic!("query")
    };
    let r::Scan::With(with) = &query.query else {
        panic!("WITH")
    };
    let r::Scan::Recursive(recursive) = &with.entries[0].subquery else {
        panic!("recursive")
    };
    let r::Scan::SetOperation(seed) = &*recursive.non_recursive_term.scan else {
        panic!("seed union")
    };
    assert_eq!(
        seed.column_match_mode,
        r::SetOperationColumnMatchMode::Corresponding
    );
    assert_eq!(
        seed.column_propagation_mode,
        r::SetOperationColumnPropagationMode::Strict
    );
    assert_eq!(seed.input_item_list.len(), 2);
    for item in &seed.input_item_list {
        assert_eq!(item.output_column_list[0].name.as_ref(), "a");
        assert_eq!(item.output_column_list[0].ty, bigquerysql::Type::Float64);
        assert_eq!(item.output_column_list[1].name.as_ref(), "b");
        assert_eq!(item.output_column_list[1].ty, bigquerysql::Type::String);
    }
}

#[test]
fn aliased_set_operation_operands_preserve_each_input_producer() {
    let statement = super::analyzed("(SELECT 1 AS x) AS q1 UNION ALL (SELECT 2 AS x) AS q2");
    let r::Statement::Query(query) = &statement else {
        panic!("query")
    };
    let r::Scan::SetOperation(set) = &query.query else {
        panic!("set operation")
    };
    assert_eq!(
        set.input_item_list[0].output_column_list[0]
            .table_name
            .as_ref(),
        "q1"
    );
    assert_eq!(
        set.input_item_list[1].output_column_list[0]
            .table_name
            .as_ref(),
        "q2"
    );
    assert_eq!(set.column_list[0].table_name.as_ref(), "$union_all");
}

#[test]
fn aliased_set_operation_recursive_terms_preserve_seed_and_step_producers() {
    for modifier in ["", "BY NAME", "STRICT CORRESPONDING"] {
        let sql = format!(
            "WITH RECURSIVE t AS ((SELECT 1 AS n) AS seed UNION ALL {modifier} (SELECT n + 1 AS n FROM t WHERE n < 3) AS step) SELECT * FROM t"
        );
        let statement = super::analyzed(&sql);
        let r::Statement::Query(query) = &statement else {
            panic!("query")
        };
        let r::Scan::With(with) = &query.query else {
            panic!("WITH")
        };
        let r::Scan::Recursive(recursive) = &with.entries[0].subquery else {
            panic!("recursive")
        };
        assert_eq!(
            recursive.non_recursive_term.output_column_list[0]
                .table_name
                .as_ref(),
            "seed"
        );
        assert_eq!(
            recursive.recursive_term.output_column_list[0]
                .table_name
                .as_ref(),
            "step"
        );
        assert_eq!(recursive.column_list[0].table_name.as_ref(), "$union_all");
        assert_eq!(recursive.column_list[0].name.as_ref(), "n");
    }
}
