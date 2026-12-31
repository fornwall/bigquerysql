use crate::ascii::AsciiCase as _;
use crate::bigquery::option_setting::OptionValues;

pub(crate) const SQL: &str = "SQL";
pub(crate) const JAVASCRIPT: &str = "js";
pub(crate) const PYTHON: &str = "python";
pub(crate) const REMOTE: &str = "REMOTE";
pub(crate) const UNDECLARED: &str = "UNDECLARED";

/// Whether a procedure in `language` runs on the engine its options name: BigQuery's
/// Spark procedures take Python, Java or Scala, and it rejects every other non-SQL language.
pub(crate) fn is_spark_language(language: &str) -> bool {
    ["python", "java", "scala"]
        .iter()
        .any(|engine_language| language.eq_ignore_case(engine_language))
}

/// The error for setting procedure option `name`, in any case, to `NULL`; `None` if it may be
/// `NULL`.
pub(crate) fn null_procedure_option_error(name: &str) -> Option<String> {
    let option = ["strict_mode", "runtime_version"]
        .into_iter()
        .find(|option| name.eq_ignore_case(option))?;
    Some(format!(
        "NULL is not allowed for {option}; failed to set '{name}' in procedure OPTIONS"
    ))
}

/// The Spark options a SQL procedure may not set, in the order BigQuery reports them, whatever
/// their order in the statement.
const SPARK_OPTIONS: [&str; 10] = [
    "runtime_version",
    "container_image",
    "properties",
    "main_file_uri",
    "py_file_uris",
    "jar_uris",
    "file_uris",
    "archive_uris",
    "engine",
    "main_class",
];

/// The error for the first Spark option that a SQL procedure sets.
pub(crate) fn spark_option_of_sql_procedure_error(options: &OptionValues<'_>) -> Option<String> {
    let mut spark_options = SPARK_OPTIONS.into_iter();
    let option = spark_options.find(|option| options.is_given(option))?;
    Some(format!("Invalid {option} option for language SQL"))
}

/// The error for a Spark procedure in `language`, with a non-empty definition body when
/// `has_body`. An option value that the catalog did not evaluate is taken for a valid one.
pub(crate) fn spark_procedure_error(
    language: &str,
    has_body: bool,
    options: &OptionValues<'_>,
) -> Option<String> {
    let has_main_file = options.is_given("main_file_uri");
    let has_main_class = options.is_given("main_class");
    let language = language.to_upper();
    let refused = if language == "PYTHON" {
        if has_body == has_main_file {
            Some("Exactly one of the definition body or the main file URI must exist")
        } else {
            has_main_class.then_some("Main class cannot be set")
        }
    } else if has_body {
        Some("Definition body is not supported")
    } else if options.is_given("py_file_uris") {
        Some("Py file URIs are not supported")
    } else if has_main_class == has_main_file {
        Some("Exactly one of the main class or the main file URI must exist")
    } else {
        let lacks_jar = has_main_class && !options.is_given("jar_uris");
        lacks_jar.then_some("Jar URIs must be set when main class is set")
    };
    if let Some(refused) = refused {
        return Some(format!("{refused} for language {language}."));
    }
    let version = options.string("runtime_version");
    let version_error = version.and_then(spark_version_error);
    version_error.or_else(|| {
        FILE_OPTIONS
            .iter()
            .find_map(|name| file_error(name, options))
    })
}

/// BigQuery takes any version below 3, whether Spark has a runtime of it or not.
fn spark_version_error(version: &str) -> Option<String> {
    let parts: Vec<_> = version.split('.').collect();
    let is_number = |part: &&str| !part.is_empty() && part.bytes().all(|it| it.is_ascii_digit());
    if !matches!(parts.len(), 2 | 3) || !parts.iter().all(is_number) {
        return Some(format!(
            "Invalid runtime version: {version}. Expected version format is \
             '[major].[minor].<subminor>'."
        ));
    }
    let is_supported = parts[0].parse::<u32>().is_ok_and(|major| major < 3);
    (!is_supported).then(|| format!("Unsupported runtime version: {version}."))
}

/// The options that name files of a Spark procedure, in the order BigQuery checks them.
const FILE_OPTIONS: [&str; 5] = [
    "main_file_uri",
    "py_file_uris",
    "jar_uris",
    "file_uris",
    "archive_uris",
];

fn file_error(option: &str, options: &OptionValues<'_>) -> Option<String> {
    let mut uris = options.strings(option).into_iter();
    let uri = uris.find(|uri| !names_an_object(uri))?;
    Some(format!(
        "Invalid {option}: {uri}. Expected format is 'gs://<bucket_name>/<object_name>' with \
         pattern ^gs://([a-z\\d][a-z\\d._-]{{1,222}}[a-z\\d])/(.+)$."
    ))
}

/// Whether `uri` matches the pattern in [`file_error`].
fn names_an_object(uri: &str) -> bool {
    let Some((bucket, object)) = uri
        .strip_prefix("gs://")
        .and_then(|path| path.split_once('/'))
    else {
        return false;
    };
    let is_alphanumeric = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    // What `.` does not match in a pattern of Java.
    let line_ends = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];
    (3..=224).contains(&bucket.len())
        && bucket.starts_with(is_alphanumeric)
        && bucket.ends_with(is_alphanumeric)
        && bucket
            .chars()
            .all(|c| is_alphanumeric(c) || "._-".contains(c))
        && !object.is_empty()
        && !object.contains(line_ends)
}

pub(crate) fn unsupported_language(language: &str) -> String {
    format!("Language \"{language}\" is unsupported")
}

pub(crate) fn unsupported_aggregate_language(language: &str) -> String {
    format!("CREATE AGGREGATE FUNCTION with language {language} is not supported")
}
