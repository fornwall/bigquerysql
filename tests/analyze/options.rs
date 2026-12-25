use super::{assert_cases, catalog, tree};
use crate::schema::table;
use bigquerysql::ErrorKind;
use bigquerysql::{AnalysisKind, SimpleCatalog, Span};

#[test]
fn an_object_type_rejects_options_declared_for_other_object_types() {
    let catalog = SimpleCatalog::new()
        .with_table(table("lcc_data", "a INT64"))
        .with_table(table("sweep", "c_int64 INT64"));
    assert_cases(
        |sql| tree(&catalog, sql),
        "
        CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(kms_key_name = 1)
          Unknown option: kms_key_name at [1:77]
        CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(require_partition_filter = 1)
          Unknown option: require_partition_filter at [1:77]
        CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(max_staleness = 1)
          Unknown option: max_staleness at [1:77]
        CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(partition_expiration_days = 1)
          Unknown option: partition_expiration_days at [1:77]
        CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(file_format = 1)
          Unknown option: file_format at [1:77]
        CREATE SNAPSHOT TABLE sq_scratch.zz_snq_a CLONE sq_scratch.lcc_data OPTIONS(privacy_policy = 1)
          Unknown option: privacy_policy at [1:77]
        CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS(expiration_timestamp = 1) AS SELECT c_int64 FROM sq_scratch.sweep
          Option expiration_timestamp value has type INT64 which cannot be coerced to expected type TIMESTAMP at [1:83]
        CREATE MATERIALIZED VIEW sq_scratch.opt_probe_mvzz OPTIONS(kms_key_name = 1) AS SELECT c_int64 FROM sq_scratch.sweep
          Expected type STRING; found INT64; failed to set 'kms_key_name' in OPTIONS() at [1:75]
        ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(tags += [('a', 'b')])
        ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(labels += [('a', 'b')])
          Operators '+=' and '-=' are not allowed for option labels at [1:69]
        ALTER MATERIALIZED VIEW IF EXISTS sq_scratch.no_such_mv SET OPTIONS(allow_non_incremental_definition = true)
          Unknown option: allow_non_incremental_definition at [1:69]
        CREATE FUNCTION sq_scratch.f(x STRING) RETURNS STRING OPTIONS(data_governance_type = 'x') AS (x)
          'x' is not a valid value; failed to set 'data_governance_type' in function OPTIONS
        ",
    );
}

#[test]
fn alter_table_constraint_changes_do_not_support_if_exists() {
    const IF_EXISTS: &str = "ALTER TABLE with constraint changes does not support IF EXISTS clause";
    for sql in [
        "ALTER TABLE IF EXISTS t DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE IF EXISTS t DROP CONSTRAINT IF EXISTS c",
        "ALTER TABLE IF EXISTS t ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD CONSTRAINT c PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD CONSTRAINT c FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD CONSTRAINT c CHECK (x > 0)",
        "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x'), DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE IF EXISTS t DROP PRIMARY KEY IF EXISTS, SET OPTIONS(description = 'x')",
        "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x'), DROP CONSTRAINT IF EXISTS c",
        "ALTER TABLE IF EXISTS t SET OPTIONS(description = 'x'), ADD CONSTRAINT c PRIMARY KEY (x) \
         NOT ENFORCED",
        "ALTER TABLE IF EXISTS t ADD FOREIGN KEY (x) REFERENCES t(x) NOT ENFORCED, SET \
         OPTIONS(description = 'x')",
        "ALTER TABLE IF EXISTS t SET OPTIONS(zzz_nope = 1), DROP PRIMARY KEY IF EXISTS",
        "ALTER TABLE IF EXISTS t ADD PRIMARY KEY (nonesuch) NOT ENFORCED",
        "ALTER TABLE IF EXISTS no_such_table DROP PRIMARY KEY IF EXISTS",
    ] {
        let error = tree(&catalog(), sql).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("{IF_EXISTS} at [1:1]"),
            "for `{sql}`"
        );
        assert_eq!(error.span(), Some(Span::new(0, sql.len())), "for `{sql}`");
        assert_eq!(
            error.kind(),
            ErrorKind::Analysis(AnalysisKind::Invalid),
            "for `{sql}`"
        );
    }
}

#[test]
fn a_temporary_sql_function_takes_any_library() {
    use crate::cluster_by::tree_in_a_script;
    for library in ["'gs://a/b.js'", "['gs://a/b.js']", "1"] {
        let sql = format!("CREATE TEMP FUNCTION f() AS (1) OPTIONS(library = {library})");
        assert!(tree_in_a_script(&sql).is_ok(), "{sql}");
        let stored = sql.replace("TEMP FUNCTION f", "FUNCTION sq_scratch.f");
        assert!(tree_in_a_script(&stored).is_err(), "{stored}");
    }
}
