use crate::ascii::EqIgnoreCase as _;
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
        .any(|name| written.eq_ignore_case(name))
}

impl Movement {
    pub(crate) const fn written(self) -> &'static str {
        match self {
            Movement::ExportData => "EXPORT DATA",
            Movement::ExportModel => "EXPORT MODEL",
            Movement::ExportMetadata => "EXPORT TABLE METADATA",
            Movement::LoadData => "LOAD DATA",
        }
    }

    pub(crate) const fn connection_rejection(self) -> Option<&'static str> {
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
    crate::bigquery::option_setting::specified_more_than_once(name, EXPORT_DATA_OPTION_LIST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bigquery::ddl_option::{OptionTarget, lookup};

    #[test]
    fn the_iceberg_table_options_are_declared_load_data_options_matched_without_case() {
        for name in LOAD_DATA_ICEBERG_TABLE_OPTIONS {
            assert!(names_an_iceberg_table_option(&name.to_ascii_uppercase()));
            assert!(
                lookup(OptionTarget::LoadDataTable, name).is_some(),
                "{name} keeps its own type-mismatch sentence"
            );
        }
        assert!(!names_an_iceberg_table_option("description"));
    }
}
