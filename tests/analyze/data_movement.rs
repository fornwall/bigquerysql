use super::{catalog, tree};
use bigquerysql::catalog::{
    CatalogError, CatalogFailure, ConstantEvaluation, ConstantEvaluator, Table,
};
use bigquerysql::{Catalog, ErrorKind, Type, resolved as r};
use std::sync::Arc;

fn load(options: &str) -> String {
    format!("LOAD DATA INTO ds.t FROM FILES(uris = ['gs://bucket/x'], {options})")
}

#[test]
fn load_data_takes_only_the_options_of_its_format() {
    // Measured 2026-10-21, in the order BigQuery checks the options.
    let options = [
        "compression = 'GZIP'",
        "allow_jagged_rows = TRUE",
        "allow_quoted_newlines = TRUE",
        "encoding = 'UTF-8'",
        "field_delimiter = ','",
        "quote = ''",
        "null_marker = ''",
        "null_markers = ['x']",
        "sheet_range = 'x'",
        "skip_leading_rows = 0",
        "max_bad_records = 0",
        "ignore_unknown_values = FALSE",
        "projection_fields = ['a']",
        "enable_logical_types = TRUE",
        "json_extension = 'GEOJSON'",
        "enum_as_string = TRUE",
        "enable_list_inference = TRUE",
        "preserve_ascii_control_characters = TRUE",
        "reference_file_schema_uri = 'x'",
        "column_name_character_map = 'V2'",
        "source_column_match = 'NAME'",
    ];
    // An `x` for each option above that the format takes.
    let taken = [
        ("AVRO", ".............x....x.."),
        ("CLOUD_BIGTABLE", "....................."),
        ("CSV", "xxxxxxxx.xxx.....x.xx"),
        ("DATASTORE_BACKUP", "............x........"),
        ("DELTA_LAKE", "....................."),
        ("GOOGLE_SHEETS", "........xxx.........."),
        ("ICEBERG", "....................."),
        ("JSON", "x..x......xx..x......"),
        ("ORC", "..................x.."),
        ("PARQUET", "...............xx.xx."),
    ];
    for (format, taken) in taken {
        let not_loaded = format!("Unknown storage format: {format}");
        let refused = |option: &str| {
            let name = option.split(' ').next().unwrap();
            format!("{name} option not valid for format {format}.")
        };
        for (option, taken) in options.iter().zip(taken.chars()) {
            match tree(&catalog(), &load(&format!("format = '{format}', {option}"))) {
                Ok(_) => assert_eq!(taken, 'x', "{format} {option}"),
                Err(error) if taken == 'x' => assert_eq!(error.message(), not_loaded),
                Err(error) => assert_eq!(error.message(), refused(option)),
            }
        }
        let mut reversed: Vec<_> = options.into_iter().rev().collect();
        reversed.retain(|option| *option != "null_markers = ['x']");
        let sql = load(&format!("format = '{format}', {}", reversed.join(", ")));
        let first = options
            .iter()
            .zip(taken.chars())
            .find(|(_, taken)| *taken == '.');
        let error = tree(&catalog(), &sql).unwrap_err();
        assert_eq!(error.message(), refused(first.unwrap().0));
    }
}

/// Evaluates every computed constant to this, over the tables of the fixture.
pub(crate) struct Evaluates(pub(crate) ConstantEvaluation);

impl Catalog for Evaluates {
    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        catalog().find_table(path)
    }

    fn evaluate_constant(
        &self,
        _value: &r::Expr,
        _evaluator: ConstantEvaluator,
    ) -> Result<ConstantEvaluation, CatalogFailure> {
        Ok(self.0.clone())
    }
}

#[test]
fn load_data_checks_a_computed_option_once_the_catalog_evaluates_it() {
    let sql = load("format = 'CSV', skip_leading_rows = CAST(1/0 AS INT64)");
    let failed = ConstantEvaluation::EvaluationError("division by zero: 1 / 0".into());
    let negative = ConstantEvaluation::Evaluated(r::Value::Int64(-1));
    for (evaluation, message) in [
        (
            failed,
            "division by zero: 1 / 0; failed to set 'skip_leading_rows' in OPTIONS()",
        ),
        (negative, "skip_leading_rows may not be negative."),
    ] {
        let error = tree(&Evaluates(evaluation), &sql).unwrap_err();
        assert_eq!(error.to_string(), message);
    }
    tree(&catalog(), &sql).unwrap();
    // Unevaluated, the value may be the error BigQuery reports first.
    let error = tree(&catalog(), &sql.replace("'CSV'", "'JSON', quote = 'ab'")).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

/// Reads the format `ok` of a date or time, and no other.
struct ReadsOneFormat;

impl Catalog for ReadsOneFormat {
    fn unusable_format(&self, ty: &Type, format: &str) -> Option<String> {
        (format != "ok").then(|| format!("no {format} of {ty}"))
    }
}

/// Dry runs of 2026-12-30, whose formats are `nope`, `Q` and the like.
#[test]
fn the_formats_of_dates_and_times_are_checked_in_turn_before_the_format_of_the_files() {
    for (options, message) in [
        (
            "format = 'AVRO', date_format = 'ok'",
            "Option 'date_format' not supported for format AVRO",
        ),
        (
            "format = 'AVRO', date_format = 'x'",
            "Invalid format for option 'date_format': no x of DATE",
        ),
        (
            "format = 'CSV', time_format = 'x', date_format = 'y'",
            "Invalid format for option 'date_format': no y of DATE",
        ),
        (
            "format = 'CSV', timestamp_format = 'x', datetime_format = 'y'",
            "Invalid format for option 'datetime_format': no y of DATETIME",
        ),
        (
            "format = 'CSV', enable_logical_types = TRUE, time_format = 'x'",
            "Invalid format for option 'time_format': no x of TIME",
        ),
        (
            "format = 'CSV', timestamp_format = 'x', skip_leading_rows = -1",
            "skip_leading_rows may not be negative.",
        ),
        (
            "format = 'PARQUET', timestamp_format = 'x', time_zone = 'UTC'",
            "option 'time_zone' is not supported for format PARQUET",
        ),
    ] {
        let external = format!("CREATE EXTERNAL TABLE d.t OPTIONS(uris = ['gs://b/x'], {options})");
        for sql in [load(options), external] {
            let error = tree(&ReadsOneFormat, &sql).unwrap_err();
            assert_eq!(error.message(), message, "{sql}");
        }
    }
    tree(&ReadsOneFormat, &load("format = 'CSV', date_format = 'ok'")).unwrap();
}
