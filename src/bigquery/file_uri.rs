//! The URIs of the files that `LOAD DATA` and `CREATE EXTERNAL TABLE` read.

use crate::ascii::AsciiCase as _;
use crate::bigquery::file_options::OBJECT_TABLE_FORMAT;

/// What a well-formed URI names.
#[derive(Clone, Copy, PartialEq)]
enum FileUri<'a> {
    /// A bucket of Cloud Storage, or an object in one.
    CloudStorage { object: Option<&'a str> },
    /// A file of Google Drive or a spreadsheet of Google Sheets.
    Drive,
    /// An object of Amazon S3 or a container of Azure Blob Storage.
    OtherCloud,
}

impl<'a> FileUri<'a> {
    fn parse(uri: &'a str) -> Option<Self> {
        if uri.contains('\n') {
            return None;
        }
        if let Some(path) = after(uri, "gs://") {
            let (bucket, object) = match path.split_once('/') {
                Some((bucket, object)) => (bucket, Some(object).filter(|it| !it.is_empty())),
                None => (path, None),
            };
            return is_bucket(bucket).then_some(FileUri::CloudStorage { object });
        }
        if let Some(path) = after(uri, "https://storage.googleapis.com/") {
            let (bucket, object) = path.split_once('/')?;
            let is_object = is_bucket(bucket) && !object.is_empty();
            let object = Some(object);
            return is_object.then_some(FileUri::CloudStorage { object });
        }
        let drive = [
            "https://drive.google.com/open?id=",
            "https://docs.google.com/spreadsheets/d/",
        ];
        if let Some(file) = drive.into_iter().find_map(|prefix| after(uri, prefix)) {
            return (!file.is_empty()).then_some(FileUri::Drive);
        }
        let is_named = if let Some(path) = uri.strip_prefix(S3) {
            let (bucket, key) = path.split_once('/')?;
            is_name(bucket, b".-") && !key.is_empty() && !has_wildcards(key)
        } else {
            let (host, path) = uri.strip_prefix(AZURE)?.split_once('/')?;
            let account = host.strip_suffix(".blob.core.windows.net")?;
            let container = path.split('/').next()?;
            is_name(account, b"-") && is_name(container, b"-")
        };
        is_named.then_some(FileUri::OtherCloud)
    }
}

const S3: &str = "s3://";
const AZURE: &str = "azure://";

/// What follows `prefix`, a scheme and a host in any case, in `uri`.
fn after<'a>(uri: &'a str, prefix: &str) -> Option<&'a str> {
    let start = uri.get(..prefix.len())?;
    start.eq_ignore_case(prefix).then(|| &uri[prefix.len()..])
}

/// Whether BigQuery reads `name` as a bucket of Cloud Storage, which allows more than the names
/// that Cloud Storage creates one with.
fn is_bucket(name: &str) -> bool {
    name.len() >= 3 && is_name(&name.to_ascii_lowercase(), b"._-")
}

/// Whether `name` consists of lower-case letters and digits, and of `inner` between them.
fn is_name(name: &str, inner: &[u8]) -> bool {
    let is_end = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let name = name.as_bytes();
    name.first().is_some_and(is_end)
        && name.last().is_some_and(is_end)
        && name.iter().all(|byte| is_end(byte) || inner.contains(byte))
}

/// Whether `path` has more wildcards than the one that a URI may have.
fn has_wildcards(path: &str) -> bool {
    path.matches('*').count() > 1
}

/// The object of Cloud Storage that `uri` names.
fn object(uri: &str) -> Option<&str> {
    match FileUri::parse(uri)? {
        FileUri::CloudStorage { object } => object,
        FileUri::Drive | FileUri::OtherCloud => None,
    }
}

/// The error of a URI that BigQuery only reads through a connection.
fn without_connection(uri: &str) -> Option<String> {
    let (service, files) = if uri.starts_with(S3) {
        ("AWS S3", "S3")
    } else if uri.starts_with(AZURE) {
        ("Azure", "Azure")
    } else {
        return None;
    };
    Some(format!(
        "Cannot load {service} files without connection. Please load {files} files using WITH \
         CONNECTION clause."
    ))
}

/// Why `LOAD DATA` refuses `uri` before it reads the other options.
pub(crate) fn load_data_path_error(uri: &str) -> Option<String> {
    let is_path = FileUri::parse(uri).is_some();
    (!is_path).then(|| format!("Invalid path: {uri}"))
}

/// Why `LOAD DATA` cannot read the files at `uris`, whose paths are valid, once the other options
/// are.
///
/// BigQuery says for CSV and JSON files that it cannot parse a table which it makes up a name for,
/// and gives this error as the reason.
pub(crate) fn load_data_error(uris: &[&str], has_connection: bool) -> Option<String> {
    if has_connection {
        return None;
    }
    let mut errors = uris.iter().filter_map(|uri| without_connection(uri));
    errors.next().or_else(|| {
        let is_loaded = |uri: &&str| uri.starts_with("gs://") && object(uri).is_some();
        (!uris.iter().all(is_loaded)).then(|| "Invalid uri in load data options.".to_owned())
    })
}

/// Why no external table in `format` can be defined over the files at `uris`.
pub(crate) fn external_table_error(
    uris: &[&str],
    format: &str,
    has_connection: bool,
) -> Option<String> {
    let mut errors = uris.iter().filter_map(|uri| without_connection(uri));
    if let Some(error) = errors.next() {
        return (!has_connection).then_some(error);
    }
    if let Some(uri) = (uris.iter()).find(|uri| object(uri).is_some_and(has_wildcards)) {
        return Some(format!(
            "Using multiple asterisks in Google Cloud Storage source URI is not supported: {uri}"
        ));
    }
    let is_drive = |uri: &str| FileUri::parse(uri) == Some(FileUri::Drive);
    let is_object = |uri: &str| object(uri).is_some();
    let first_other = |is_read: &dyn Fn(&str) -> bool| uris.iter().find(|uri| !is_read(uri));
    let (refused, reason) = match format {
        // Its URIs name tables of Bigtable.
        "CLOUD_BIGTABLE" => return None,
        "GOOGLE_SHEETS" => (
            first_other(&is_drive),
            "Google Sheets format is only allowed for Google Drive URIs",
        ),
        "DATASTORE_BACKUP" | OBJECT_TABLE_FORMAT => (
            first_other(&is_object),
            "Source URI must be a Google Cloud Storage location",
        ),
        "DELTA_LAKE" => (
            first_other(&is_object),
            "Invalid Delta Lake parent directory",
        ),
        "ICEBERG" => (first_other(&is_object), "Invalid source URI"),
        _ => (
            first_other(&|uri| is_object(uri) || is_drive(uri)),
            "Invalid source URI",
        ),
    };
    refused.map(|uri| format!("{reason}: {uri}"))
}
