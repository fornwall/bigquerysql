//! The formats of the files BigQuery reads, and its rules for the options of `LOAD DATA ... FROM
//! FILES` and `CREATE EXTERNAL TABLE`.

use crate::ascii::AsciiCase as _;
use crate::bigquery::ddl_option::FILE_FORMATS;
use crate::bigquery::option_setting::OptionValues;
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::error::Result;
use crate::resolved::Value;
use crate::{Catalog, TimeZoneOffsets, Type};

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

/// The options for the files that a statement reads.
pub(crate) struct FileOptions<'o> {
    pub(crate) options: OptionValues<'o>,
    /// Whether the files are loaded into a table, not read as an external one.
    pub(crate) is_loaded: bool,
}

impl FileOptions<'_> {
    /// Checks the options against each other and the clauses of the statement, in the order in which
    /// BigQuery does.
    pub(crate) fn check(
        &self,
        declares_columns: bool,
        has_partition_columns: bool,
        time_zones: Option<&dyn TimeZoneOffsets>,
        catalog: &dyn Catalog,
    ) -> Result<()> {
        let options = &self.options;
        if !has_partition_columns && self.is_set("hive_partition_uri_prefix") {
            reject!("hive_partition_uri_prefix needs to be used with WITH PARTITION COLUMNS.");
        }
        if !options.is_given("uris") {
            reject!("required option uris missing");
        }
        if self.is_set("object_metadata") && self.is_set("format") {
            reject!("cannot explicitly specify format for object table");
        }
        let Some(format) = self.format() else {
            if !options.is_given("format") {
                reject!("required option format missing");
            }
            return Ok(());
        };
        let maps_column_names = self.is_set("column_name_character_map");
        if maps_column_names && declares_columns {
            reject!("column_name_character_map is not allowed when table schema is specified");
        }
        if self.is_negative("max_bad_records") {
            reject!("max_bad_records may not be negative.");
        }
        if let Some(delimiter) = options.string("field_delimiter") {
            match single_character(delimiter) {
                None => {
                    reject!("Field delimiter must be a single character, found:\"{delimiter}\".")
                }
                Some('\u{1}'..='\u{ff}') => {}
                Some(_) => reject!(
                    "Field delimiter must be a Unicode code point between 1 and 255 inclusive."
                ),
            }
        }
        if let Some(quote) = options.string("quote").filter(|quote| !quote.is_empty()) {
            match single_character(quote) {
                None => reject!("Quote char must be at most a single character."),
                Some(..='\u{ff}') => {}
                Some(_) => {
                    reject!("Quote char must be a Unicode code point between 0 and 255 inclusive.")
                }
            }
        }
        if self.is_negative("skip_leading_rows") {
            reject!("skip_leading_rows may not be negative.");
        }
        if self.is_set("null_marker") && self.is_set("null_markers") {
            reject!(
                "null_marker and null_markers are mutually exclusive and should not be set \
                 together."
            );
        }
        let column_match = options.string("source_column_match").unwrap_or_default();
        if !declares_columns && column_match.eq_ignore_case("POSITION") {
            reject!("source_column_match cannot be set to POSITION when using autodetect.");
        }
        if declares_columns && column_match.eq_ignore_case("NAME") {
            reject!("source_column_match cannot be set to NAME when providing the table schema.");
        }
        let is_text = matches!(format, "CSV" | "JSON");
        if let Some(zone) = options.string("time_zone") {
            if time_zones.is_some_and(|zones| !is_time_zone_name(zone, zones)) {
                reject!("time_zone {zone} is not valid.");
            }
            if !is_text {
                reject!("option 'time_zone' is not supported for format {format}");
            }
        }
        for (option, ty) in &TIME_FORMATS {
            if let Some(format) = options.string(option)
                && let Some(problem) = catalog.unusable_format(ty, format)
            {
                reject!("Invalid format for option '{option}': {problem}");
            }
        }
        if !is_text && TIME_FORMATS.iter().any(|(option, _)| self.is_set(option)) {
            reject!("Option 'date_format' not supported for format {format}");
        }
        for (option, formats) in FORMAT_OPTIONS {
            if !formats.contains(&format) && self.is_set(option) {
                reject!("{option} option not valid for format {format}.");
            }
        }
        if !self.is_loaded && maps_column_names {
            reject!("column_name_character_map is not allowed in CREATE EXTERNAL TABLE.");
        }
        if !self.is_loaded && format == "CLOUD_BIGTABLE" && !self.is_set("bigtable_options") {
            reject!("format CLOUD_BIGTABLE needs a valid bigtable_option.");
        }
        let prefix = "hive_partition_uri_prefix";
        if has_partition_columns
            && (!options.is_given(prefix) || options.string(prefix) == Some(""))
        {
            reject!("hive partitioning requires valid hive_partition_uri_prefix option");
        }
        if self.is_loaded && NOT_LOADED.contains(&format) {
            reject!("Unknown storage format: {format}");
        }
        Ok(())
    }

    /// The format that errors name, which an object table does not set.
    pub(crate) fn format(&self) -> Option<&'static str> {
        if self.is_set("object_metadata") {
            return Some(OBJECT_TABLE_FORMAT);
        }
        let written = self.options.string("format")?;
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
        self.options.strings("uris")
    }

    /// Whether the option has a value that is known.
    fn is_set(&self, name: &str) -> bool {
        self.options.value(name).is_some()
    }

    fn is_negative(&self, name: &str) -> bool {
        matches!(self.options.value(name), Some(Value::Int64(..0)))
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
    use crate::bigquery::ddl_option::{OptionTarget, lookup};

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
