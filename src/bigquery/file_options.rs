//! The formats of the files BigQuery reads, and its rules for the options of `LOAD DATA ... FROM
//! FILES` and `CREATE EXTERNAL TABLE`.

use crate::ascii::AsciiCase as _;
use crate::bigquery::ddl_option::{FILE_FORMATS, OptionTarget, lookup};
use crate::bigquery::option_setting::unevaluated_option;
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::error::Result;
use crate::resolved::Value;
use crate::{Catalog, TimeZoneOffsets, Type};
use std::fmt;

/// What errors call the format of an object table.
pub(crate) const OBJECT_TABLE_FORMAT: &str = "UNKNOWN_FORMAT";

/// The formats a table can be defined over but not loaded from.
const NOT_LOADED: [&str; 3] = ["CLOUD_BIGTABLE", "DATASTORE_BACKUP", "GOOGLE_SHEETS"];

/// The options for how a file writes dates and times, in the order BigQuery checks them. Its error
/// for a format of files that takes none of them calls each `date_format`.
const TIME_FORMATS: [(&str, Type); 4] = [
    ("date_format", Type::Date),
    ("datetime_format", Type::Datetime),
    ("time_format", Type::Time),
    ("timestamp_format", Type::Timestamp),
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

    /// Adds the value of the option `name`, or `None` if the catalog did not evaluate it.
    pub(crate) fn push(&mut self, name: &str, value: Option<Value>) {
        let option = lookup(self.target, name)
            .expect("a list with an undeclared option is rejected by its names")
            .name;
        match value {
            None => self.unknown.push(option),
            Some(Value::Null) => {}
            Some(Value::Array(elements)) if elements.is_empty() => {}
            Some(value) => self.values.push((option, value)),
        }
    }

    /// Checks the options against each other and the clauses of the statement, in the order in which
    /// BigQuery does.
    pub(crate) fn check(
        &self,
        declares_columns: bool,
        has_partition_columns: bool,
        time_zones: Option<&dyn TimeZoneOffsets>,
        catalog: &dyn Catalog,
    ) -> Result<()> {
        self.reject_if(
            !has_partition_columns && self.is_set("hive_partition_uri_prefix"),
            "hive_partition_uri_prefix needs to be used with WITH PARTITION COLUMNS.",
        )?;
        self.reject_if(self.is_missing("uris"), "required option uris missing")?;
        self.reject_if(
            self.is_set("object_metadata") && self.is_set("format"),
            "cannot explicitly specify format for object table",
        )?;
        let Some(format) = self.format() else {
            return self.reject_if(self.is_missing("format"), "required option format missing");
        };
        let maps_column_names = self.is_set("column_name_character_map");
        self.reject_if(
            maps_column_names && declares_columns,
            "column_name_character_map is not allowed when table schema is specified",
        )?;
        self.reject_if(
            self.is_negative("max_bad_records"),
            "max_bad_records may not be negative.",
        )?;
        if let Some(delimiter) = self.string("field_delimiter") {
            let character = single_character(delimiter);
            self.reject_if(
                character.is_none(),
                format_args!("Field delimiter must be a single character, found:\"{delimiter}\"."),
            )?;
            self.reject_if(
                !matches!(character, Some('\u{1}'..='\u{ff}')),
                "Field delimiter must be a Unicode code point between 1 and 255 inclusive.",
            )?;
        }
        if let Some(quote) = self.string("quote").filter(|quote| !quote.is_empty()) {
            let character = single_character(quote);
            self.reject_if(
                character.is_none(),
                "Quote char must be at most a single character.",
            )?;
            self.reject_if(
                character > Some('\u{ff}'),
                "Quote char must be a Unicode code point between 0 and 255 inclusive.",
            )?;
        }
        self.reject_if(
            self.is_negative("skip_leading_rows"),
            "skip_leading_rows may not be negative.",
        )?;
        self.reject_if(
            self.is_set("null_marker") && self.is_set("null_markers"),
            "null_marker and null_markers are mutually exclusive and should not be set together.",
        )?;
        let column_match = self.string("source_column_match").unwrap_or_default();
        self.reject_if(
            !declares_columns && column_match.eq_ignore_case("POSITION"),
            "source_column_match cannot be set to POSITION when using autodetect.",
        )?;
        self.reject_if(
            declares_columns && column_match.eq_ignore_case("NAME"),
            "source_column_match cannot be set to NAME when providing the table schema.",
        )?;
        let is_text = matches!(format, "CSV" | "JSON");
        if let Some(zone) = self.string("time_zone") {
            self.reject_if(
                time_zones.is_some_and(|zones| !is_time_zone_name(zone, zones)),
                format_args!("time_zone {zone} is not valid."),
            )?;
            self.reject_if(
                !is_text,
                format_args!("option 'time_zone' is not supported for format {format}"),
            )?;
        }
        for (option, ty) in &TIME_FORMATS {
            let format = self.string(option);
            if let Some(problem) = format.and_then(|format| catalog.unusable_format(ty, format)) {
                let message = format_args!("Invalid format for option '{option}': {problem}");
                self.reject_if(true, message)?;
            }
        }
        let sets_date_format = TIME_FORMATS.iter().any(|(option, _)| self.is_set(option));
        self.reject_if(
            !is_text && sets_date_format,
            format_args!("Option 'date_format' not supported for format {format}"),
        )?;
        for (option, formats) in FORMAT_OPTIONS {
            self.reject_if(
                !formats.contains(&format) && self.is_set(option),
                format_args!("{option} option not valid for format {format}."),
            )?;
        }
        let is_loaded = self.target != OptionTarget::ExternalTable;
        self.reject_if(
            !is_loaded && maps_column_names,
            "column_name_character_map is not allowed in CREATE EXTERNAL TABLE.",
        )?;
        self.reject_if(
            !is_loaded && format == "CLOUD_BIGTABLE" && !self.is_set("bigtable_options"),
            "format CLOUD_BIGTABLE needs a valid bigtable_option.",
        )?;
        let prefix = "hive_partition_uri_prefix";
        self.reject_if(
            has_partition_columns
                && (self.is_missing(prefix) || self.string(prefix).is_some_and(str::is_empty)),
            "hive partitioning requires valid hive_partition_uri_prefix option",
        )?;
        self.reject_if(
            is_loaded && NOT_LOADED.contains(&format),
            format_args!("Unknown storage format: {format}"),
        )
    }

    fn reject_if(&self, is_rejected: bool, message: impl fmt::Display) -> Result<()> {
        if !is_rejected {
            return Ok(());
        }
        if !self.unknown.is_empty() {
            return Err(unevaluated_option());
        }
        reject!("{message}")
    }

    /// The format that errors name, which an object table does not set.
    pub(crate) fn format(&self) -> Option<&'static str> {
        if self.is_set("object_metadata") {
            return Some(OBJECT_TABLE_FORMAT);
        }
        let written = self.string("format")?;
        let mut formats = FILE_FORMATS.split(' ');
        Some(
            match formats.find(|format| format.eq_ignore_case(written))? {
                "NEWLINE_DELIMITED_JSON" => "JSON",
                format => format,
            },
        )
    }

    /// The files that each list of `uris` names.
    pub(crate) fn uris(&self) -> Vec<&str> {
        let lists = self.values.iter().filter(|(option, _)| *option == "uris");
        let uris = lists.flat_map(|(_, list)| match list {
            Value::Array(uris) => &uris[..],
            _ => &[],
        });
        uris.filter_map(|uri| match uri {
            Value::String(uri) => Some(&**uri),
            _ => None,
        })
        .collect()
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

fn single_character(text: &str) -> Option<char> {
    let mut characters = text.chars();
    let first = characters.next();
    first.filter(|_| characters.next().is_none())
}

pub(crate) fn is_time_zone_name(written: &str, zones: &dyn TimeZoneOffsets) -> bool {
    parse_zone_offset(written) == ZoneOffsetForm::NotAnOffset
        && zones.offset_at_instant(written, 0).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_name_declared_options_and_formats() {
        for (name, formats) in FORMAT_OPTIONS {
            let declared = lookup(OptionTarget::ExternalTable, name);
            assert!(declared.is_some_and(|option| option.name == name), "{name}");
            for format in formats {
                assert!(
                    FILE_FORMATS.split(' ').any(|known| known == *format),
                    "{format}"
                );
            }
        }
    }
}
