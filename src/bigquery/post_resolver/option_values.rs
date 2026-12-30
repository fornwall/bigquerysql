use std::borrow::Cow;

use super::*;
use crate::bigquery::ddl_option::{DdlOption, OptionTarget, lookup};
use crate::bigquery::option_setting::{
    PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE, failed_to_evaluate, failed_to_set, not_constant,
    options_for_field, specified_more_than_once, unevaluated_option,
};
use crate::bigquery::resource::validate_kms_key_name;
use crate::bigquery::routine_language::{SQL, library_type_error};
use crate::catalog::{ConstantEvaluation, ConstantEvaluator};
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

    /// Keep catalog failures and explicit refusals even if an earlier option was skipped.
    pub(super) fn check_error(&self, error: Error) -> Error {
        match error.kind() {
            ErrorKind::Unsupported | ErrorKind::Analysis(AnalysisKind::CatalogFailure) => error,
            _ if self.skipped_a_value => unevaluated_option(),
            _ => error,
        }
    }

    pub(super) fn value<'v>(
        &mut self,
        option: &'v r::ResolvedOption,
        list: &OptionsClause<'_>,
    ) -> Result<Option<Cow<'v, r::Value>>> {
        self.evaluated(&option.value, || list.error_suffix(&option.name))
    }

    /// As [`Self::value`], for a value that must be one that the option `declared` takes.
    pub(super) fn valid_value<'v>(
        &mut self,
        declared: &DdlOption,
        option: &'v r::ResolvedOption,
        list: &OptionsClause<'_>,
    ) -> Result<Option<Cow<'v, r::Value>>> {
        let value = self.value(option, list)?;
        reject_if(
            value
                .as_deref()
                .and_then(|value| declared.value_error(value, &option.name, &list.name)),
        )?;
        Ok(value)
    }

    /// The value of a constant, or `None` where the catalog does not evaluate it or it fails.
    pub(super) fn constant<'v>(&mut self, expr: &'v r::Expr) -> Result<Option<Cow<'v, r::Value>>> {
        self.evaluated(expr, || None)
    }

    pub(super) fn evaluation(&self, expr: &r::Expr) -> Result<ConstantEvaluation> {
        match self.request_catalog {
            Some(catalog) => {
                crate::catalog::evaluated_constant(catalog, expr, ConstantEvaluator::Statement)
            }
            None => Ok(ConstantEvaluation::NotEvaluated),
        }
    }

    fn evaluated<'v>(
        &mut self,
        expr: &'v r::Expr,
        error_suffix: impl FnOnce() -> Option<String>,
    ) -> Result<Option<Cow<'v, r::Value>>> {
        if let Some(value) = expr.as_literal() {
            return Ok(Some(Cow::Borrowed(value)));
        }
        match self.evaluation(expr)? {
            ConstantEvaluation::Evaluated(value) => Ok(Some(Cow::Owned(value))),
            ConstantEvaluation::EvaluationError(error) => match error_suffix() {
                Some(suffix) => Err(invalid!("{error}; {suffix}")),
                None => Ok(None),
            },
            ConstantEvaluation::NotEvaluated => {
                self.skipped_a_value = true;
                Ok(None)
            }
        }
    }
}

fn positive_partition_expiration(days: &r::Value) -> Result<()> {
    match days {
        r::Value::Float64(days) if *days > 0.0 => Ok(()),
        r::Value::Float64(_) => Err(invalid!("{PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE}")),
        _ => Ok(()),
    }
}

pub(super) fn table_option_values(
    created: Created<'_>,
    table: &r::CreateTableBase,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let (target, _) = created.option_targets();
    let Some(days) = table_options(&table.option_list, &target.into(), values)? else {
        return Ok(());
    };
    let is_a_clone_or_copy =
        matches!(created.stmt, S::CreateTable(create) if is_clone_or_copy(create));
    if created.partition_by_list.is_empty() && !is_a_clone_or_copy {
        return Ok(());
    }
    if days != r::Value::Null
        && partition_by::partitions_by_integer_range(created.partition_by_list)
    {
        reject!(
            "partition_expiration_days in table OPTIONS is only supported for time partitioned \
             tables."
        );
    }
    positive_partition_expiration(&days)
}

/// Checks the options of a table, and returns the value of `partition_expiration_days`.
fn table_options(
    options: &[r::ResolvedOption],
    list: &OptionsClause<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<Option<r::Value>> {
    let mut expiration_days = None;
    check_options(options, list, &mut |declared, option| {
        let value = values.valid_value(declared, option, list)?;
        if declared.name == "partition_expiration_days" {
            expiration_days = value.map(Cow::into_owned);
        }
        Ok(())
    })?;
    Ok(expiration_days)
}

/// Checks the form of the key that is to encrypt a created table or materialized view, which BigQuery
/// does after the labels.
pub(super) fn kms_key_name(stmt: &r::Statement, values: &mut OptionValueChecker<'_>) -> Result<()> {
    let options = match stmt {
        S::CreateTable(create) if !is_clone_or_copy(create) => &create.base.option_list,
        S::CreateTableAsSelect(create) => &create.base.option_list,
        S::CreateMaterializedView(view) => &view.base.option_list,
        _ => return Ok(()),
    };
    let Some(option) = named_option(options, "kms_key_name") else {
        return Ok(());
    };
    match values
        .value(option, &OptionTarget::Table.into())?
        .as_deref()
    {
        Some(r::Value::String(name)) => validate_kms_key_name(name).or_else(reject_value),
        _ => Ok(()),
    }
}

/// The options of the labels of a graph and then of the properties. Those of the graph itself are
/// not evaluated when it is created.
pub(super) fn property_graph_option_values(
    graph: &r::CreatePropertyGraphStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    for label in &graph.label_list {
        plain_options(&label.option_list, OptionTarget::GraphLabel, values)?;
    }
    let tables = graph.node_table_list.iter().chain(&graph.edge_table_list);
    for property in tables.flat_map(|table| &table.property_definition_list) {
        plain_options(&property.option_list, OptionTarget::GraphProperty, values)?;
    }
    Ok(())
}

/// Checks the options of a function or table function in `language` one by one, and returns those
/// that are neither `NULL` nor an empty array. BigQuery takes any library of a temporary SQL
/// function, which it does not read.
pub(super) fn routine_options<'o>(
    language: &str,
    options: &'o [r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<routine::GivenOptions<'o>> {
    let list = OptionsClause {
        language,
        ..target.into()
    };
    let mut given = Vec::new();
    check_options(options, &list, &mut |declared, option| {
        let name = declared.name;
        if name == "library" {
            if target == OptionTarget::TemporaryFunction && language == SQL {
                return Ok(());
            }
            if let Some(error) = library_type_error(&option.value)? {
                reject!("{error}; failed to set 'library' in {}", list.name);
            }
        }
        let value = values.valid_value(declared, option, &list)?;
        let is_empty = match value.as_deref() {
            Some(r::Value::Null) => true,
            Some(r::Value::Array(elements)) => elements.is_empty(),
            _ => false,
        };
        if !is_empty {
            routine::option_value(language, name, value.is_some())?;
            given.push((name, value));
        }
        Ok(())
    })?;
    Ok(routine::GivenOptions(given))
}

/// Validate individual values in SQL order before checking the URI and format restrictions, which
/// are those of files: a service that receives the rows itself has none.
pub(super) fn export_data_option_values(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let S::ExportData(export) = stmt else {
        return Ok(());
    };
    let list = OptionsClause::from(OptionTarget::ExportData);
    let mut format = None;
    let mut compression = None;
    let mut uri = None;
    let (mut delimiter, mut header, mut logical_types) = (false, false, false);
    check_options(&export.option_list, &list, &mut |declared, option| {
        let Some(value) = values.valid_value(declared, option, &list)? else {
            return Ok(());
        };
        match (declared.name, value.as_ref()) {
            (_, r::Value::Null) => {}
            ("format", r::Value::String(text)) => format = Some(text.to_ascii_lowercase()),
            ("compression", r::Value::String(text)) if !text.eq_ignore_case("none") => {
                compression = Some(text.to_ascii_lowercase());
            }
            ("uri", _) => uri = Some(value),
            ("field_delimiter", _) => delimiter = true,
            ("header", _) => header = true,
            ("use_avro_logical_types", _) => logical_types = true,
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
    let codecs: &[&str] = match &*format {
        "avro" => &["deflate", "snappy"],
        "csv" | "json" => &["gzip"],
        "parquet" => &["gzip", "snappy", "zstd"],
        _ => return Ok(()),
    };
    let Some(r::Value::String(uri)) = uri.as_deref() else {
        return Ok(());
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
    for (given, only_format, noun) in [
        (delimiter, "csv", "Delimiter"),
        (header, "csv", "Header flag"),
        (logical_types, "avro", "use_avro_logical_types flag"),
    ] {
        if given && format != only_format {
            reject!("{noun} cannot be specified for format '{format}'.");
        }
    }
    Ok(())
}

/// Checks the options of a materialized view, among them one that BigQuery declares only to refuse.
pub(super) fn materialized_view_options(
    view: &r::CreateMaterializedViewStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let (options, target) = (&view.base.option_list, OptionTarget::MaterializedView);
    plain_options(options, target, values)?;
    let Some(option) = named_option(options, "replication_interval_seconds") else {
        return Ok(());
    };
    if values.value(option, &target.into())?.as_deref() == Some(&r::Value::Null) {
        return Ok(());
    }
    if view.replica_source.is_some() {
        return Err(Error::unsupported(
            "replication_interval_seconds on CREATE MATERIALIZED VIEW AS REPLICA OF, which \
             BigQuery rejects with an internal error",
        ));
    }
    reject!("replication_interval_seconds option is not supported for CREATE MATERIALIZED VIEW");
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
                    || self.target == OptionTarget::LoadDataTable
                        && lookup(OptionTarget::Table, name).is_none()
            }
            OptionTarget::Replica => !matches!(name, "location" | "replica_kms_key"),
            OptionTarget::SearchIndex => name == "index_granularity",
            OptionTarget::SearchIndexColumn => !matches!(name, "data_types" | "index_granularity"),
            _ => name == "use_longest_match",
        }
    }

    /// How an error about the value of `option` ends, or `None` if BigQuery does not read it.
    fn error_suffix(&self, option: &str) -> Option<String> {
        let is_function = matches!(
            self.target,
            OptionTarget::Function | OptionTarget::TemporaryFunction
        );
        if is_function && option.eq_ignore_case("library") {
            if self.language.eq_ignore_case("js") {
                return Some(failed_to_set(option));
            }
            let is_sql = self.language.eq_ignore_case("SQL");
            if !is_sql || self.target == OptionTarget::TemporaryFunction {
                return None;
            }
        }
        Some(match lookup(self.target, option) {
            // `EXPORT DATA` set its `uri` before analysis, and evaluates it again here.
            Some(declared)
                if declared.is_set_before_analysis && self.target != OptionTarget::ExportData =>
            {
                failed_to_set(option)
            }
            _ => failed_to_evaluate(option, &self.name),
        })
    }

    pub(super) fn constant_value(&self, option: &r::ResolvedOption) -> Result<()> {
        if let Some(problem) = not_constant(&option.value, ConstantEvaluator::Statement)
            && let Some(suffix) = self.error_suffix(&option.name)
        {
            reject!("{problem}; {suffix}");
        }
        Ok(())
    }
}

/// Checks and evaluates the options of a list that has no rules of its own, one after the other.
pub(super) fn plain_options(
    options: &[r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let list = target.into();
    // No later rule reads these values, so none becomes uncertain where one is not evaluated.
    let skipped_a_value = values.skipped_a_value;
    check_options(options, &list, &mut |declared, option| {
        values.valid_value(declared, option, &list).map(|_| ())
    })?;
    values.skipped_a_value = skipped_a_value;
    Ok(())
}

/// Checks each option's name and constancy, then passes its declaration and the option itself to
/// `check_value`.
pub(super) fn check_options<'o>(
    options: &'o [r::ResolvedOption],
    list: &OptionsClause<'_>,
    check_value: &mut dyn FnMut(&DdlOption, &'o r::ResolvedOption) -> Result<()>,
) -> Result<()> {
    let mut seen = Vec::new();
    for option in options {
        let Some(declared) = lookup(list.target, &option.name) else {
            list.constant_value(option)?;
            continue;
        };
        let name = declared.name;
        if list.is_unsupported(name) {
            reject!("Unsupported option '{}' in {}", option.name, list.name);
        }
        let may_repeat = list.target == OptionTarget::UndropSchema || name == "library";
        if !may_repeat {
            if seen.contains(&name) {
                reject!("{}", specified_more_than_once(name, &list.name));
            }
            seen.push(name);
        }
        list.constant_value(option)?;
        check_value(&declared, option)?;
    }
    Ok(())
}

/// The options of each action up to the first `SET OPTIONS`, after which
/// `alter::action_after_set_options` allows no other.
pub(super) fn altered_option_values(
    alter: &mut r::AlterObjectStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if alter.object == ast::AlterObject::Schema {
        let options = alter.alter_action_list.iter().filter_map(set_options_list);
        let mut sets_location = false;
        for option in options.flatten() {
            if option.name.eq_ignore_case("location") {
                OptionsClause::from(OptionTarget::Schema).constant_value(option)?;
                sets_location = true;
            }
        }
        if sets_location {
            reject!("Unknown option: location");
        }
    }
    let object = alter.object;
    for at in 0..alter.alter_action_list.len() {
        super::alter::repeated_column_action(alter, at)?;
        match &mut alter.alter_action_list[at] {
            r::AlterAction::SetOptions { option_list } => {
                return altered_options(option_list, OptionTarget::altered(object), values);
            }
            r::AlterAction::AlterColumnOptions { option_list, .. } => {
                let target = match object {
                    ast::AlterObject::View => OptionTarget::ViewColumn,
                    _ => OptionTarget::Column,
                };
                table_options(option_list, &target.into(), values)?;
                if has_option(option_list, "asynchronous") {
                    reject!(
                        "ALTER COLUMN SET OPTIONS does not support the asynchronous option. The \
                         asynchronous option can only be set when the generated embedding column \
                         is created."
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn altered_options(
    options: &mut [r::ResolvedOption],
    target: OptionTarget,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    match target {
        OptionTarget::AlterTableSetOptions => {
            let expiration_days = table_options(options, &target.into(), values)?;
            expiration_days.map_or(Ok(()), |days| positive_partition_expiration(&days))
        }
        OptionTarget::Schema => {
            schema_options::evaluate_options(options, values)?;
            if has_option(options, "replica_kms_key") {
                reject!("Unknown option: replica_kms_key");
            }
            schema_options::expirations_are_positive(options)
        }
        _ => plain_options(options, target, values),
    }
}
