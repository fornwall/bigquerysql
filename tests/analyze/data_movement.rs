use super::temporal_literal::LosAngelesOnly;
use super::{assert_cases, catalog, tree, tree_with};
use bigquerysql::catalog::{CatalogError, DdlOptionEvaluation, SimpleModel};
use bigquerysql::{AnalyzeOptions, Catalog, ErrorKind, SimpleCatalog, resolved as r};
use std::sync::Arc;

#[test]
fn export_model_checks_names_then_connection_then_values_then_model() {
    let with_a_model = SimpleCatalog::new().with_model(SimpleModel::new(["ds", "m"]));
    assert_cases(
        |sql| tree(&with_a_model, sql),
        "
        EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(zz_not_an_option = 1)
          unsupported option zz_not_an_option
        EXPORT MODEL ds.m WITH CONNECTION c OPTIONS(uri = 1)
          EXPORT MODEL statement does not support WITH CONNECTION clause.
        EXPORT MODEL ds.no_such_model OPTIONS(uri = 1)
          Expected type STRING; found INT64; failed to set 'uri' in OPTIONS() at [1:45]
        EXPORT MODEL ds.no_such_model OPTIONS(uri = 'gs://b/m')
          Model not found: ds.no_such_model at [1:14]
        EXPORT MODEL ds.no_such_model
          Model not found: ds.no_such_model at [1:14]
        EXPORT MODEL ds.m
        EXPORT MODEL ds.m OPTIONS(uri = 'gs://b/m')
        ",
    );
}

fn load(options: &str) -> String {
    format!("LOAD DATA INTO ds.t FROM FILES(uris = ['gs://b/x'], {options})")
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

/// Evaluates every computed option to this.
struct Evaluates(DdlOptionEvaluation);

impl Catalog for Evaluates {
    fn evaluate_ddl_option(&self, _value: &r::Expr) -> Result<DdlOptionEvaluation, CatalogError> {
        Ok(self.0.clone())
    }
}

#[test]
fn load_data_checks_a_computed_option_once_the_catalog_evaluates_it() {
    let sql = load("format = 'CSV', skip_leading_rows = CAST(1/0 AS INT64)");
    let failed = DdlOptionEvaluation::EvaluationError("division by zero: 1 / 0".into());
    let negative = DdlOptionEvaluation::Evaluated(r::Value::Int64(-1));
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

#[test]
fn load_data_reads_time_zone_names_from_the_caller() {
    let options = AnalyzeOptions::default().with_time_zone_offsets(Arc::new(LosAngelesOnly));
    let load_in = |zone| {
        let sql = load(&format!("format = 'CSV', time_zone = '{zone}'"));
        tree_with(&catalog(), &options, &sql).map_err(|error| error.to_string())
    };
    load_in("America/Los_Angeles").unwrap();
    for zone in ["Not/AZone", "+01:00", ""] {
        let message = format!("time_zone {zone} is not valid.");
        assert_eq!(load_in(zone), Err(message));
    }
}
