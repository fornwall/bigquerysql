#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Movement {
    ExportData,
    ExportModel,
    ExportMetadata,
    LoadData,
}

pub(crate) const EXPORT_DATA_URI: &str = "uri";
pub(crate) const EXPORT_DATA_FORMAT: &str = "format";
pub(crate) const EXPORT_DATA_OPTION_LIST: &str = "EXPORT DATA OPTIONS";
pub(crate) const LOAD_DATA_URIS: &str = "uris";

pub(crate) const LOAD_DATA_URIS_ARE_MISSING: &str = "required option uris missing";

pub(crate) const EXPORT_METADATA_READS_ICEBERG_ONLY: &str =
    "EXPORT TABLE METADATA only supports BigQuery tables for Apache Iceberg";

pub(crate) const LOAD_DATA_TEMP_TABLE_NEEDS_A_SESSION: &str =
    "Use of LOAD DATA statement with TEMP TABLE requires a script or session";

pub(crate) const LOAD_DATA_CREATES_NO_ICEBERG_TABLE: &str =
    "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported.";

const LOAD_DATA_ICEBERG_TABLE_OPTIONS: [&str; 3] = ["file_format", "storage_uri", "table_format"];

pub(crate) fn names_an_iceberg_table_option(written: &str) -> bool {
    LOAD_DATA_ICEBERG_TABLE_OPTIONS
        .iter()
        .any(|name| written.eq_ignore_ascii_case(name))
}

impl Movement {
    #[cfg(test)]
    pub(crate) const ALL: &'static [Movement] = &[
        Movement::ExportData,
        Movement::ExportModel,
        Movement::ExportMetadata,
        Movement::LoadData,
    ];

    pub(crate) const fn written(self) -> &'static str {
        match self {
            Movement::ExportData => "EXPORT DATA",
            Movement::ExportModel => "EXPORT MODEL",
            Movement::ExportMetadata => "EXPORT TABLE METADATA",
            Movement::LoadData => "LOAD DATA",
        }
    }

    pub(crate) const fn connection_refusal(self) -> Option<&'static str> {
        match self {
            Movement::ExportData => {
                Some("EXPORT DATA doesn't support using a Connection for the current storage")
            }
            Movement::ExportModel => {
                Some("EXPORT MODEL statement does not support WITH CONNECTION clause.")
            }
            Movement::ExportMetadata => {
                Some("EXPORT METADATA statement does not support WITH CONNECTION clause.")
            }
            Movement::LoadData => None,
        }
    }
}

pub(crate) fn missing_export_data_option(name: &str) -> String {
    format!("Option '{name}' is missing or empty.")
}

pub(crate) fn repeated_export_data_option(name: &str) -> String {
    crate::product::option_setting::specified_more_than_once(name, EXPORT_DATA_OPTION_LIST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::ddl_option::{OptionSite, lookup};

    #[test]
    fn load_data_is_the_one_movement_that_resolves_a_connection() {
        for &movement in Movement::ALL {
            assert_eq!(
                movement.connection_refusal().is_none(),
                movement == Movement::LoadData,
                "{} disagrees about whether WITH CONNECTION is refused",
                movement.written()
            );
        }
    }

    #[test]
    fn the_metadata_refusal_names_export_metadata_and_not_the_written_statement() {
        assert_eq!(Movement::ExportMetadata.written(), "EXPORT TABLE METADATA");
        assert_eq!(
            Movement::ExportMetadata.connection_refusal(),
            Some("EXPORT METADATA statement does not support WITH CONNECTION clause.")
        );
        assert_eq!(
            EXPORT_METADATA_READS_ICEBERG_ONLY,
            "EXPORT TABLE METADATA only supports BigQuery tables for Apache Iceberg"
        );
    }

    #[test]
    fn the_three_iceberg_table_options_load_data_refuses_are_still_names_its_list_admits() {
        for name in LOAD_DATA_ICEBERG_TABLE_OPTIONS {
            assert!(
                names_an_iceberg_table_option(name),
                "{name} is one of the three names the LOAD DATA table list refuses"
            );
            assert!(
                names_an_iceberg_table_option(&name.to_ascii_uppercase()),
                "{name} is refused however it is spelled"
            );
            assert!(
                lookup(OptionSite::LoadDataTable, name).is_some(),
                "{name} stays a declared LOAD DATA table option so a type mismatch keeps its \
                 own sentence"
            );
        }
        assert!(!names_an_iceberg_table_option("description"));
        assert!(!names_an_iceberg_table_option("max_staleness"));
        assert_eq!(
            LOAD_DATA_CREATES_NO_ICEBERG_TABLE,
            "Creating BigQuery tables for Apache Iceberg in LOAD DATA is not supported."
        );
    }

    #[test]
    fn the_two_export_data_presence_sentences_quote_the_option_name() {
        assert_eq!(
            missing_export_data_option(EXPORT_DATA_URI),
            "Option 'uri' is missing or empty."
        );
        assert_eq!(
            missing_export_data_option(EXPORT_DATA_FORMAT),
            "Option 'format' is missing or empty."
        );
        assert_eq!(
            repeated_export_data_option(EXPORT_DATA_URI),
            "'uri' is specified more than once in EXPORT DATA OPTIONS"
        );
        assert_eq!(
            repeated_export_data_option("URI"),
            "'uri' is specified more than once in EXPORT DATA OPTIONS",
            "dry run 2026-09-17: `EXPORT DATA OPTIONS(uri = ..., URI = ..., format = 'CSV') AS \
             SELECT 1 AS a` and the same pair in the other order both answer `'uri' is \
             specified more than once in EXPORT DATA OPTIONS`, so the name is folded rather \
             than echoed as written"
        );
        assert_eq!(LOAD_DATA_URIS, "uris");
        assert_eq!(LOAD_DATA_URIS_ARE_MISSING, "required option uris missing");
    }
}
