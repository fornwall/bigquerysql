use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::{
    assert_diverging_product_restrictions, assert_messages, assert_product_restrictions,
    assert_resolves, assert_service_replies, assert_unpositioned_messages, err,
};
use bigquerysql::analyze;
use bigquerysql::{
    Column, SimpleTable, Type,
    catalog::{CatalogError, Table},
};
use std::sync::Arc;

const ONE_REPEAT_SENTENCE: &str = "the service words a schema creation's repeated clustering \
     column apart from an AS SELECT one; the port words every repeat the AS SELECT way";

#[test]
fn bigquery_does_not_enforce_keys() {
    const PRIMARY: &str = "Enforcement of primary keys is not supported";
    const FOREIGN: &str = "Enforcement of foreign keys is not supported yet";
    #[rustfmt::skip]
    assert_unpositioned_messages(&[
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY (a))", PRIMARY),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY (a) ENFORCED)", PRIMARY),
        ("CREATE TABLE t1 (a INT64 PRIMARY KEY)", PRIMARY),
        ("CREATE TABLE t1 (PRIMARY KEY (), a INT64)", PRIMARY),
        ("CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x))", FOREIGN),
        ("CREATE TABLE t1 (a INT64, CONSTRAINT c FOREIGN KEY (a) REFERENCES t(x))", FOREIGN),
        ("CREATE TABLE t1 (a INT64 REFERENCES t(x))", FOREIGN),
        ("CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL)", FOREIGN),
        ("CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE CASCADE)", FOREIGN),
        ("CREATE OR REPLACE TABLE t1 (a INT64, PRIMARY KEY (a))", PRIMARY),
        ("CREATE OR REPLACE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x))", FOREIGN),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY (a)) AS SELECT 1 AS a", PRIMARY),
        ("CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x)) AS SELECT 1 AS a", FOREIGN),
        ("ALTER TABLE t ADD PRIMARY KEY (x)", PRIMARY),
        ("ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x)", PRIMARY),
        ("ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x)", FOREIGN),
        ("ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x)", FOREIGN),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY (a), FOREIGN KEY (a) REFERENCES t(x))", PRIMARY),
        ("CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x), PRIMARY KEY (a))", PRIMARY),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) NOT ENFORCED, FOREIGN KEY (a) REFERENCES \
             t(x))",
            FOREIGN,
        ),
        ("CREATE TABLE t1 (a INT64 PRIMARY KEY REFERENCES t(x))", PRIMARY),
        ("ALTER TABLE t ADD PRIMARY KEY (x), ADD FOREIGN KEY (x) REFERENCES t(x)", PRIMARY),
        ("ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x), ADD PRIMARY KEY (x)", FOREIGN),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) REFERENCES t(x)",
            FOREIGN,
        ),
        (
            "ALTER TABLE t DROP CONSTRAINT IF EXISTS c, ADD PRIMARY KEY (x), ADD FOREIGN KEY (x) \
             REFERENCES t(x)",
            PRIMARY,
        ),
        (
            "ALTER TABLE t DROP PRIMARY KEY IF EXISTS, ADD FOREIGN KEY (x) REFERENCES t(x), ADD \
             PRIMARY KEY (x)",
            FOREIGN,
        ),
        ("ALTER TABLE t DROP PRIMARY KEY IF EXISTS, ADD PRIMARY KEY (x)", PRIMARY),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY () NOT ENFORCED, FOREIGN KEY (b) \
             REFERENCES t(x))",
            FOREIGN,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a), FOREIGN KEY (b) REFERENCES t(x) \
             MATCH FULL NOT ENFORCED)",
            PRIMARY,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT \
             ENFORCED, PRIMARY KEY (b))",
            PRIMARY,
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a)) OPTIONS(description = 'x', description = \
             'y')",
            PRIMARY,
        ),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY (a)) OPTIONS(use_longest_match = true)", PRIMARY),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY (a) OPTIONS(description = 'x'))", PRIMARY),
        ("CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), PRIMARY KEY (a))", PRIMARY),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x)) OPTIONS(description = \
             'x', description = 'y')",
            FOREIGN,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) OPTIONS(description = \
             'x'))",
            FOREIGN,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, PRIMARY KEY (a)) \
             CLUSTER BY a, b, c, d, e",
            PRIMARY,
        ),
        ("CREATE TABLE t1 (a BYTES, b INT64, PRIMARY KEY (b)) CLUSTER BY a", PRIMARY),
        (
            "CREATE TABLE t1 (a ARRAY<INT64>, b INT64, PRIMARY KEY (b)) CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE t1 (a INTERVAL, b INT64, PRIMARY KEY (b)) CLUSTER BY a",
            "Use of INTERVAL type as a CLUSTER BY column is not supported",
        ),
        ("CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a)) CLUSTER BY a, a", PRIMARY),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a)) AS SELECT 1 AS a, \
             BIT_AND(DISTINCT n) OVER () AS b FROM UNNEST([1, 2]) AS n",
            PRIMARY,
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD PRIMARY KEY (x)",
            "ALTER TABLE does not support mixing SET OPTIONS and {ADD | DROP} {CONSTRAINT | \
             PRIMARY KEY} actions",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x), SET OPTIONS(description = 'x')",
            "ALTER TABLE does not support mixing {ADD | DROP} {CONSTRAINT | PRIMARY KEY} and SET \
             OPTIONS actions",
        ),
    ]);

    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) NOT ENFORCED) AS SELECT 1 AS a",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) REFERENCES t(x) NOT \
         ENFORCED",
    ]);
    assert_messages(&[
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) NOT ENFORCED) OPTIONS(description = 'x', \
             description = 'y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), b INT64, PRIMARY KEY (b) NOT \
             ENFORCED)",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a) NOT ENFORCED \
             OPTIONS(description = 'x'), FOREIGN KEY (b) REFERENCES t(x))",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'x'), FOREIGN KEY (b) REFERENCES t(x))",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x), FOREIGN KEY (b) \
             REFERENCES t(x) NOT ENFORCED OPTIONS(description = 'x'))",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a) OPTIONS(description = 'x'), \
             FOREIGN KEY (b) REFERENCES t(x) NOT ENFORCED OPTIONS(description = 'y'))",
            "Enforcement of primary keys is not supported",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED OPTIONS(description = 'x'), ADD \
             FOREIGN KEY (x) REFERENCES t(x)",
            "Primary key options are not supported",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x), ADD PRIMARY KEY (x) NOT ENFORCED \
             OPTIONS(description = 'x')",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED OPTIONS(description \
             = 'y'), ADD PRIMARY KEY (x)",
            "Options are not supported for FOREIGN KEY",
        ),
    ]);

    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED, \
         FOREIGN KEY (b) REFERENCES t(x))",
        "CREATE TABLE t1 (a INT64 REFERENCES t(x) NOT ENFORCED, b INT64, FOREIGN KEY (b) \
         REFERENCES t(x))",
        "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, ADD PRIMARY KEY (x)",
        "ALTER TABLE t DROP CONSTRAINT IF EXISTS c, ADD CONSTRAINT c1 FOREIGN KEY (x) REFERENCES \
         t(x) NOT ENFORCED, ADD CONSTRAINT c2 FOREIGN KEY (label) REFERENCES t(label), ADD \
         PRIMARY KEY (x)",
    ]);
    assert_eq!(
        err("CREATE TABLE t1 (a INT64, s STRUCT<q INT64>, PRIMARY KEY (a)) CLUSTER BY s.q")
            .message(),
        "Entries in the CLUSTER BY clause must be column names"
    );

    assert_service_replies(&[
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (zznosuch))",
            "Unsupported primary key column zznosuch either does not exist or is a pseudocolumn \
             at [1:40]",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a, a))",
            "Duplicate column a specified in PRIMARY KEY of CREATE TABLE at [1:43]",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a), PRIMARY KEY (a))",
            "Multiple PRIMARY KEY definitions found in CREATE TABLE at [1:44]",
        ),
        (
            "CREATE TABLE t1 (a INT64, A INT64, PRIMARY KEY (a))",
            "Duplicate column name A in CREATE TABLE at [1:27]",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a)) OPTIONS(zzz_nope = 1)",
            "Unknown option: zzz_nope at [1:52]",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) OPTIONS(zzz_nope = 1))",
            "Unknown option: zzz_nope at [1:51]",
        ),
        (
            "CREATE TABLE t1 (a FLOAT64, b INT64, PRIMARY KEY (b)) CLUSTER BY a",
            "CLUSTER BY expression may not be a floating point type at [1:66]",
        ),
        (
            "CREATE TABLE t1 (a INT64, CONSTRAINT c FOREIGN KEY (a) REFERENCES t(x), CONSTRAINT \
             c FOREIGN KEY (a) REFERENCES t(x))",
            "Duplicate constraint name c at [1:73]",
        ),
        (
            "CREATE TABLE t1 (a STRING, FOREIGN KEY (a) REFERENCES t(x))",
            "Referenced column x from t is not compatible with the referencing column a at [1:57]",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (zznosuch)",
            "Unsupported primary key column zznosuch either does not exist or is a pseudocolumn \
             at [1:32]",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) OPTIONS(zzz_nope = 1)",
            "Unknown option: zzz_nope at [1:43]",
        ),
    ]);
}

#[test]
fn a_foreign_key_may_not_carry_a_match_mode_or_a_referential_action() {
    const MATCH: &str = "MATCH is not supported for FOREIGN KEY";
    const ON_UPDATE: &str = "ON UPDATE is not supported for FOREIGN KEY";
    const ON_DELETE: &str = "ON DELETE is not supported for FOREIGN KEY";
    #[rustfmt::skip]
    assert_unpositioned_messages(&[
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT ENFORCED)",
            MATCH,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE CASCADE NOT \
             ENFORCED)",
            ON_UPDATE,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON DELETE CASCADE NOT \
             ENFORCED)",
            ON_DELETE,
        ),
        ("CREATE TABLE t1 (a INT64 REFERENCES t(x) MATCH FULL NOT ENFORCED)", MATCH),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT ENFORCED) \
             AS SELECT 1 AS a",
            MATCH,
        ),
        (
            "CREATE OR REPLACE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT \
             ENFORCED)",
            MATCH,
        ),
        ("ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) MATCH FULL NOT ENFORCED", MATCH),
        (
            "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) MATCH NOT DISTINCT \
             NOT ENFORCED",
            MATCH,
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) ON DELETE CASCADE NOT ENFORCED",
            ON_DELETE,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE CASCADE ON \
             DELETE CASCADE NOT ENFORCED)",
            ON_UPDATE,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL ON UPDATE \
             CASCADE ON DELETE CASCADE NOT ENFORCED)",
            MATCH,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH SIMPLE ON DELETE \
             CASCADE NOT ENFORCED)",
            ON_DELETE,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE NO ACTION ON \
             DELETE CASCADE NOT ENFORCED)",
            ON_DELETE,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE CASCADE ON \
             DELETE NO ACTION NOT ENFORCED)",
            ON_UPDATE,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT ENFORCED \
             OPTIONS(description = 'x'))",
            MATCH,
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT ENFORCED) \
             OPTIONS(description = 'x', description = 'y')",
            MATCH,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a) NOT ENFORCED OPTIONS(description \
             = 'x'), FOREIGN KEY (b) REFERENCES t(x) MATCH FULL NOT ENFORCED)",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'x'), FOREIGN KEY (b) REFERENCES t(x) MATCH FULL NOT ENFORCED)",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT \
             ENFORCED, FOREIGN KEY (b) REFERENCES t(x) NOT ENFORCED)",
            MATCH,
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) MATCH FULL NOT ENFORCED, ADD \
             PRIMARY KEY (x) NOT ENFORCED OPTIONS(description = 'x')",
            MATCH,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN KEY (a) \
             REFERENCES t(x) MATCH FULL NOT ENFORCED) CLUSTER BY a, b, c, d, e",
            MATCH,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (b) REFERENCES t(x) ON UPDATE \
             CASCADE NOT ENFORCED) CLUSTER BY a, a",
            ON_UPDATE,
        ),
        (
            "CREATE TABLE t1 (a ARRAY<INT64>, b INT64, FOREIGN KEY (b) REFERENCES t(x) MATCH \
             FULL NOT ENFORCED) CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE t1 (a INT64, s STRUCT<q INT64>, FOREIGN KEY (a) REFERENCES t(x) MATCH \
             FULL NOT ENFORCED) CLUSTER BY s.q",
            "Entries in the CLUSTER BY clause must be column names",
        ),
    ]);

    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH SIMPLE NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE NO ACTION NOT \
         ENFORCED)",
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON DELETE NO ACTION NOT \
         ENFORCED)",
    ]);

    assert_eq!(
        err(
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE CASCADE MATCH \
             FULL NOT ENFORCED)"
        )
        .bigquery_string(),
        "Syntax error: Expected \")\" or \",\" but got keyword MATCH at [1:77]",
    );
}

#[test]
fn a_primary_key_may_not_be_named_or_empty() {
    const NAMED: &str = "Named primary key constraint is not supported.";
    const EMPTY: &str = "Primary key constraints must at least have one column.";
    #[rustfmt::skip]
    assert_product_restrictions(&[
        ("ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED", NAMED),
        ("ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY () NOT ENFORCED", NAMED),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY () NOT ENFORCED)", EMPTY),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY () NOT ENFORCED) AS SELECT 1 AS a", EMPTY),
        ("ALTER TABLE t ADD PRIMARY KEY () NOT ENFORCED", EMPTY),
    ]);

    assert_messages(&[
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY () NOT ENFORCED OPTIONS(description = 'x'))",
            "Primary key options are not supported",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY () NOT ENFORCED OPTIONS(description = 'x')",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY () NOT ENFORCED) OPTIONS(description = 'x', \
             description = 'y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), PRIMARY KEY () NOT ENFORCED)",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE t1 (a INT64, PRIMARY KEY ())",
            "Enforcement of primary keys is not \
          supported",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY ()",
            "Enforcement of primary keys is not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY () NOT ENFORCED, FOREIGN KEY (b) \
             REFERENCES t(x))",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, ADD CONSTRAINT c2 \
             FOREIGN KEY (label) REFERENCES t(label)",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) \
             REFERENCES t(x) MATCH FULL NOT ENFORCED",
            "MATCH is not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64, PRIMARY KEY () NOT ENFORCED) AS SELECT 1 AS x, \
             BIT_AND(DISTINCT n) OVER () AS y FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE t1 (a INT64, s STRUCT<q INT64>, PRIMARY KEY () NOT ENFORCED) CLUSTER \
             BY s.q",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE t1 (a ARRAY<INT64>, b INT64, PRIMARY KEY () NOT ENFORCED) CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, PRIMARY KEY () NOT \
             ENFORCED) CLUSTER BY a, b, c, d, e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE t1 (a BYTES, b INT64, PRIMARY KEY () NOT ENFORCED) CLUSTER BY a",
            "Field a has type BYTES, which is not supported for clustering.",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD CONSTRAINT c PRIMARY KEY (x) NOT \
             ENFORCED",
            "ALTER TABLE does not support mixing SET OPTIONS and {ADD | DROP} {CONSTRAINT | \
             PRIMARY KEY} actions",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, SET OPTIONS(description \
             = 'x')",
            "ALTER TABLE does not support mixing {ADD | DROP} {CONSTRAINT | PRIMARY KEY} and SET \
             OPTIONS actions",
        ),
    ]);
    assert_diverging_product_restrictions(
        &[(
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY () NOT ENFORCED) CLUSTER BY a, a",
            "Same column cannot be used multiple times as clustering column: 'a'",
            "Field can only appear once in clustering fields. Invalid field: a.",
        )],
        ONE_REPEAT_SENTENCE,
    );

    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY () NOT ENFORCED, FOREIGN KEY (b) \
         REFERENCES t(x) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (b) REFERENCES t(x) NOT ENFORCED, \
         PRIMARY KEY () NOT ENFORCED)",
        "ALTER TABLE t ADD PRIMARY KEY () NOT ENFORCED, ADD FOREIGN KEY (x) REFERENCES t(x) NOT \
         ENFORCED",
        "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, ADD PRIMARY KEY () NOT \
         ENFORCED",
    ]);

    assert_eq!(
        err(
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, ADD CONSTRAINT c PRIMARY KEY \
             (label) NOT ENFORCED"
        )
        .bigquery_string(),
        "ALTER TABLE only supports one ADD PRIMARY KEY action at [1:49]",
    );
}

#[test]
fn the_constraint_scan_stops_after_an_unenforced_foreign_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED, \
         FOREIGN KEY (b) REFERENCES t(x))",
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED, \
         FOREIGN KEY (b) REFERENCES t(x) NOT ENFORCED OPTIONS(description = 'x'))",
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) \
         OPTIONS(description = 'x', description = 'y')",
        "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), b INT64, FOREIGN KEY (b) \
         REFERENCES t(x) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a) NOT ENFORCED, FOREIGN KEY (b) \
         REFERENCES t(x) NOT ENFORCED) OPTIONS(description = 'x', description = 'y')",
        "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, ADD PRIMARY KEY (x) NOT \
         ENFORCED OPTIONS(description = 'x')",
    ]);

    assert_messages(&[
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'x'))",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) MATCH FULL NOT ENFORCED)",
            "MATCH is not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED, \
             PRIMARY KEY (b) NOT ENFORCED OPTIONS(description = 'x'))",
            "Primary key options are not supported",
        ),
        (
            "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), b INT64, PRIMARY KEY (b) NOT \
             ENFORCED)",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) REFERENCES t(x) \
             NOT ENFORCED OPTIONS(description = 'x')",
            "Options are not supported for FOREIGN KEY",
        ),
    ]);
}

#[test]
fn a_foreign_key_must_reference_exactly_the_primary_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES `sq_scratch.pk_t`(id, \
         sub) NOT ENFORCED)",
        "CREATE TABLE t1 (a STRING, b INT64, FOREIGN KEY (a, b) REFERENCES `sq_scratch.pk_t`(sub, \
         id) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_one`(k) NOT \
         ENFORCED)",
        "CREATE TABLE t1 (p INT64, q INT64, FOREIGN KEY (p, q) REFERENCES `sq_scratch.pk_two`(b, \
         a) NOT ENFORCED)",
        "ALTER TABLE t ADD FOREIGN KEY (x, label) REFERENCES `sq_scratch.pk_t`(id, sub) NOT \
         ENFORCED",
    ]);
    assert_unpositioned_messages(&[
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(id) NOT \
             ENFORCED)",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, c INT64, FOREIGN KEY (a, b, c) REFERENCES \
             `sq_scratch.pk_t`(id, sub, other) NOT ENFORCED)",
            "Foreign Key constraint references 3 columns, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_one`(k, x) NOT ENFORCED)",
            "Foreign Key constraint references 2 columns, but the referenced table \
             sq_scratch.pk_one has 1 primary key",
        ),
        (
            "CREATE TABLE t1 (p INT64, q INT64, FOREIGN KEY (p, q) REFERENCES \
             `sq_scratch.pk_two`(c, d) NOT ENFORCED)",
            "Foreign Key constraint references the column c but it is not a Primary Key column \
             in the table sq_scratch.pk_two",
        ),
        (
            "CREATE TABLE t1 (p INT64, q INT64, FOREIGN KEY (p, q) REFERENCES \
             `sq_scratch.pk_two`(a, d) NOT ENFORCED)",
            "Foreign Key constraint references the column d but it is not a Primary Key column \
             in the table sq_scratch.pk_two",
        ),
        (
            "CREATE TABLE t1 (p INT64, q INT64, CONSTRAINT c FOREIGN KEY (p, q) REFERENCES \
             `sq_scratch.pk_two`(c, d) NOT ENFORCED)",
            "Foreign Key constraint c references the column c but it is not a Primary Key \
             column in the table sq_scratch.pk_two",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(other, id) NOT ENFORCED)",
            "Foreign Key constraint references the column other but it is not a Primary Key \
             column in the table sq_scratch.pk_t",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(OTHER, id) NOT ENFORCED)",
            "Foreign Key constraint references the column other but it is not a Primary Key \
             column in the table sq_scratch.pk_t",
        ),
        (
            "CREATE TABLE t1 (a INT64, CONSTRAINT c FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Foreign Key constraint c references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (a INT64, CONSTRAINT `c d` FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Foreign Key constraint c d references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, CONSTRAINT c FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(other, id) NOT ENFORCED)",
            "Foreign Key constraint c references the column other but it is not a Primary Key \
             column in the table sq_scratch.pk_t",
        ),
        (
            "CREATE TABLE t1 (a INT64 REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE OR REPLACE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES `sq_scratch.pk_t`(id) NOT \
             ENFORCED",
            "Foreign Key constraint c references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED, FOREIGN KEY (b, c) REFERENCES \
             `sq_scratch.pk_t`(other, id) NOT ENFORCED)",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, FOREIGN KEY (b, c) REFERENCES \
             `sq_scratch.pk_t`(other, id) NOT ENFORCED, FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Foreign Key constraint references the column other but it is not a Primary Key \
             column in the table sq_scratch.pk_t",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(id) \
             NOT ENFORCED, FOREIGN KEY (b) REFERENCES t(x))",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
    ]);
    const COUNT: &str = "Foreign Key constraint references 1 column, but the referenced table \
                         sq_scratch.pk_t has 2 primary keys";
    for sql in [
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (b) REFERENCES `sq_scratch.pk_t`(id) NOT \
         ENFORCED) OPTIONS(description = 'x', description = 'y')",
        "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), b INT64, FOREIGN KEY (b) \
         REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED)",
        "CREATE TABLE t1 (x INT64, y INT64, b INT64, FOREIGN KEY (b) REFERENCES \
         `sq_scratch.pk_t`(id) NOT ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, \
         1 AS b FROM UNNEST([1,2]) AS n",
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (b) REFERENCES `sq_scratch.pk_t`(id) NOT \
         ENFORCED) CLUSTER BY a, a",
        "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN KEY (a) \
         REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED) CLUSTER BY a, b, c, d, e",
        "CREATE TABLE t1 (a INT64, b STRING, PRIMARY KEY () NOT ENFORCED, FOREIGN KEY (a) \
         REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED)",
        "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) \
         REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED",
    ] {
        assert_eq!(err(sql).message(), COUNT, "for `{sql}`");
    }
    assert_messages(&[
        (
            "CREATE TABLE t1 (a ARRAY<INT64>, b INT64, FOREIGN KEY (b) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED) CLUSTER BY a",
            "CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
        ),
        (
            "CREATE TABLE t1 (a INT64, s STRUCT<q INT64>, b INT64, FOREIGN KEY (b) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED) CLUSTER BY s.q",
            "Entries in the CLUSTER BY clause must be column names",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub))",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(id) MATCH \
             FULL NOT ENFORCED)",
            "MATCH is not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(id) ON \
             UPDATE CASCADE NOT ENFORCED)",
            "ON UPDATE is not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(id) NOT \
             ENFORCED OPTIONS(description = 'x'))",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY (a), FOREIGN KEY (b) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Enforcement of primary keys is not supported",
        ),
        (
            "ALTER TABLE t SET OPTIONS(description = 'x'), ADD FOREIGN KEY (x) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED",
            "ALTER TABLE does not support mixing SET OPTIONS and {ADD | DROP} {CONSTRAINT | \
             PRIMARY KEY} actions",
        ),
    ]);
    assert_messages(&[
        (
            "CREATE TABLE t1 (a INT64, b STRING, c INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) MATCH FULL NOT ENFORCED, FOREIGN KEY (c) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "MATCH is not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, c INT64, FOREIGN KEY (c) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) MATCH FULL NOT ENFORCED)",
            COUNT,
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, c INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) ON UPDATE CASCADE NOT ENFORCED, FOREIGN KEY (c) \
             REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "ON UPDATE is not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, c INT64, FOREIGN KEY (c) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) ON UPDATE CASCADE NOT ENFORCED)",
            COUNT,
        ),
    ]);
    assert_messages(&[
        (
            "CREATE TABLE t1 (a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED, FOREIGN KEY (a) REFERENCES t(x))",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) OPTIONS(description = 'x', description = \
             'y')",
            "'description' is specified more than once in table OPTIONS",
        ),
        (
            "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), b INT64, c STRING, FOREIGN \
             KEY (b, c) REFERENCES `sq_scratch.pk_t`(id, sub) NOT ENFORCED)",
            "Unsupported option 'kms_key_name' in OPTIONS for field a",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, f STRING, FOREIGN KEY \
             (a, f) REFERENCES `sq_scratch.pk_t`(id, sub) NOT ENFORCED) CLUSTER BY a, b, c, d, e",
            "5 clustering fields specified, exceeding the limit of 4.",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, f STRING, FOREIGN KEY (a, f) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) CLUSTER BY a, a AS SELECT 1 AS a, 1 AS b, \
             'x' AS f",
            "Same column cannot be used multiple times as clustering column: 'a'",
        ),
        (
            "CREATE TABLE t1 (a BYTES, b INT64, f STRING, FOREIGN KEY (b, f) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) CLUSTER BY a",
            "Field a has type BYTES, which is not supported for clustering.",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, PRIMARY KEY () NOT ENFORCED, FOREIGN KEY (a, b) \
             REFERENCES `sq_scratch.pk_t`(id, sub) NOT ENFORCED)",
            "Primary key constraints must at least have one column.",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x, label) REFERENCES `sq_scratch.pk_t`(id, sub) NOT \
             ENFORCED, ADD PRIMARY KEY (x)",
            "Enforcement of primary keys is not supported",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x, label) REFERENCES `sq_scratch.pk_t`(id, sub) NOT \
             ENFORCED, ADD FOREIGN KEY (x) REFERENCES t(x)",
            "Enforcement of foreign keys is not supported yet",
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x, \
             label) REFERENCES `sq_scratch.pk_t`(id, sub) NOT ENFORCED",
            "Named primary key constraint is not supported.",
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x, label) REFERENCES `sq_scratch.pk_t`(id, sub) NOT \
             ENFORCED, ADD PRIMARY KEY () NOT ENFORCED",
            "Primary key constraints must at least have one column.",
        ),
    ]);
    assert_diverging_product_restrictions(
        &[
            (
                "CREATE TABLE t1 (a STRING, b INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(sub, id) NOT ENFORCED) CLUSTER BY b, b",
                "Same column cannot be used multiple times as clustering column: 'b'",
                "Field can only appear once in clustering fields. Invalid field: b.",
            ),
            (
                "CREATE TABLE t1 (a INT64, b INT64, f STRING, FOREIGN KEY (a, f) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) CLUSTER BY a, a",
                "Same column cannot be used multiple times as clustering column: 'a'",
                "Field can only appear once in clustering fields. Invalid field: a.",
            ),
        ],
        ONE_REPEAT_SENTENCE,
    );
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN KEY (a) \
         REFERENCES t(x) NOT ENFORCED) CLUSTER BY a, b, c, d, e",
    ]);
    assert_service_replies(&[
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, id) NOT ENFORCED)",
            "Duplicate referenced column name at [1:88]",
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            "Number of foreign columns does not match the number of referenced columns at [1:84]",
        ),
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(zznosuch) \
             NOT ENFORCED)",
            "Column name zznosuch not found in sq_scratch.pk_t at [1:72]",
        ),
    ]);
}

#[test]
fn a_primary_key_breaking_the_contract_stands_the_rule_down() {
    #[derive(Debug)]
    struct Odd {
        columns: Vec<Column>,
        key: Vec<usize>,
    }
    impl Table for Odd {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn name(&self) -> &str {
            "odd"
        }
        fn columns(&self) -> &[Column] {
            &self.columns
        }
        fn primary_key(&self) -> Option<&[usize]> {
            Some(&self.key)
        }
        fn anonymization_user_id_column_name_path(&self) -> Option<&[String]> {
            None
        }
        fn is_partitioned(&self) -> bool {
            false
        }
    }
    struct Only(Arc<Odd>);
    impl CatalogAnswers for Only {
        fn unanswered(&self, _path: &[&str]) -> CatalogError {
            CatalogError::NotFound
        }

        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            match path.last() {
                Some(name) if name.eq_ignore_ascii_case("odd") => {
                    Ok(Arc::clone(&self.0) as Arc<dyn Table>)
                }
                _ => Err(self.unanswered(path)),
            }
        }
    }
    for key in [vec![], vec![7], vec![0, 0]] {
        let catalog = StubCatalog(Only(Arc::new(Odd {
            columns: vec![Column::new("k", Type::Int64), Column::new("j", Type::Int64)],
            key,
        })));
        for sql in [
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES odd(k) NOT ENFORCED)",
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES odd(k, j) NOT \
             ENFORCED)",
        ] {
            assert!(
                analyze(sql, &catalog).is_ok(),
                "should stand down and resolve: `{sql}`"
            );
        }
    }
}

#[test]
#[should_panic(expected = "a stated primary key has at least one column")]
fn a_simple_table_may_not_state_an_empty_primary_key() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![]);
}

#[test]
#[should_panic(expected = "primary key offset out of range")]
fn a_simple_table_may_not_state_a_primary_key_offset_past_its_columns() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![1]);
}

#[test]
#[should_panic(expected = "primary key names a column twice")]
fn a_simple_table_may_not_state_a_primary_key_naming_a_column_twice() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![0, 0]);
}

#[test]
fn a_partitioning_column_is_refused_before_the_foreign_keys_match_mode_is() {
    assert!(
        err(
            "CREATE TABLE t1 (a INT64, b STRING, PRIMARY KEY (A) NOT ENFORCED, FOREIGN KEY (a, \
             b) REFERENCES KeyValue (Key, Value) MATCH FULL ON UPDATE CASCADE NOT ENFORCED) \
             PARTITION BY a"
        )
        .message()
        .starts_with("PARTITION BY expression must be _PARTITIONDATE"),
        "match_mode=FULL, update_action=CASCADE and an INT64 partitioning column all resolve, \
         so which refusal the statement gets is an ordering claim: the partitioning column is \
         answered first, and `MATCH is not supported for FOREIGN KEY` never reached",
    );
}
