use super::statements::STATEMENTS;
use super::*;

/// The lines of the statement's dump that start with one of the prefixes, without indentation.
fn dump_lines(statement: &Statement, prefixes: &[&str]) -> Vec<String> {
    let dump = statement.debug_string();
    let lines = dump.lines().map(str::trim_start);
    lines
        .filter(|line| prefixes.iter().any(|prefix| line.starts_with(prefix)))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_dump_shows_the_options_hints_and_order_of_a_scan() {
    let cases: [(&str, &[&str], &[&str]); 7] = [
        (
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY x MEASURES COUNT(*) AS n PATTERN (a) \
             DEFINE a AS TRUE OPTIONS(use_longest_match = TRUE))",
            &["option_list:", "use_longest_match"],
            &[
                "option_list:",
                "use_longest_match := Literal(Bool(true)) [BOOL]",
            ],
        ),
        (
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY x MEASURES COUNT(*) AS n PATTERN (a) \
             DEFINE a AS TRUE OPTIONS(use_longest_match = FALSE))",
            &["option_list:", "use_longest_match"],
            &[
                "option_list:",
                "use_longest_match := Literal(Bool(false)) [BOOL]",
            ],
        ),
        (
            "SELECT * FROM (SELECT COLLATE(label, 'und:ci') AS s FROM t) MATCH_RECOGNIZE(\
             ORDER BY s DESC NULLS FIRST MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)",
            &["order_by:"],
            &["order_by: $subquery1.s#3 DESC NULLS FIRST COLLATE und:ci"],
        ),
        (
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY label NULLS LAST \
             MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)",
            &["order_by:"],
            &["order_by: t.label#2 ASC NULLS LAST"],
        ),
        (
            "CREATE VIEW v AS SELECT * FROM t MATCH_RECOGNIZE(PARTITION @{p=1} BY x \
             ORDER @{o=2} BY label MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)",
            &["partition_by:", "order_by:"],
            &[
                "partition_by: $partitionby.x#3 hints(p := Literal(Int64(1)) [INT64])",
                "order_by: t.label#2 ASC hints(o := Literal(Int64(2)) [INT64])",
            ],
        ),
        (
            "GRAPH g MATCH (a:!Person) RETURN 1 AS x",
            &["label:"],
            &["label: !Person"],
        ),
        (
            "GRAPH g MATCH (a:!%) RETURN 1 AS x",
            &["label:"],
            &["label: !%"],
        ),
    ];
    for (sql, prefixes, expected) in cases {
        assert_eq!(dump_lines(&analyzed(sql), prefixes), expected, "{sql}");
    }
}

#[test]
fn a_dump_marks_every_correlated_key() {
    let marked = |sql: &str| {
        let mut statement = analyzed(sql);
        let before = statement.debug_string();
        statement.for_each_node_mut(|node| match node {
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true,
            NodeMut::AnalyticFunctionGroup(group) => {
                let partitions = group.partition_by.iter_mut();
                for key in partitions.flat_map(|partition| &mut partition.partition_by_list) {
                    key.is_correlated = true;
                }
            }
            _ => {}
        });
        let after = statement.debug_string();
        let lines = before.lines().zip(after.lines());
        let changed = lines.filter(|(before, after)| before != after);
        let changed = changed.map(|(_, after)| after.trim_start().to_owned());
        changed.collect::<Vec<_>>()
    };
    for (sql, expected) in [
        (
            "SELECT x FROM t ORDER BY x",
            &["order_by: ColumnRef(t.x#1, correlated) [INT64] ASC"][..],
        ),
        (
            "SELECT SUM(x) OVER (PARTITION BY label ORDER BY x DESC NULLS LAST) AS s FROM t",
            &[
                "group PARTITION BY t.label#2 (correlated) ORDER BY t.x#1 (correlated) DESC NULLS LAST",
            ],
        ),
        (
            "SELECT * FROM t PIVOT(ARRAY_AGG(x IGNORE NULLS ORDER BY x) FOR label IN ('a'))",
            &[
                "pivot_expr: array_agg(ColumnRef(t.x#1) [INT64]) [ARRAY<INT64>] IGNORE_NULLS \
               ORDER BY t.x#1 (correlated) @22-58",
            ],
        ),
        (
            "SELECT * FROM t MATCH_RECOGNIZE(PARTITION BY x ORDER BY label \
             MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)",
            &[
                "partition_by: $partitionby.x#3 (correlated)",
                "order_by: t.label#2 (correlated) ASC",
            ],
        ),
    ] {
        assert_eq!(marked(sql), expected, "{sql}");
    }
}

#[test]
fn a_dump_shows_what_a_scan_was_synthesized_for() {
    // A `TABLE` clause over a recursive query does not resolve yet, so no SQL marks this scan.
    let sql = "WITH RECURSIVE q AS (SELECT 1 AS x UNION ALL SELECT x FROM q) SELECT x FROM q";
    let unmarked = analyzed(sql).debug_string();
    assert!(!unmarked.contains("node_source"));
    let marked = changed!(sql, NodeMut::Scan(scan @ Scan::RecursiveRef(_)) => {
        scan.set_node_source(NodeSource::TableClause);
    });
    let expected = "RecursiveRefScan [q.x#3] node_source=table_clause";
    assert_eq!(dump_lines(&marked, &["RecursiveRefScan"]), [expected]);
}

#[test]
fn a_dump_goes_to_any_writer_and_reports_its_failure() {
    struct Limited {
        text: String,
        remaining: usize,
    }

    impl std::fmt::Write for Limited {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.remaining = self.remaining.checked_sub(s.len()).ok_or(std::fmt::Error)?;
            self.text.push_str(s);
            Ok(())
        }
    }

    for sql in STATEMENTS {
        let statement = analyzed(sql);
        let write = |remaining| {
            let text = String::new();
            let mut writer = Limited { text, remaining };
            let writer: &mut dyn std::fmt::Write = &mut writer;
            statement.write_debug_string(writer)
        };
        let length = statement.debug_string().len();
        assert_eq!(write(length), Ok(()), "{sql}");
        assert_eq!(write(length - 1), Err(std::fmt::Error), "{sql}");
        assert_eq!(write(8), Err(std::fmt::Error), "{sql}");
    }
}

#[test]
fn relation_argument_scans_follow_all_arguments_last_first() {
    let embedding = || vec![Column::new("e", Type::Array(Arc::new(Type::Float64)))];
    let catalog = crate::SimpleCatalog::new()
        .with_table(SimpleTable::new("base", embedding()))
        .with_table(SimpleTable::new("query", embedding()));
    let sql = "SELECT 1 FROM VECTOR_SEARCH(TABLE base, 'e', TABLE query)";
    let statement = crate::analyze(sql, &catalog).unwrap().into_statement();
    let lines = dump_lines(&statement, &["argument:", "TableScan"]);
    let [.., before, query, base] = &lines[..] else {
        panic!("{lines:?}");
    };
    assert!(before.starts_with("argument:"), "{lines:?}");
    assert!(query.starts_with("TableScan(query)"), "{lines:?}");
    assert!(base.starts_with("TableScan(base)"), "{lines:?}");
}
