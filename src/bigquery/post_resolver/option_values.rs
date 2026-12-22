use std::borrow::Cow;

use super::*;
use crate::bigquery::ddl_option::{OptionTarget, lookup};
use crate::bigquery::option_setting::{
    OptionEvaluator, PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE, failed_to_evaluate, failed_to_set,
    first_non_constant_part, invalid_option_value, options_for_field, specified_more_than_once,
};
use crate::catalog::DdlOptionEvaluation;
use crate::error::{AnalysisKind, ErrorKind};

pub(super) struct OptionValueChecker<'c> {
    request_catalog: Option<&'c dyn crate::Catalog>,
    skipped_a_value: bool,
}

impl<'c> OptionValueChecker<'c> {
    pub(super) fn new(request_catalog: Option<&'c dyn crate::Catalog>) -> Self {
        OptionValueChecker {
            request_catalog,
            skipped_a_value: false,
        }
    }

    /// `outcome`, or that analysis cannot tell the error once it has skipped a value, which
    /// BigQuery may report first.
    pub(super) fn unsupported_after_a_skipped_value<T>(&self, outcome: Result<T>) -> Result<T> {
        match outcome {
            Err(error)
                if self.skipped_a_value
                    && error.kind() != ErrorKind::Unsupported
                    && error.analysis_kind() != Some(AnalysisKind::CatalogFailure) =>
            {
                Err(Error::unsupported(
                    "a rejection that depends on an option value computed by an expression the \
                     catalog did not evaluate",
                ))
            }
            outcome => outcome,
        }
    }

    pub(super) fn value<'v>(
        &mut self,
        option: &'v r::ResolvedOption,
        list: &OptionsClause<'_>,
    ) -> Result<Option<Cow<'v, r::Value>>> {
        if let Some(value) = literal_of(&option.value) {
            return Ok(Some(Cow::Borrowed(value)));
        }
        let evaluation = match self.request_catalog {
            Some(catalog) => crate::catalog::evaluated_ddl_option(catalog, &option.value)?,
            None => DdlOptionEvaluation::NotEvaluated,
        };
        match evaluation {
            DdlOptionEvaluation::Evaluated(value) => Ok(Some(Cow::Owned(value))),
            DdlOptionEvaluation::EvaluationError(error) => match list.error_suffix(&option.name) {
                Some(suffix) => reject(format!("{error}; {suffix}")),
                None => Ok(None),
            },
            DdlOptionEvaluation::NotEvaluated => {
                self.skipped_a_value = true;
                Ok(None)
            }
        }
    }
}

pub(super) fn rounding_mode_value(
    value: &r::Value,
    option: &str,
    list: &OptionsClause<'_>,
) -> Result<()> {
    match value {
        r::Value::Null => Ok(()),
        r::Value::String(written) => match crate::column_schema::RoundingMode::from_name(written) {
            Some(_) => Ok(()),
            None => reject(invalid_option_value(written, option, &list.name)),
        },
        _ => Err(incompatible_value()),
    }
}

fn positive_partition_expiration(days: &r::Value) -> Result<()> {
    match days {
        r::Value::Null => Ok(()),
        r::Value::Float64(days) if *days > 0.0 => Ok(()),
        r::Value::Float64(_) => reject(PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE),
        _ => Err(incompatible_value()),
    }
}

pub(super) fn incompatible_value() -> Error {
    Error::catalog_failure(
        None,
        "The DDL option evaluator returned a value with an incompatible type",
    )
}

pub(super) fn connection_and_schema_option_values(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateConnection(create) => {
            constant_options(&create.option_list, OptionTarget::Connection)
        }
        r::Statement::CreateExternalSchema(create) => {
            constant_options(&create.option_list, OptionTarget::ExternalSchema)
        }
        r::Statement::Undrop(undrop) => {
            constant_options(&undrop.option_list, OptionTarget::UndropSchema)
        }
        _ => Ok(()),
    }
}

pub(super) fn table_option_values(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let Some(Created {
        table: Some(table),
        partition_by_list,
        ..
    }) = Created::of(stmt)
    else {
        return Ok(());
    };
    let list = OptionsClause::from(match stmt {
        r::Statement::LoadData(_) => OptionTarget::LoadDataTable,
        _ => OptionTarget::Table,
    });
    let expiration_days = table_options(&table.option_list, &list, values)?;
    match expiration_days {
        Some(days) if !partition_by_list.is_empty() => {
            if days != r::Value::Null
                && partition_by::partitions_by_integer_range(partition_by_list)
            {
                return reject(
                    "partition_expiration_days in table OPTIONS is only supported for time \
                     partitioned tables.",
                );
            }
            positive_partition_expiration(&days)
        }
        Some(_) | None => Ok(()),
    }
}

/// Checks the options of a table, and returns the value of `partition_expiration_days`.
fn table_options(
    options: &[r::ResolvedOption],
    list: &OptionsClause<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<r::Value>> {
    let mut expiration_days = None;
    check_options(options, list, |option| {
        let Some(value) = values.value(option, list)? else {
            return Ok(());
        };
        match crate::ascii::lower(&option.name).as_str() {
            "rounding_mode" | "default_rounding_mode" => {
                rounding_mode_value(&value, &option.name, list)?;
            }
            "partition_expiration_days" => expiration_days = Some(value.into_owned()),
            _ => {}
        }
        Ok(())
    })?;
    Ok(expiration_days)
}

pub(super) fn view_option_values(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateView(view) = stmt else {
        return Ok(());
    };
    let options = &view.base.option_list;
    // `unsupported_view_options` reports these
    if has_option(options, "use_longest_match") {
        return Ok(());
    }
    let is_repeated = |index: &usize| has_option(&options[..*index], &options[*index].name);
    let checked = (0..options.len())
        .find(is_repeated)
        .unwrap_or(options.len());
    constant_options(&options[..checked], OptionTarget::View)
}

/// The option values of the statements no other rule here covers.
pub(super) fn other_option_values(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    match stmt {
        r::Statement::CreateExternalTable(create) => {
            let list = OptionTarget::ExternalTable.into();
            check_options(&create.base.option_list, &list, |option| {
                if super::external_table::is_checked_option(&option.name)
                    && let Some(value) = values.value(option, &list)?
                {
                    super::external_table::option_value(&option.name, &value)?;
                }
                Ok(())
            })?;
        }
        r::Statement::CreateSchema(schema) => {
            check_options(
                &schema.option_list,
                &OptionTarget::Schema.into(),
                schema_options::option_value,
            )?;
            schema_options::unsupported_create_schema_option(&schema.option_list)?;
        }
        r::Statement::CreateFunction(function) => check_options(
            &function.option_list,
            &OptionsClause {
                language: &function.language,
                ..OptionTarget::Function.into()
            },
            |option| routine_options::scalar_option_value(&function.language, option),
        )?,
        r::Statement::CreateTableFunction(function) => {
            constant_options(&function.option_list, OptionTarget::TableFunction)?;
        }
        r::Statement::AlterTableSetOptions(alter) => {
            altered_options(
                &alter.option_list,
                OptionTarget::AlterTableSetOptions,
                values,
            )?;
        }
        r::Statement::AlterObject(alter) => altered_option_values(alter, values)?,
        _ => {}
    }
    Ok(())
}

/// The codecs, besides `NONE`, of each file format that `EXPORT DATA` writes.
const EXPORTED_FILES: [(&str, &[&str]); 4] = [
    ("avro", &["deflate", "snappy"]),
    ("csv", &["gzip"]),
    ("json", &["gzip"]),
    ("parquet", &["gzip", "snappy", "zstd"]),
];

/// The formats of `EXPORT DATA` for the services that store rows.
const EXPORTED_ROWS: [&str; 4] = ["alloydb", "cloud_bigtable", "cloud_pubsub", "cloud_spanner"];

/// The options of `EXPORT DATA` that only one format has, and what the error calls them.
const OPTIONS_OF_ONE_FORMAT: [(&str, &str, &str); 3] = [
    ("field_delimiter", "csv", "Delimiter"),
    ("header", "csv", "Header flag"),
    (
        "use_avro_logical_types",
        "avro",
        "use_avro_logical_types flag",
    ),
];

pub(super) fn export_data_option_values(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let r::Statement::ExportData(export) = stmt else {
        return Ok(());
    };
    let list = OptionsClause::from(OptionTarget::ExportData);
    let mut given = Vec::new();
    check_options(&export.option_list, &list, |option| {
        let Some(value) = values.value(option, &list)? else {
            return Ok(());
        };
        let name = option.name.to_ascii_lowercase();
        let text = match &*value {
            r::Value::Null => return Ok(()),
            r::Value::String(text) => text.to_ascii_lowercase(),
            _ => String::new(),
        };
        let is_known = match name.as_str() {
            "format" => {
                EXPORTED_FILES.iter().any(|(format, _)| *format == text)
                    || EXPORTED_ROWS.contains(&&*text)
            }
            "compression" => {
                text == "none"
                    || EXPORTED_FILES
                        .iter()
                        .any(|(_, codecs)| codecs.contains(&&*text))
            }
            _ => true,
        };
        if let (false, r::Value::String(written)) = (is_known, &*value) {
            return reject(invalid_option_value(written, &name, &list.name));
        }
        given.push((name, text));
        Ok(())
    })?;
    if values.skipped_a_value {
        return Ok(());
    }
    let given =
        |name: &str| (given.iter()).find_map(|(other, text)| (other == name).then_some(text));
    let Some(format) = given("format") else {
        return reject("Option 'format' is missing or empty.");
    };
    let (Some((_, codecs)), Some(path)) = (
        EXPORTED_FILES.iter().find(|(file, _)| file == format),
        given("uri").and_then(|uri| uri.strip_prefix("gs://")),
    ) else {
        return Ok(());
    };
    match path.split_once('*') {
        None => {
            return reject(
                "Invalid uri specification. Option 'uri' value must be a wild card URI.",
            );
        }
        Some((_, rest)) if rest.contains(['*', '/']) => {
            return reject("Invalid syntax. A valid absolute path name must be provided.");
        }
        Some(_) => {}
    }
    if let Some(codec) = given("compression")
        && codec != "none"
        && !codecs.contains(&&**codec)
    {
        return reject(format!(
            "option 'compression' has unsupported value: '{codec}' for 'format' option: '{format}'"
        ));
    }
    for (option, only_format, noun) in OPTIONS_OF_ONE_FORMAT {
        if format != only_format && given(option).is_some() {
            return reject(format!("{noun} cannot be specified for format '{format}'."));
        }
    }
    Ok(())
}

pub(super) fn materialized_view_option_values(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateMaterializedView(view) = stmt else {
        return Ok(());
    };
    constant_options(&view.base.option_list, OptionTarget::MaterializedView)?;
    replication_interval_seconds(view)
}

fn replication_interval_seconds(view: &r::CreateMaterializedViewStmt) -> Result<()> {
    let Some(option) = named_option(&view.base.option_list, "replication_interval_seconds") else {
        return Ok(());
    };
    match (&view.replica_source, literal_of(&option.value)) {
        (None, Some(r::Value::Int64(_))) => reject(
            "replication_interval_seconds option is not supported for CREATE MATERIALIZED VIEW",
        ),
        (Some(_), _) => Err(Error::unsupported(
            "replication_interval_seconds on CREATE MATERIALIZED VIEW AS REPLICA OF, which \
             BigQuery rejects with an internal error",
        )),
        (None, _) => Err(Error::unsupported(
            "a replication_interval_seconds value other than an INT64 literal, whose BigQuery \
             error is not known",
        )),
    }
}

pub(super) fn snapshot_table_option_values(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateSnapshotTable(snapshot) = stmt else {
        return Ok(());
    };
    constant_options(&snapshot.option_list, OptionTarget::SnapshotTable)
}

/// An `OPTIONS` list as the errors about its options describe it.
pub(super) struct OptionsClause<'a> {
    pub(super) target: OptionTarget,
    name: Cow<'a, str>,
    /// The language of the function that sets the options.
    language: &'a str,
}

impl From<OptionTarget> for OptionsClause<'_> {
    fn from(target: OptionTarget) -> Self {
        OptionsClause {
            target,
            name: Cow::Borrowed(target.list_name()),
            language: "",
        }
    }
}

impl OptionsClause<'_> {
    /// The options of the column or field at `path`.
    pub(super) fn of_field(target: OptionTarget, path: &str) -> Self {
        OptionsClause {
            name: Cow::Owned(options_for_field(path)),
            ..target.into()
        }
    }

    /// Whether BigQuery rejects the option `name`, in lower case, which it declares for the list.
    fn is_unsupported(&self, name: &str) -> bool {
        match self.target {
            // The resolver allows a column the option names of its table or view.
            OptionTarget::ExternalTableColumn | OptionTarget::ViewColumn => name != "description",
            OptionTarget::Column | OptionTarget::LoadDataColumn => !matches!(
                name,
                "asynchronous"
                    | "data_governance_tags"
                    | "data_policies"
                    | "description"
                    | "rounding_mode"
            ),
            OptionTarget::Table
            | OptionTarget::AlterTableSetOptions
            | OptionTarget::LoadDataTable => {
                matches!(name, "asynchronous" | "use_longest_match")
                    || lookup(OptionTarget::Table, name).is_none()
            }
            _ => name == "use_longest_match",
        }
    }

    /// How an error about the value of `option` ends, or `None` if BigQuery does not read it.
    fn error_suffix(&self, option: &str) -> Option<String> {
        if self.target == OptionTarget::Function && option.eq_ignore_case("library") {
            if self.language.eq_ignore_case("js") {
                return Some(failed_to_set(option));
            }
            if !self.language.eq_ignore_case("SQL") {
                return None;
            }
        }
        Some(match lookup(self.target, option) {
            // `EXPORT DATA` set its `uri` before analysis, and evaluates it again here.
            Some(declared) if declared.fails_to_set && self.target != OptionTarget::ExportData => {
                failed_to_set(option)
            }
            _ => failed_to_evaluate(option, &self.name),
        })
    }

    fn constant_value(&self, option: &r::ResolvedOption) -> Result<()> {
        if let Some(part) = first_non_constant_part(&option.value, OptionEvaluator::Ddl)
            && let Some(suffix) = self.error_suffix(&option.name)
        {
            return reject(part.message(&suffix));
        }
        Ok(())
    }
}

fn unsupported_option(name: &str, list: &str) -> String {
    format!("Unsupported option '{name}' in {list}")
}

fn constant_options(options: &[r::ResolvedOption], target: OptionTarget) -> Result<()> {
    check_options(options, &target.into(), |_| Ok(()))
}

/// Checks each option's name and that its value is constant, then the value with `check_value`.
pub(super) fn check_options(
    options: &[r::ResolvedOption],
    list: &OptionsClause<'_>,
    mut check_value: impl FnMut(&r::ResolvedOption) -> Result<()>,
) -> Result<()> {
    let mut seen = crate::ascii::NameSet::default();
    for option in options {
        if lookup(list.target, &option.name).is_none() {
            continue;
        }
        let name = crate::ascii::lower(&option.name);
        if list.is_unsupported(name.as_str()) {
            return reject(unsupported_option(&option.name, &list.name));
        }
        if !seen.insert(&option.name) && list.target != OptionTarget::UndropSchema {
            return reject(specified_more_than_once(name.as_str(), &list.name));
        }
        list.constant_value(option)?;
        check_value(option)?;
    }
    Ok(())
}

/// The unsupported and repeated options of a view, which BigQuery reports after its query's
/// errors.
pub(super) fn unsupported_view_options(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateView(view) = stmt else {
        return Ok(());
    };
    let list = OptionTarget::View.list_name();
    let mut seen = crate::ascii::NameSet::default();
    for option in &view.base.option_list {
        if !seen.insert(&option.name) {
            return reject(specified_more_than_once(&option.name, list));
        }
        if option.name.eq_ignore_case("use_longest_match") {
            return reject(unsupported_option(&option.name, list));
        }
    }
    Ok(())
}

/// The options of each action up to the first `SET OPTIONS`, after which
/// `alter::action_after_set_options` allows no other.
fn altered_option_values(
    alter: &r::AlterObjectStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if alter.object == r::AlterObject::Schema {
        let options = alter.alter_action_list.iter().filter_map(set_options_list);
        let mut locations = options
            .flatten()
            .filter(|option| option.name.eq_ignore_case("location"))
            .peekable();
        if locations.peek().is_some() {
            let list = OptionsClause::from(OptionTarget::Schema);
            locations.try_for_each(|location| list.constant_value(location))?;
            return reject("Unknown option: location");
        }
    }
    for (at, action) in alter.alter_action_list.iter().enumerate() {
        super::alter::repeated_column_action(alter, at)?;
        match action {
            r::AlterAction::SetOptions { option_list } => {
                return altered_options(option_list, OptionTarget::altered(alter.object), values);
            }
            r::AlterAction::AlterColumnOptions { option_list, .. } => {
                let target = match alter.object {
                    r::AlterObject::View => OptionTarget::ViewColumn,
                    _ => OptionTarget::Column,
                };
                table_options(option_list, &target.into(), values)?;
                if has_option(option_list, "asynchronous") {
                    return reject(
                        "ALTER COLUMN SET OPTIONS does not support the asynchronous option. The \
                         asynchronous option can only be set when the generated embedding column \
                         is created.",
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn altered_options(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    match target {
        OptionTarget::AlterTableSetOptions => {
            let expiration_days = table_options(options, &target.into(), values)?;
            expiration_days.map_or(Ok(()), |days| positive_partition_expiration(&days))
        }
        OptionTarget::Schema => {
            check_options(options, &target.into(), schema_options::option_value)?;
            if has_option(options, "replica_kms_key") {
                return reject("Unknown option: replica_kms_key");
            }
            Ok(())
        }
        _ => constant_options(options, target),
    }
}

pub(super) fn literal_of(value: &r::Expr) -> Option<&r::Value> {
    match value {
        r::Expr::Literal { value, .. } => Some(value),
        _ => None,
    }
}
