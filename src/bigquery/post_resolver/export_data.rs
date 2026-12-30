use super::option_values::OptionValueChecker;
use super::*;
use crate::bigquery::export_service::{format_of_service, service_expected};

/// Checks each value in the order of the SQL, then what the format and the URI allow together.
pub(super) fn formats_and_uris(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let S::ExportData(export) = stmt else {
        return Ok(());
    };
    let mut format = None;
    let mut compression = None;
    let mut uri = None;
    let mut given = Vec::new();
    let target = OptionTarget::ExportData;
    values.check_options(&export.option_list, &target.into(), &mut |name, value| {
        let Some(value) = value.filter(|value| **value != r::Value::Null) else {
            return Ok(());
        };
        given.push(name.to_owned());
        match (name, value.as_ref()) {
            ("format", r::Value::String(text)) => format = Some(text.to_ascii_lowercase()),
            ("compression", r::Value::String(text)) if !text.eq_ignore_case("none") => {
                compression = Some(text.to_ascii_lowercase());
            }
            ("uri", _) => uri = Some(value),
            _ => {}
        }
        Ok(())
    })?;
    if values.skipped_a_value {
        return Ok(());
    }
    let Some(format) = format else {
        reject!("Option 'format' is missing or empty.");
    };
    let Some(r::Value::String(uri)) = uri.as_deref() else {
        return Ok(());
    };
    let given = |option: &str| given.iter().any(|name| name == option);
    let service = format_of_service(uri);
    if service.is_some_and(|service| service != format) {
        reject!("Invalid value for option 'uri'. uri must start with a valid prefix.");
    }
    let options_of_services = [
        ("bigtable_options", "cloud_bigtable"),
        ("truncate", "cloud_bigtable"),
        ("auto_create_column_families", "cloud_bigtable"),
        ("spanner_options", "cloud_spanner"),
        ("alloydb_options", "alloydb"),
    ];
    // BigQuery finds another problem before it reads the options of services other than Bigtable.
    let checked = match &*format {
        "cloud_bigtable" | "cloud_pubsub" | "cloud_spanner" => 3,
        _ => options_of_services.len(),
    };
    for (option, only_format) in options_of_services.into_iter().take(checked) {
        if given(option) && format != only_format {
            reject!("Option '{option}' is only supported for '{only_format}' format'");
        }
    }
    if format == "alloydb" && given("overwrite") {
        reject!("Option 'overwrite' is not supported for 'alloydb' format");
    }
    if service.is_none() {
        reject_if(service_expected(&format, uri))?;
    }
    let codecs: &[&str] = match &*format {
        "avro" => &["deflate", "snappy"],
        "csv" | "json" => &["gzip"],
        "parquet" => &["gzip", "snappy", "zstd"],
        _ => return Ok(()),
    };
    let Some((scheme, path)) = uri.split_once("://") else {
        return Ok(());
    };
    if !scheme.eq_ignore_case("gs") {
        return Ok(());
    }
    match path.split_once('*') {
        None => {
            reject!("Invalid uri specification. Option 'uri' value must be a wild card URI.");
        }
        Some((_, rest)) if rest.contains(['*', '/']) => {
            reject!("Invalid syntax. A valid absolute path name must be provided.");
        }
        Some(_) => {}
    }
    if let Some(codec) = compression
        && !codecs.contains(&&*codec)
    {
        reject!(
            "option 'compression' has unsupported value: '{codec}' for 'format' option: '{format}'"
        );
    }
    for (option, only_format, noun) in [
        ("field_delimiter", "csv", "Delimiter"),
        ("header", "csv", "Header flag"),
        (
            "use_avro_logical_types",
            "avro",
            "use_avro_logical_types flag",
        ),
    ] {
        if given(option) && format != only_format {
            reject!("{noun} cannot be specified for format '{format}'.");
        }
    }
    Ok(())
}
