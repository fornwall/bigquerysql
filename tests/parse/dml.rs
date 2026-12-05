use crate::nestings::ParseRoot;
use crate::support::{assert_accepts, assert_parse_errors, assert_parses};

#[test]
fn every_dml_statement_the_parser_accepts() {
    assert_parses(&[
        "CREATE PROCEDURE p() BEGIN INSERT IGNORE t VALUES(1); END",
        "CREATE PROCEDURE p() BEGIN INSERT OR UPDATE t VALUES(1); END",
        "CREATE PROCEDURE p() BEGIN INSERT OR REPLACE t VALUES(1); END",
        "CREATE PROCEDURE p() BEGIN INSERT UPDATE VALUES(1); END",
        "CREATE PROCEDURE p() BEGIN SELECT 1; INSERT UPDATE t VALUES(1); END",
        "CREATE PROCEDURE p() BEGIN @{a=1} INSERT UPDATE t VALUES(1); END",
        "INSERT INTO T AT (TIMESTAMP '2026-01-01') VALUES (1, 2)",
        "DELETE FROM T AT (a.b + 1) WHERE true",
        "DELETE FROM T AT ((SELECT 1)) WHERE true",
        "DELETE FROM T AT (RAND()) WHERE true",
        "INSERT INTO T AT (@p) VALUES (1)",
        "INSERT OR IGNORE INTO T AT (5) VALUES (1)",
        "INSERT INTO T @{k=1} AT (5) VALUES (1)",
        "INSERT INTO T AT (5) (a, b) VALUES (1, 2)",
        "INSERT INTO T AT (5) SELECT 1",
        "DELETE FROM T AT (5) ASSERT_ROWS_MODIFIED 1",
        "DELETE FROM T AT (5) THEN RETURN a",
        "DELETE FROM T-x.y AT (5) WHERE true",
        "UPDATE T SET (DELETE FROM T.x AT (5) WHERE true) WHERE true",
        "UPDATE T x AT (5) SET a = 1",
        "DELETE FROM T WITH TIMESTAMP AS timestamp WHERE true",
        "DELETE FROM T WITH TIMESTAMP AS offset WHERE true",
        "DELETE FROM T WITH TIMESTAMP AS `at` WHERE true",
        "UPDATE T WITH TIMESTAMP WITH OFFSET AS o SET a = 1",
        "INSERT INTO T WITH TIMESTAMP AS ts VALUES (1, 2)",
        "INSERT INTO T WITH timestamp AS ts VALUES (1)",
        "INSERT INTO T WITH TIMESTAMP VALUES (1, 2)",
        "INSERT INTO T WITH timestamp AS (SELECT 1) SELECT * FROM timestamp",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT DO NOTHING",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT(a, b) DO NOTHING",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT ON UNIQUE CONSTRAINT index DO NOTHING",
        "INSERT INTO T(a, b) (SELECT a, b FROM otherT) ON CONFLICT DO NOTHING",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT(a) DO UPDATE SET a = a + excluded.a \
         WHERE b < 10 ASSERT_ROWS_MODIFIED 5 THEN RETURN WITH ACTION a, b",
        "insert into T table s ON CONFLICT DO NOTHING",
        "insert into T table s where x ON CONFLICT (a) DO UPDATE SET b = 1",
        "insert into T table s",
        "insert into t (a) table u",
        "merge into T using S on true when matched then delete",
        "TRUNCATE TABLE t",
        "TRUNCATE TABLE d.t",
        "TRUNCATE TABLE p.d.t",
        "TRUNCATE TABLE `p-1.d.t`",
        "insert into a.b.c (TABLE s)",
        "insert or update into t (TABLE s)",
        "insert into t ((TABLE s))",
        "insert into t (((TABLE s)))",
        "insert into t (TABLE pivot(1))",
        "insert into t ((((TABLE pivot(1)))))",
        "insert into t (a) (TABLE pivot(1))",
        "insert into t @{k=1} (TABLE s)",
        "insert into t at (current_timestamp()) (TABLE s)",
        "insert into t @{k=1} (table, x) values (1,2)",
        "insert into t with timestamp (table, x) values (1,2)",
        "insert into t with timestamp as x (table, x) values (1,2)",
        "from t |> insert into u (table, x)",
    ]);
    assert_parse_errors(&[
        "MERGE T AT (5) USING S ON true WHEN MATCHED THEN DELETE",
        "insert into t (table, x) values (1,2)",
        "insert into t @{k=1} (TABLE pivot(1))",
        "insert into t @{k=1} ((TABLE pivot(1)))",
    ]);
}

#[test]
fn every_dml_statement_the_parser_refuses() {
    assert_parse_errors(&[
        "INSERT OR IGNORE OR IGNORE",
        "insert into T (c1[\"a\"])",
        "insert into T ()",
        "insert into T (c1,c2)",
        "INSERT T AS a VALUES (5)",
        "INSERT INTO T SELECT 1 ON CONFLICT DO NOTHING",
        "INSERT INTO T (SELECT 1) UNION ALL SELECT 2 ON CONFLICT DO NOTHING",
        "INSERT INTO T(a, b) TABLE S ON CONFLICT DO NOTHING",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT(T.a) DO UPDATE SET b = 1",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT ON UNIQUE CONSTRAINT T.i DO NOTHING",
        "INSERT INTO T(a, b) VALUES(1, 2) ON CONFLICT(a) ON UNIQUE CONSTRAINT i DO UPDATE SET a = 1",
        "delete T assert_rows_modified -1",
        "delete from T then return",
        "update set x=y",
        "update T SET\nSET x=y",
        "update T\nset (a.b.c).d = 5",
        "update T a\nset (insert a.x AS na values (5))",
        "update T\nset x=default+1",
    ]);
}

#[test]
fn every_dml_statement_the_script_root_accepts() {
    assert_accepts(
        ParseRoot::Script,
        &[
            "IF true THEN DELETE FROM t WHERE true; END IF;",
            "IF true THEN DELETE FROM t WHERE true THEN RETURN *; END IF;",
            "BEGIN DELETE FROM t WHERE true; EXCEPTION WHEN ERROR THEN SELECT 1; END;",
            "CASE WHEN true THEN UPDATE t SET a = 1 WHERE true; END CASE;",
        ],
    );
}
