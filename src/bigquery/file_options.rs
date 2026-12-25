//! The formats of the files BigQuery reads, and its rules for the options of `LOAD DATA ... FROM
//! FILES` and `CREATE EXTERNAL TABLE`.

use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::ddl_option::{OptionTarget, lookup};
use crate::bigquery::option_setting::{invalid_option_value, null_elements};
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::error::{Error, Result};
use crate::resolved::Value;
use crate::{TimeZoneOffsets, ZoneOffset};
use std::fmt;

const FORMATS: [&str; 10] = [
    "AVRO",
    "CLOUD_BIGTABLE",
    "CSV",
    "DATASTORE_BACKUP",
    "DELTA_LAKE",
    "GOOGLE_SHEETS",
    "ICEBERG",
    "JSON",
    "ORC",
    "PARQUET",
];

/// What errors call the format of an object table.
pub(crate) const OBJECT_TABLE_FORMAT: &str = "UNKNOWN_FORMAT";

/// The formats a table can be defined over but not loaded from.
const NOT_LOADED: [&str; 3] = ["CLOUD_BIGTABLE", "DATASTORE_BACKUP", "GOOGLE_SHEETS"];

/// The formats of the files that `EXPORT MODEL` writes.
const MODEL_FORMATS: [&str; 2] = ["ML_TF_SAVED_MODEL", "ML_XGBOOST_BOOSTER"];

/// The options besides `format` that name one of a few values, matched without case.
const VALUES: [(&str, &[&str]); 14] = [
    ("column_name_character_map", &["STRICT", "V1", "V2"]),
    ("compression", &["GZIP"]),
    ("decimal_target_types", &["BIGNUMERIC", "NUMERIC", "STRING"]),
    ("distance_type", &["COSINE", "DOT_PRODUCT", "EUCLIDEAN"]),
    (
        "encoding",
        &[
            "ISO-8859-1",
            "ISO_8859_1",
            "UTF-16BE",
            "UTF-16LE",
            "UTF-32BE",
            "UTF-32LE",
            "UTF-8",
            "UTF16BE",
            "UTF16LE",
            "UTF32BE",
            "UTF32LE",
            "UTF8",
        ],
    ),
    ("file_format", &["PARQUET"]),
    (
        "file_set_spec_type",
        &["FILE_SYSTEM_MATCH", "NEW_LINE_DELIMITED_MANIFEST"],
    ),
    ("index_type", &["IVF", "TREE_AH"]),
    ("json_extension", &["GEOJSON"]),
    ("managed_table_type", &["BIGLAKE", "NATIVE"]),
    ("metadata_cache_mode", &["AUTOMATIC", "MANUAL"]),
    ("object_metadata", &["DIRECTORY", "SIMPLE"]),
    ("source_column_match", &["NAME", "POSITION"]),
    ("table_format", &["ICEBERG"]),
];

/// The options for how a file writes dates and times. BigQuery's errors call each `date_format`.
const TIME_FORMATS: [&str; 4] = [
    "date_format",
    "datetime_format",
    "time_format",
    "timestamp_format",
];

/// The options only some formats take, with those formats, in the order BigQuery checks them.
const FORMAT_OPTIONS: [(&str, &[&str]); 23] = [
    ("compression", &["CSV", "JSON"]),
    ("allow_jagged_rows", &["CSV"]),
    ("allow_quoted_newlines", &["CSV"]),
    ("encoding", &["CSV", "JSON"]),
    ("field_delimiter", &["CSV"]),
    ("quote", &["CSV"]),
    ("null_marker", &["CSV"]),
    ("null_markers", &["CSV"]),
    ("sheet_range", &["GOOGLE_SHEETS"]),
    ("skip_leading_rows", &["CSV", "GOOGLE_SHEETS"]),
    ("max_bad_records", &["CSV", "JSON", "GOOGLE_SHEETS"]),
    ("ignore_unknown_values", &["CSV", "JSON"]),
    ("projection_fields", &["DATASTORE_BACKUP"]),
    ("enable_logical_types", &["AVRO"]),
    ("bigtable_options", &["CLOUD_BIGTABLE"]),
    ("json_extension", &["JSON"]),
    ("enum_as_string", &["PARQUET"]),
    ("enable_list_inference", &["PARQUET"]),
    ("preserve_ascii_control_characters", &["CSV"]),
    ("require_partition_filter", &["DELTA_LAKE", "ICEBERG"]),
    ("reference_file_schema_uri", &["AVRO", "ORC", "PARQUET"]),
    ("column_name_character_map", &["CSV", "PARQUET"]),
    ("source_column_match", &["CSV"]),
];

/// The name errors use for the file format `written`, or `None` if it names none.
pub(crate) fn file_format(written: &str) -> Option<&'static str> {
    if written.eq_ignore_case("NEWLINE_DELIMITED_JSON") {
        return Some("JSON");
    }
    FORMATS
        .into_iter()
        .find(|format| format.eq_ignore_case(written))
}

/// What is wrong with the `value` of `option`, written as `name` in `list`, whatever the other
/// options are.
pub(crate) fn value_error(
    target: OptionTarget,
    option: &str,
    value: &Value,
    name: &str,
    list: &str,
) -> Option<String> {
    let (elements, is_list) = match value {
        Value::Array(elements) => (&elements[..], true),
        value => (std::slice::from_ref(value), false),
    };
    elements.iter().find_map(|element| match element {
        Value::Null if is_list && option != "decimal_target_types" => {
            Some(null_elements(name, list))
        }
        Value::String(written) if !is_accepted(target, option, written) => {
            Some(invalid_option_value(written, name, list))
        }
        _ => None,
    })
}

fn is_accepted(target: OptionTarget, option: &str, written: &str) -> bool {
    match (option, target) {
        ("format", OptionTarget::ExportModel) => {
            return MODEL_FORMATS
                .iter()
                .any(|format| format.eq_ignore_case(written));
        }
        ("format", _) => return file_format(written).is_some(),
        ("model_type", _) => return super::model::is_model_type(written),
        _ => {}
    }
    let values = VALUES.iter().find(|(name, _)| *name == option);
    values.is_none_or(|(_, values)| values.iter().any(|value| value.eq_ignore_case(written)))
}

/// The options a list sets, by their declared names. `NULL` and an empty list leave an option
/// unset.
pub(crate) struct FileOptions {
    target: OptionTarget,
    values: Vec<(&'static str, Value)>,
    /// The options whose values the catalog did not evaluate.
    unknown: Vec<&'static str>,
}

impl FileOptions {
    pub(crate) fn new(target: OptionTarget) -> Self {
        FileOptions {
            target,
            values: Vec::new(),
            unknown: Vec::new(),
        }
    }

    /// Adds the value of the option that errors call `name`, or `None` if the catalog did not
    /// evaluate it.
    pub(crate) fn push(&mut self, name: &str, value: Option<Value>) -> Result<()> {
        let option = lookup(self.target, name)
            .expect("a list with an undeclared option is rejected by its names")
            .name;
        match value {
            None => self.unknown.push(option),
            Some(Value::Null) => {}
            Some(Value::Array(elements)) if elements.is_empty() => {}
            Some(value) => {
                let list = self.target.list_name();
                if let Some(message) = value_error(self.target, option, &value, name, list) {
                    return self.unless_skipped(invalid!("{message}"));
                }
                self.values.push((option, value));
            }
        }
        Ok(())
    }

    /// Checks the options against each other and the clauses of the statement.
    pub(crate) fn check(
        &self,
        declares_columns: bool,
        has_partition_columns: bool,
        time_zones: Option<&dyn TimeZoneOffsets>,
    ) -> Result<()> {
        self.check_in_order(declares_columns, has_partition_columns, time_zones)
            .or_else(|message| self.unless_skipped(invalid!("{message}")))
    }

    /// `error`, or that analysis cannot tell the error once it has skipped a value, which
    /// BigQuery may report first.
    fn unless_skipped(&self, error: Error) -> Result<()> {
        Err(if self.unknown.is_empty() {
            error
        } else {
            Error::unsupported(
                "a rejection that depends on an option value computed by an expression the \
                 catalog did not evaluate",
            )
        })
    }

    /// The rules in the order BigQuery applies them, each with its message.
    ///
    /// The elements of `date_format` and its like are not checked, so a malformed one is accepted
    /// or, where a later rule rejects the statement, reported as that rule words it.
    fn check_in_order(
        &self,
        declares_columns: bool,
        has_partition_columns: bool,
        time_zones: Option<&dyn TimeZoneOffsets>,
    ) -> std::result::Result<(), String> {
        reject_if(
            !has_partition_columns && self.is_set("hive_partition_uri_prefix"),
            "hive_partition_uri_prefix needs to be used with WITH PARTITION COLUMNS.",
        )?;
        reject_if(self.is_missing("uris"), "required option uris missing")?;
        reject_if(
            self.is_set("object_metadata") && self.is_set("format"),
            "cannot explicitly specify format for object table",
        )?;
        let Some(format) = self.format() else {
            return reject_if(self.is_missing("format"), "required option format missing");
        };
        let maps_column_names = self.is_set("column_name_character_map");
        reject_if(
            maps_column_names && declares_columns,
            "column_name_character_map is not allowed when table schema is specified",
        )?;
        reject_if(
            self.is_negative("max_bad_records"),
            "max_bad_records may not be negative.",
        )?;
        if let Some(delimiter) = self.string("field_delimiter") {
            let character = single_character(delimiter).ok_or_else(|| {
                format!("Field delimiter must be a single character, found:\"{delimiter}\".")
            })?;
            reject_if(
                !matches!(character, '\u{1}'..='\u{ff}'),
                "Field delimiter must be a Unicode code point between 1 and 255 inclusive.",
            )?;
        }
        if let Some(quote) = self.string("quote").filter(|quote| !quote.is_empty()) {
            let character =
                single_character(quote).ok_or("Quote char must be at most a single character.")?;
            reject_if(
                character > '\u{ff}',
                "Quote char must be a Unicode code point between 0 and 255 inclusive.",
            )?;
        }
        reject_if(
            self.is_negative("skip_leading_rows"),
            "skip_leading_rows may not be negative.",
        )?;
        reject_if(
            self.is_set("null_marker") && self.is_set("null_markers"),
            "null_marker and null_markers are mutually exclusive and should not be set together.",
        )?;
        let column_match = self.string("source_column_match").unwrap_or_default();
        reject_if(
            !declares_columns && column_match.eq_ignore_case("POSITION"),
            "source_column_match cannot be set to POSITION when using autodetect.",
        )?;
        reject_if(
            declares_columns && column_match.eq_ignore_case("NAME"),
            "source_column_match cannot be set to NAME when providing the table schema.",
        )?;
        let is_text = matches!(format, "CSV" | "JSON");
        if let Some(zone) = self.string("time_zone") {
            reject_if(
                time_zones.is_some_and(|zones| !is_time_zone_name(zone, zones)),
                format_args!("time_zone {zone} is not valid."),
            )?;
            reject_if(
                !is_text,
                format_args!("option 'time_zone' is not supported for format {format}"),
            )?;
        }
        let sets_date_format = TIME_FORMATS.iter().any(|option| self.is_set(option));
        reject_if(
            !is_text && sets_date_format,
            format_args!("Option 'date_format' not supported for format {format}"),
        )?;
        for (option, formats) in FORMAT_OPTIONS {
            reject_if(
                !formats.contains(&format) && self.is_set(option),
                format_args!("{option} option not valid for format {format}."),
            )?;
        }
        if self.target != OptionTarget::ExternalTable {
            return reject_if(
                NOT_LOADED.contains(&format),
                format_args!("Unknown storage format: {format}"),
            );
        }
        reject_if(
            maps_column_names,
            "column_name_character_map is not allowed in CREATE EXTERNAL TABLE.",
        )?;
        reject_if(
            format == "CLOUD_BIGTABLE" && !self.is_set("bigtable_options"),
            "format CLOUD_BIGTABLE needs a valid bigtable_option.",
        )
    }

    /// The format that errors name, which an object table does not set.
    pub(crate) fn format(&self) -> Option<&'static str> {
        if self.is_set("object_metadata") {
            return Some(OBJECT_TABLE_FORMAT);
        }
        self.string("format").and_then(file_format)
    }

    /// The value that counts, which is the last one set.
    fn value(&self, name: &str) -> Option<&Value> {
        let set = self.values.iter().rfind(|(option, _)| *option == name);
        set.map(|(_, value)| value)
    }

    fn is_set(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    fn is_missing(&self, name: &str) -> bool {
        !self.is_set(name) && !self.unknown.contains(&name)
    }

    fn is_negative(&self, name: &str) -> bool {
        matches!(self.value(name), Some(Value::Int64(..0)))
    }

    fn string(&self, name: &str) -> Option<&str> {
        match self.value(name) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        }
    }
}

fn reject_if(is_rejected: bool, message: impl fmt::Display) -> std::result::Result<(), String> {
    if is_rejected {
        return Err(message.to_string());
    }
    Ok(())
}

fn single_character(text: &str) -> Option<char> {
    let mut characters = text.chars();
    let first = characters.next();
    first.filter(|_| characters.next().is_none())
}

fn is_time_zone_name(written: &str, zones: &dyn TimeZoneOffsets) -> bool {
    parse_zone_offset(written) == ZoneOffsetForm::NotAnOffset
        && zones.offset_at_instant(written, 0) != ZoneOffset::NoSuchZone
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_name_declared_options_and_formats() {
        use OptionTarget::{ExternalTable, Table, VectorIndex};
        let is_declared = |targets: &[OptionTarget], name| {
            let mut declared = targets.iter().filter_map(|target| lookup(*target, name));
            declared.any(|option| option.name == name)
        };
        for (name, _) in VALUES {
            assert!(
                is_declared(&[ExternalTable, Table, VectorIndex], name),
                "{name}"
            );
        }
        for (name, _) in FORMAT_OPTIONS {
            assert!(is_declared(&[ExternalTable], name), "{name}");
        }
        for format in FORMAT_OPTIONS.iter().flat_map(|(_, formats)| *formats) {
            assert!(FORMATS.contains(format), "{format}");
        }
    }
}
