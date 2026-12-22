//! The formats of the files BigQuery reads, and its rules for the `FROM FILES` options of
//! `LOAD DATA`.

use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::option_setting::{failed_to_set, invalid_option_value};
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::error::{Error, Result, Span};
use crate::resolved::Value;
use crate::{TimeZoneOffsets, ZoneOffset};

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

/// The formats a table can be defined over but not loaded from.
const NOT_LOADED: [&str; 3] = ["CLOUD_BIGTABLE", "DATASTORE_BACKUP", "GOOGLE_SHEETS"];

/// The options besides `format` that name one of a few values, matched without case.
const VALUES: [(&str, &[&str]); 6] = [
    ("column_name_character_map", &["STRICT", "V1", "V2"]),
    ("compression", &["GZIP"]),
    ("decimal_target_types", &["BIGNUMERIC", "NUMERIC", "STRING"]),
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
    ("json_extension", &["GEOJSON"]),
    ("source_column_match", &["NAME", "POSITION"]),
];

/// The options for how a file writes dates and times. BigQuery's errors call each `date_format`.
const TIME_FORMATS: [&str; 4] = [
    "date_format",
    "datetime_format",
    "time_format",
    "timestamp_format",
];

/// The options only some formats take, with those formats, in the order BigQuery checks them.
const FORMAT_OPTIONS: [(&str, &[&str]); 21] = [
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
    ("json_extension", &["JSON"]),
    ("enum_as_string", &["PARQUET"]),
    ("enable_list_inference", &["PARQUET"]),
    ("preserve_ascii_control_characters", &["CSV"]),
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

/// What is wrong with the `value` of a `FROM FILES` option, whatever the other options are.
fn value_error(option: &str, value: &Value) -> Option<String> {
    let (elements, is_list) = match value {
        Value::Array(elements) => (&elements[..], true),
        value => (std::slice::from_ref(value), false),
    };
    elements.iter().find_map(|element| match element {
        Value::Null if is_list && option != "decimal_target_types" => Some(format!(
            "NULL elements are not allowed; {}",
            failed_to_set(option)
        )),
        Value::String(written) if !is_accepted(option, written) => {
            Some(invalid_option_value(written, option, "OPTIONS()"))
        }
        _ => None,
    })
}

fn is_accepted(option: &str, written: &str) -> bool {
    if option == "format" {
        return file_format(written).is_some();
    }
    let values = VALUES.iter().find(|(name, _)| *name == option);
    values.is_none_or(|(_, values)| values.iter().any(|value| value.eq_ignore_case(written)))
}

/// The options a `FROM FILES` list sets, by their declared names. `NULL` and an empty list
/// leave an option unset.
#[derive(Default)]
pub(crate) struct FileOptions {
    values: Vec<(&'static str, Value)>,
    skipped_a_value: bool,
}

impl FileOptions {
    /// Adds the value written at `span`, or `None` if the catalog did not evaluate it.
    pub(crate) fn push(
        &mut self,
        option: &'static str,
        value: Option<Value>,
        span: Span,
    ) -> Result<()> {
        match value {
            None => self.skipped_a_value = true,
            Some(Value::Null) => {}
            Some(Value::Array(elements)) if elements.is_empty() => {}
            Some(value) => {
                if let Some(message) = value_error(option, &value) {
                    return self.unless_skipped(Error::bigquery_restriction(Some(span), message));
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
            .or_else(|message| self.unless_skipped(Error::bigquery_restriction(None, message)))
    }

    /// `error`, or that analysis cannot tell the error once it has skipped a value, which
    /// BigQuery may report first.
    fn unless_skipped(&self, error: Error) -> Result<()> {
        Err(if self.skipped_a_value {
            Error::unsupported(
                "a rejection that depends on a FROM FILES option computed by an expression the \
                 catalog did not evaluate",
            )
        } else {
            error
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
        reject_if(!self.is_set("uris"), "required option uris missing")?;
        let format = self.string("format").and_then(file_format);
        let format = format.ok_or("required option format missing")?;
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
        let is_text = matches!(format, "CSV" | "JSON");
        if let Some(zone) = self.string("time_zone") {
            reject_if(
                time_zones.is_some_and(|zones| !is_time_zone_name(zone, zones)),
                format!("time_zone {zone} is not valid."),
            )?;
            reject_if(
                !is_text,
                format!("option 'time_zone' is not supported for format {format}"),
            )?;
        }
        let sets_date_format = TIME_FORMATS.iter().any(|option| self.is_set(option));
        reject_if(
            !is_text && sets_date_format,
            format!("Option 'date_format' not supported for format {format}"),
        )?;
        for (option, formats) in FORMAT_OPTIONS {
            reject_if(
                !formats.contains(&format) && self.is_set(option),
                format!("{option} option not valid for format {format}."),
            )?;
        }
        reject_if(
            NOT_LOADED.contains(&format),
            format!("Unknown storage format: {format}"),
        )
    }

    /// The value that counts, which is the last one set.
    fn value(&self, name: &str) -> Option<&Value> {
        let set = self.values.iter().rfind(|(option, _)| *option == name);
        set.map(|(_, value)| value)
    }

    fn is_set(&self, name: &str) -> bool {
        self.value(name).is_some()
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

fn reject_if(is_rejected: bool, message: impl Into<String>) -> std::result::Result<(), String> {
    if is_rejected {
        return Err(message.into());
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
    use crate::bigquery::ddl_option::{OptionTarget, lookup};

    #[test]
    fn the_rules_name_declared_options_and_formats() {
        let names = VALUES.map(|(name, _)| name);
        for name in names
            .into_iter()
            .chain(FORMAT_OPTIONS.map(|(name, _)| name))
        {
            let declared = lookup(OptionTarget::LoadDataFromFiles, name);
            assert_eq!(declared.map(|option| option.name), Some(name));
        }
        for format in FORMAT_OPTIONS.iter().flat_map(|(_, formats)| *formats) {
            assert!(FORMATS.contains(format), "{format}");
        }
    }
}
