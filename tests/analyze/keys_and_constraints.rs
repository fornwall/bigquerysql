use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::{
    ACCEPTED, analyzed_against, assert_bigquery_restrictions, assert_outcomes,
    assert_outcomes_against, assert_resolves, rejected, rejected_against, resolved,
};
use bigquerysql::ErrorKind;
use bigquerysql::{
    AnalysisKind, Column, SimpleCatalog, SimpleTable, Type,
    catalog::{CatalogError, Table},
};
use std::sync::Arc;

#[test]
fn enforced_keys_are_refused() {
    const PRIMARY: &str = "Enforcement of primary keys is not supported";
    const FOREIGN: &str = "Enforcement of foreign keys is not supported yet";
    #[rustfmt::skip]
    assert_outcomes(&[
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
    assert_outcomes(&[(
        "CREATE TABLE t1 (a INT64, s STRUCT<q INT64>, PRIMARY KEY (a)) CLUSTER BY s.q",
        "Entries in the CLUSTER BY clause must be column names",
    )]);
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED)",
        "CREATE TABLE t1 (a INT64, PRIMARY KEY (a) NOT ENFORCED) AS SELECT 1 AS a",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED",
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) REFERENCES t(x) NOT \
         ENFORCED",
    ]);
}

#[test]
fn an_unenforced_keys_options_are_checked_in_written_order() {
    assert_outcomes(&[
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
}

#[test]
fn key_errors_found_while_resolving_are_positioned() {
    assert_outcomes(&[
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
fn a_foreign_key_may_not_carry_match_or_referential_actions() {
    const MATCH: &str = "MATCH is not supported for FOREIGN KEY";
    const ON_UPDATE: &str = "ON UPDATE is not supported for FOREIGN KEY";
    const ON_DELETE: &str = "ON DELETE is not supported for FOREIGN KEY";
    #[rustfmt::skip]
    assert_outcomes(&[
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
    // MATCH must precede the referential actions.
    assert_outcomes(&[(
        "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) ON UPDATE CASCADE MATCH FULL \
         NOT ENFORCED)",
        "Syntax error: Expected \")\" or \",\" but got keyword MATCH at [1:77]",
    )]);
}

#[test]
fn a_primary_key_may_not_be_named_or_empty() {
    const NAMED: &str = "Named primary key constraint is not supported.";
    const EMPTY: &str = "Primary key constraints must at least have one column.";
    #[rustfmt::skip]
    assert_bigquery_restrictions(&[
        ("ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED", NAMED),
        ("ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY () NOT ENFORCED", NAMED),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY () NOT ENFORCED)", EMPTY),
        ("CREATE TABLE t1 (a INT64, PRIMARY KEY () NOT ENFORCED) AS SELECT 1 AS a", EMPTY),
        ("ALTER TABLE t ADD PRIMARY KEY () NOT ENFORCED", EMPTY),
    ]);

    assert_outcomes(&[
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
            "CREATE TABLE t1 (a INT64, b INT64, PRIMARY KEY () NOT ENFORCED) CLUSTER BY a, a",
            "Field can only appear once in clustering fields. Invalid field: a.",
        ),
    ]);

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

    assert_outcomes(&[(
        "ALTER TABLE t ADD PRIMARY KEY (x) NOT ENFORCED, ADD CONSTRAINT c PRIMARY KEY (label) \
         NOT ENFORCED",
        "ALTER TABLE only supports one ADD PRIMARY KEY action at [1:49]",
    )]);
}

#[test]
fn the_constraint_scan_stops_after_an_unenforced_foreign_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED, \
         FOREIGN KEY (b) REFERENCES t(x))",
        "CREATE TABLE t1 (a INT64 REFERENCES t(x) NOT ENFORCED, b INT64, FOREIGN KEY (b) \
         REFERENCES t(x))",
        "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, ADD PRIMARY KEY (x)",
        "ALTER TABLE t DROP CONSTRAINT IF EXISTS c, ADD CONSTRAINT c1 FOREIGN KEY (x) REFERENCES \
         t(x) NOT ENFORCED, ADD CONSTRAINT c2 FOREIGN KEY (label) REFERENCES t(label), ADD \
         PRIMARY KEY (x)",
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

    assert_outcomes(&[
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED \
             OPTIONS(description = 'x'))",
            "Options are not supported for FOREIGN KEY",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED, \
             PRIMARY KEY (b) NOT ENFORCED OPTIONS(description = 'x'))",
            "Primary key options are not supported",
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
    const COUNT: &str = "Foreign Key constraint references 1 column, but the referenced table \
                         sq_scratch.pk_t has 2 primary keys";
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
    assert_outcomes(&[
        (
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES `sq_scratch.pk_t`(id) NOT \
             ENFORCED)",
            COUNT,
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
            COUNT,
        ),
        (
            "CREATE OR REPLACE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED)",
            COUNT,
        ),
        (
            "ALTER TABLE t ADD FOREIGN KEY (x) REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED",
            COUNT,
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
            COUNT,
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
            COUNT,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (b) REFERENCES `sq_scratch.pk_t`(id) NOT \
             ENFORCED) OPTIONS(description = 'x', description = 'y')",
            COUNT,
        ),
        (
            "CREATE TABLE t1 (a INT64 OPTIONS(kms_key_name = 'x'), b INT64, FOREIGN KEY (b) \
             REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED)",
            COUNT,
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64, b INT64, FOREIGN KEY (b) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, \
             1 AS b FROM UNNEST([1,2]) AS n",
            COUNT,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (b) REFERENCES `sq_scratch.pk_t`(id) NOT \
             ENFORCED) CLUSTER BY a, a",
            COUNT,
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN KEY (a) \
             REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED) CLUSTER BY a, b, c, d, e",
            COUNT,
        ),
        (
            "CREATE TABLE t1 (a INT64, b STRING, PRIMARY KEY () NOT ENFORCED, FOREIGN KEY (a) \
             REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED)",
            COUNT,
        ),
        (
            "ALTER TABLE t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED, ADD FOREIGN KEY (x) \
             REFERENCES `sq_scratch.pk_t`(id) NOT ENFORCED",
            COUNT,
        ),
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
            "CREATE TABLE t1 (a STRING, b INT64, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(sub, id) NOT ENFORCED) CLUSTER BY b, b",
            "Field can only appear once in clustering fields. Invalid field: b.",
        ),
        (
            "CREATE TABLE t1 (a INT64, b INT64, f STRING, FOREIGN KEY (a, f) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) CLUSTER BY a, a",
            "Field can only appear once in clustering fields. Invalid field: a.",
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
    assert_resolves(&[
        "CREATE TABLE t1 (a INT64, b INT64, c INT64, d INT64, e INT64, FOREIGN KEY (a) \
         REFERENCES t(x) NOT ENFORCED) CLUSTER BY a, b, c, d, e",
    ]);
    assert_outcomes(&[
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
        analyzed_against(
            &catalog,
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES odd(k) NOT ENFORCED)",
        );
        analyzed_against(
            &catalog,
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES odd(k, j) NOT \
             ENFORCED)",
        );
    }
}

#[test]
#[should_panic(expected = "a stated primary key has at least one column")]
fn simple_table_refuses_an_empty_primary_key() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![]);
}

#[test]
#[should_panic(expected = "primary key offset out of range")]
fn simple_table_refuses_a_primary_key_offset_past_its_columns() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![1]);
}

#[test]
#[should_panic(expected = "primary key names a column twice")]
fn simple_table_refuses_a_primary_key_naming_a_column_twice() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![0, 0]);
}

#[test]
fn a_partitioning_column_is_checked_before_a_match_mode() {
    assert!(
        rejected(
            "CREATE TABLE t1 (a INT64, b STRING, PRIMARY KEY (A) NOT ENFORCED, FOREIGN KEY (a, \
             b) REFERENCES KeyValue (Key, Value) MATCH FULL ON UPDATE CASCADE NOT ENFORCED) \
             PARTITION BY a"
        )
        .message()
        .starts_with("PARTITION BY expression must be _PARTITIONDATE")
    );
}

#[test]
fn create_table_resolves_its_keys() {
    assert!(
        resolved(
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES KeyValue (Key) NOT ENFORCED)"
        )
        .contains(
            "foreign_key: [a] REFERENCES KeyValue [0] MATCH SIMPLE ON UPDATE NO_ACTION ON \
             DELETE NO_ACTION NOT ENFORCED"
        )
    );
    assert!(
        resolved("CREATE TABLE t1 (x INT64, PRIMARY KEY(x) NOT ENFORCED)")
            .contains("primary_key: [x] NOT ENFORCED")
    );
}

#[test]
fn a_foreign_key_column_type_must_support_equality() {
    assert_outcomes(&[
        (
            "CREATE TABLE tt (x GEOGRAPHY, FOREIGN KEY (x) REFERENCES GeographyTable (geo1))",
            "The type of the referencing column x does not support equality ('=') and \
             therefore is not compatible with foreign keys at [1:44]",
        ),
        (
            "CREATE TABLE tt (x GEOGRAPHY REFERENCES GeographyTable (geo1))",
            "The type of the referencing column x does not support equality ('=') and \
             therefore is not compatible with foreign keys at [1:18]",
        ),
        (
            "CREATE TABLE tt (x JSON, FOREIGN KEY (x) REFERENCES JSONTable (json_col))",
            "The type of the referencing column x does not support equality ('=') and \
             therefore is not compatible with foreign keys at [1:39]",
        ),
        (
            "CREATE TABLE tt (x STRING, FOREIGN KEY (x) REFERENCES KeyValue (Key))",
            "Referenced column Key from KeyValue is not compatible with the referencing \
             column x at [1:65]",
        ),
    ]);
    assert!(
        resolved(
            "CREATE TABLE tt (x FLOAT64, FOREIGN KEY (x) REFERENCES KeyValue (Key) NOT ENFORCED)"
        )
        .contains("foreign_key: [x] REFERENCES KeyValue [0]")
    );
    // INT64 and UINT64 compare without a common supertype.
    let narrow = SimpleCatalog::new().with_table(SimpleTable::new(
        "narrow",
        vec![Column::new("u64", Type::Uint64)],
    ));
    let dump = analyzed_against(
        &narrow,
        "CREATE TABLE tt (x INT64, FOREIGN KEY (x) REFERENCES narrow (u64) NOT ENFORCED)",
    )
    .debug_string();
    assert!(
        dump.contains("foreign_key: [x] REFERENCES narrow [0]"),
        "{dump}"
    );
}

#[test]
fn a_ctas_key_needs_explicit_column_definitions() {
    assert_outcomes(&[
        (
            "CREATE TABLE tt (PRIMARY KEY (x)) AS SELECT 1 AS x",
            "Primary key definition is only allowed with explicit column definitions in \
             CREATE TABLE AS SELECT at [1:1]",
        ),
        (
            "CREATE TABLE tt (FOREIGN KEY (x) REFERENCES KeyValue (Key)) AS SELECT 1 AS x",
            "Foreign key definition is only allowed with explicit column definitions in \
             CREATE TABLE AS SELECT at [1:1]",
        ),
    ]);
}

#[test]
fn an_alter_foreign_key_cannot_reference_its_own_table() {
    const SELF_REFERENCE: &str =
        "ALTER TABLE self_ref ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED";
    let catalog = SimpleCatalog::new()
        .with_table(
            SimpleTable::new("self_ref", vec![Column::new("x", Type::Int64)])
                .with_primary_key(vec![0]),
        )
        .with_table(SimpleTable::new(
            "no_stated_key",
            vec![Column::new("x", Type::Int64)],
        ));
    assert_eq!(
        rejected_against(&catalog, SELF_REFERENCE).kind(),
        ErrorKind::Analysis(AnalysisKind::ProductRestriction)
    );
    // The rule stands down beside a foreign key it cannot judge, and CREATE is outside it.
    assert_outcomes_against(
        &catalog,
        &[
            (
                SELF_REFERENCE,
                "Foreign key constraints cannot reference the table itself.",
            ),
            (
                "ALTER TABLE self_ref \
                 ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED, \
                 ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED",
                ACCEPTED,
            ),
            (
                "ALTER TABLE self_ref \
                 ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED, \
                 ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED",
                ACCEPTED,
            ),
            (
                "CREATE TABLE self_ref (x INT64, FOREIGN KEY (x) REFERENCES self_ref(x) NOT \
                 ENFORCED)",
                ACCEPTED,
            ),
        ],
    );
}

#[test]
fn an_analytic_distinct_refusal_defers_to_an_unchecked_foreign_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (x INT64, y INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT \
         ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a FROM UNNEST([1,2]) \
         AS n",
        "CREATE TABLE t1 (x INT64, y INT64, a INT64 REFERENCES t(x) NOT ENFORCED) AS SELECT 1 AS \
         x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a FROM UNNEST([1,2]) AS n",
        "CREATE TABLE t1 (x INT64, y INT64, a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
         `sq_scratch.pk_t`(id, sub) NOT ENFORCED, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) \
         AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a, 'z' AS b FROM \
         UNNEST([1,2]) AS n",
    ]);
    assert_outcomes(&[
        (
            "CREATE TABLE t1 (x INT64, y INT64, a INT64, b STRING, FOREIGN KEY (a, b) REFERENCES \
             `sq_scratch.pk_t`(id, sub) NOT ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER \
             () AS y, 1 AS a, 'z' AS b FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS \
             y FROM UNNEST([1,2]) AS n",
            "Analytic function bit_and does not support DISTINCT.",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64, a INT64, FOREIGN KEY (a) REFERENCES \
             `sq_scratch.pk_t`(id) NOT ENFORCED) AS SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () \
             AS y, 1 AS a FROM UNNEST([1,2]) AS n",
            "Foreign Key constraint references 1 column, but the referenced table \
             sq_scratch.pk_t has 2 primary keys",
        ),
        (
            "CREATE TABLE t1 (x INT64, y INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x)) AS \
             SELECT 1 AS x, BIT_AND(DISTINCT n) OVER () AS y, 1 AS a FROM UNNEST([1,2]) AS n",
            "Enforcement of foreign keys is not supported yet",
        ),
    ]);
}

#[test]
fn aggregate_refusals_defer_to_an_unchecked_foreign_key() {
    assert_resolves(&[
        "CREATE TABLE t1 (x INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) AS \
         SELECT SAFE.SUM(n) AS x, 1 AS a FROM UNNEST([1,2]) AS n",
        "CREATE TABLE t1 (x INT64, a INT64, FOREIGN KEY (a) REFERENCES t(x) NOT ENFORCED) AS \
         SELECT COUNT(DISTINCT [n]) AS x, 1 AS a FROM UNNEST([1,2]) AS n",
    ]);
    assert_outcomes(&[
        (
            "CREATE TABLE t1 AS SELECT SAFE.SUM(n) AS x FROM UNNEST([1,2]) AS n",
            "SAFE is unsupported with aggregate function sum",
        ),
        (
            "CREATE TABLE t1 AS SELECT COUNT(DISTINCT [n]) AS x FROM UNNEST([1,2]) AS n",
            "Aggregate functions with DISTINCT cannot be used with arguments of type ARRAY",
        ),
    ]);
}
