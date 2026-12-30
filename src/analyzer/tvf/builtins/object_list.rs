//! The arguments of `OBJ.LIST`: the path of files, and a connection to read them with.

use super::Call;
use crate::error::Result;
use crate::resolved::Value;

pub(super) fn check(call: Call<'_>) -> Result<()> {
    if (0..call.arguments.len()).any(|index| call.literal(index) == Some(&Value::Null)) {
        reject!("Invalid TVF input argument, expecting a literal string but got STRING.");
    }
    let string = |index| match call.literal(index) {
        Some(Value::String(value)) => Some(&**value),
        _ => None,
    };
    if let Some(connection) = string(1) {
        check_connection(connection)?;
    }
    string(0).map_or(Ok(()), check_path)
}

fn check_connection(id: &str) -> Result<()> {
    if id.chars().all(|c| c == '.') {
        reject!("Connection name cannot be empty");
    }
    let is_supported = if id.contains('/') {
        let parts: Vec<_> = id.split('/').collect();
        matches!(parts[..], ["projects", project, "locations", location, "connections", name]
            if ![project, location, name].contains(&""))
    } else {
        // `p..c` is taken for `p.c`.
        !id.starts_with('.') && !id.ends_with('.') && matches!(id.split('.').count(), 2 | 3)
    };
    if !is_supported {
        reject!(
            "Connection id {id} is not in the expected format. Supported formats are \
             projects/{{project}}/locations/{{location}}/connections/{{connection}} or \
             {{project}}.{{location}}.{{connection}} or {{location}}.{{connection}}"
        );
    }
    Ok(())
}

fn check_path(path: &str) -> Result<()> {
    let Some(rest) = path.strip_prefix("gs://") else {
        reject!(
            "Invalid GCS path: {path}. Expected a path starting with 'gs://' (e.g., \
             'gs://bucket/path/*')."
        );
    };
    let (bucket, object) = match rest.split_once('/') {
        Some((bucket, object)) => (bucket, Some(object)),
        None => (rest, None),
    };
    let is_alphanumeric = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    if bucket.len() < 3
        || !bucket.starts_with(is_alphanumeric)
        || !bucket.ends_with(is_alphanumeric)
        || !bucket
            .chars()
            .all(|c| is_alphanumeric(c) || "-_.".contains(c))
    {
        reject!(
            "Invalid GCS path: {path}. Bucket names must contain only lowercase letters, numbers, \
             dashes, underscores, and dots (e.g., 'gs://bucket/path/*')."
        );
    }
    let Some(object) = object else {
        reject!(
            "Invalid GCS path: {path}. Bucket paths must end with '/*' (trailing slash and \
             wildcard). Did you mean '{path}/*'?"
        );
    };
    if object.matches('*').count() > 1 || object.starts_with('/') || object.contains("//") {
        reject!(
            "Invalid GCS path: {path}. Object paths cannot contain multiple wildcards '*', leading \
             slashes, or consecutive slashes (e.g., 'gs://bucket/path/*')."
        );
    }
    if let Some(folder) = path.strip_suffix('/') {
        let star = if folder.ends_with('*') { "" } else { "/*" };
        reject!(
            "Invalid GCS path: {path}. GCS paths cannot end with a slash '/'. Did you mean \
             '{folder}{star}'?"
        );
    }
    Ok(())
}
