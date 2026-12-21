use std::borrow::Cow;

use super::*;
use crate::bigquery::DdlVerb;
use crate::bigquery::data_movement::{
    EXPORT_DATA_FORMAT, EXPORT_DATA_OPTION_LIST, missing_export_data_option,
    repeated_export_data_option,
};
use crate::bigquery::ddl_option;
use crate::bigquery::entity::Entity;
use crate::bigquery::namespace::Namespace;
use crate::bigquery::option_setting::{
    OptionEvaluator, OptionList, PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE, failed_to_evaluate,
    failed_to_set, first_non_constant_part, invalid_option_value,
    specified_more_than_once as specified_more_than_once_in,
};
use crate::catalog::DdlOptionEvaluation;
use crate::error::{AnalysisKind, ErrorKind};

pub(super) struct OptionValueChecker<'c> {
    request_catalog: Option<&'c dyn crate::Catalog>,
    passed_an_unevaluated_value: bool,
}

impl<'c> OptionValueChecker<'c> {
    pub(super) fn new(request_catalog: Option<&'c dyn crate::Catalog>) -> Self {
        OptionValueChecker {
            request_catalog,
            passed_an_unevaluated_value: false,
        }
    }

    pub(super) fn request_catalog(&self) -> Option<&'c dyn crate::Catalog> {
        self.request_catalog
    }

    pub(super) fn settle<T>(&self, outcome: Result<T>) -> Result<T> {
        match outcome {
            Err(error)
                if self.passed_an_unevaluated_value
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
        site: &ListSite<'_>,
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
            DdlOptionEvaluation::EvaluationError(error) => match site.suffix(&option.name) {
                Some(suffix) => reject(format!("{error}; {suffix}")),
                None => Ok(None),
            },
            DdlOptionEvaluation::NotEvaluated => {
                self.passed_an_unevaluated_value = true;
                Ok(None)
            }
        }
    }
}

pub(super) fn rounding_mode_value(
    value: &r::Value,
    option: &str,
    list: OptionList<'_>,
) -> Result<()> {
    match value {
        r::Value::Null => Ok(()),
        r::Value::String(written) => match crate::column_schema::RoundingMode::from_name(written) {
            Some(_) => Ok(()),
            None => reject(invalid_option_value(written, option, list)),
        },
        r::Value::Int64(_)
        | r::Value::Float64(_)
        | r::Value::Decimal(_)
        | r::Value::Bool(_)
        | r::Value::Bytes(_)
        | r::Value::Array(_)
        | r::Value::Struct(_)
        | r::Value::Date(_)
        | r::Value::Timestamp(_)
        | r::Value::Time(_)
        | r::Value::Datetime { .. }
        | r::Value::Json(_)
        | r::Value::Interval { .. }
        | r::Value::Range(_)
        | r::Value::Geography(_)
        | r::Value::DatePart(_)
        | r::Value::NormalizeMode(_)
        | r::Value::Enum(_) => Err(incompatible_value()),
    }
}

fn positive_partition_expiration(days: &r::Value) -> Result<()> {
    match days {
        r::Value::Null => Ok(()),
        r::Value::Float64(days) if *days > 0.0 => Ok(()),
        r::Value::Float64(_) => reject(PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE),
        r::Value::Int64(_)
        | r::Value::Decimal(_)
        | r::Value::Bool(_)
        | r::Value::String(_)
        | r::Value::Bytes(_)
        | r::Value::Array(_)
        | r::Value::Struct(_)
        | r::Value::Date(_)
        | r::Value::Timestamp(_)
        | r::Value::Time(_)
        | r::Value::Datetime { .. }
        | r::Value::Json(_)
        | r::Value::Interval { .. }
        | r::Value::Range(_)
        | r::Value::Geography(_)
        | r::Value::DatePart(_)
        | r::Value::NormalizeMode(_)
        | r::Value::Enum(_) => Err(incompatible_value()),
    }
}

pub(super) fn incompatible_value() -> Error {
    Error::catalog_failure(
        None,
        "The DDL option evaluator returned a value with an incompatible type",
    )
}

pub(super) fn entity_option_values(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateEntity(create) => {
            match entity_option_noun(&create.entity_type, DdlVerb::Create) {
                Some(noun) => entity_options(&create.option_list, noun),
                None => Ok(()),
            }
        }
        r::Statement::AlterEntity(alter) => {
            let Some(noun) = entity_option_noun(&alter.entity_type, DdlVerb::Alter) else {
                return Ok(());
            };
            for option_list in alter.alter_action_list.iter().filter_map(set_options_list) {
                entity_options(option_list, noun)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn entity_option_noun(entity_type: &str, verb: DdlVerb) -> Option<&'static str> {
    Entity::of(entity_type)?.option_evaluation_noun(verb)
}

fn entity_options(options: &[r::ResolvedOption], noun: &str) -> Result<()> {
    for option in options {
        if let Some(part) = first_non_constant_part(&option.value, OptionEvaluator::Ddl) {
            return reject(part.message(&failed_to_evaluate(
                &option.name,
                &format!("{noun} OPTIONS"),
            )));
        }
    }
    Ok(())
}

pub(super) fn namespace_option_values(stmt: &r::Statement) -> Result<()> {
    let Some((namespace, options)) = super::namespace::namespace_of(stmt) else {
        return Ok(());
    };
    option_values_of(options, &ListSite::Namespace(namespace))
}

pub(super) fn table_option_values(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let Some(table) = TableCreation::of(stmt) else {
        return Ok(());
    };
    let site = table.option_list_site();
    let mut expiration_days = None;
    ordered_option_values(&table.base().option_list, &site, |option| {
        let Some(value) = values.value(option, &site)? else {
            return Ok(());
        };
        match crate::ascii::lower(&option.name).as_str() {
            folded @ ("rounding_mode" | "default_rounding_mode") => {
                rounding_mode_value(&value, folded, OptionList::Table)
            }
            "partition_expiration_days" => {
                expiration_days = Some(value.into_owned());
                Ok(())
            }
            _ => Ok(()),
        }
    })?;
    match expiration_days {
        Some(days) if !table.partition_by_list().is_empty() => {
            if days != r::Value::Null
                && partition_by::partitions_by_integer_range(table.partition_by_list())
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

pub(super) fn view_option_values(stmt: &r::Statement) -> Result<()> {
    let r::Statement::CreateView(view) = stmt else {
        return Ok(());
    };
    option_values_of(&view.base.option_list, &ListSite::View)
}

pub(super) fn option_values(
    stmt: &r::Statement,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    match stmt {
        r::Statement::CreateExternalTable(create) => {
            let site = ListSite::ExternalTable;
            ordered_option_values(&create.base.option_list, &site, |option| {
                if super::external_table::checks_the_value_of(&option.name)
                    && let Some(value) = values.value(option, &site)?
                {
                    super::external_table::option_value(&option.name, &value)?;
                }
                Ok(())
            })?;
        }
        r::Statement::CreateSchema(schema) => {
            ordered_option_values(
                &schema.option_list,
                &ListSite::Schema,
                schema_option_values::rejected_setting,
            )?;
            schema_option_values::rejected_create_schema_option(&schema.option_list)?;
        }
        r::Statement::CreateFunction(function) => ordered_option_values(
            &function.option_list,
            &ListSite::Function(&function.language),
            |option| routine_options::scalar_option_value(&function.language, option),
        )?,
        r::Statement::CreateTableFunction(function) => {
            option_values_of(&function.option_list, &ListSite::TableFunction)?;
        }
        r::Statement::AlterTableSetOptions(alter) => {
            option_values_of(&alter.option_list, &ListSite::AlterTable)?;
        }
        r::Statement::AlterObject(alter) => altered_option_values(alter)?,
        r::Statement::Query(_)
        | r::Statement::Insert(_)
        | r::Statement::Delete(_)
        | r::Statement::Update(_)
        | r::Statement::Merge(_)
        | r::Statement::Truncate(_)
        | r::Statement::CreateTable(_)
        | r::Statement::CreateTableAsSelect(_)
        | r::Statement::CreateView(_)
        | r::Statement::CreateMaterializedView(_)
        | r::Statement::CreateSnapshotTable(_)
        | r::Statement::CreateModel(_)
        | r::Statement::CreateProcedure(_)
        | r::Statement::CreateRowAccessPolicy(_)
        | r::Statement::Drop(_)
        | r::Statement::DropFunction(_)
        | r::Statement::DropTableFunction(_)
        | r::Statement::DropMaterializedView(_)
        | r::Statement::DropSnapshotTable(_)
        | r::Statement::DropRowAccessPolicy(_)
        | r::Statement::CreateEntity(_)
        | r::Statement::AlterEntity(_)
        | r::Statement::CreateIndex(_)
        | r::Statement::AlterIndex(_)
        | r::Statement::DropIndex(_)
        | r::Statement::ExportData(_)
        | r::Statement::ExportModel(_)
        | r::Statement::LoadData(_)
        | r::Statement::CreateConnection(_)
        | r::Statement::CreateExternalSchema(_)
        | r::Statement::Undrop(_)
        | r::Statement::CreatePropertyGraph(_)
        | r::Statement::Grant(_)
        | r::Statement::Revoke(_)
        | r::Statement::Assert(_)
        | r::Statement::Call(_)
        | r::Statement::Begin(_)
        | r::Statement::Commit(_)
        | r::Statement::Rollback(_) => {}
    }
    Ok(())
}

pub(super) fn export_data_option_values(stmt: &r::Statement) -> Result<()> {
    let r::Statement::ExportData(export) = stmt else {
        return Ok(());
    };
    for (index, option) in export.option_list.iter().enumerate() {
        if has_option(&export.option_list[..index], &option.name) {
            return reject(repeated_export_data_option(&option.name));
        }
        if let Some(part) = first_non_constant_part(&option.value, OptionEvaluator::Ddl) {
            return reject(
                part.message(&failed_to_evaluate(&option.name, EXPORT_DATA_OPTION_LIST)),
            );
        }
    }
    if !has_option(&export.option_list, EXPORT_DATA_FORMAT) {
        return reject(missing_export_data_option(EXPORT_DATA_FORMAT));
    }
    Ok(())
}

pub(super) fn materialized_view_option_values(stmt: &r::Statement) -> Result<()> {
    match stmt {
        r::Statement::CreateMaterializedView(view) => {
            option_values_of(&view.base.option_list, &ListSite::MaterializedView)?;
            replication_interval_seconds_on_a_created_view(view)
        }
        r::Statement::AlterObject(alter) if alter.object == r::AlterObject::MaterializedView => {
            for option_list in alter.alter_action_list.iter().filter_map(set_options_list) {
                option_values_of(option_list, &ListSite::AlterMaterializedView)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn replication_interval_seconds_on_a_created_view(
    view: &r::CreateMaterializedViewStmt,
) -> Result<()> {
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
    option_values_of(&snapshot.option_list, &ListSite::SnapshotTable)
}

pub(super) fn alter_schema_options(stmt: &r::Statement) -> Result<()> {
    let r::Statement::AlterObject(alter) = stmt else {
        return Ok(());
    };
    if alter.object != r::AlterObject::Schema {
        return Ok(());
    }
    let lists: Vec<&[r::ResolvedOption]> = alter
        .alter_action_list
        .iter()
        .filter_map(set_options_list)
        .collect();
    if any_list_has_option(&lists, "location") {
        return reject("Unknown option: location");
    }
    for list in &lists {
        for (index, option) in list.iter().enumerate() {
            if has_option(&list[..index], &option.name) {
                return reject(specified_more_than_once_in(&option.name, "schema OPTIONS"));
            }
        }
    }
    if any_list_has_option(&lists, "use_longest_match") {
        return reject("Unsupported option 'use_longest_match' in schema OPTIONS");
    }
    if any_list_has_option(&lists, "replica_kms_key") {
        return reject("Unknown option: replica_kms_key");
    }
    Ok(())
}

fn option_values_of(options: &[r::ResolvedOption], site: &ListSite<'_>) -> Result<()> {
    ordered_option_values(options, site, |_| Ok(()))
}

pub(super) fn ordered_option_values(
    options: &[r::ResolvedOption],
    site: &ListSite<'_>,
    mut after_value: impl FnMut(&r::ResolvedOption) -> Result<()>,
) -> Result<()> {
    if options.iter().any(|option| {
        rejected_at_site(
            site,
            crate::ascii::lower(&option.name).as_str(),
            &option.name,
        )
        .is_some_and(|rejection| rejection.timing == OptionNameRejectionTiming::Deferred)
    }) {
        return Ok(());
    }
    let mut seen = crate::ascii::NameSet::default();
    for option in options {
        if !site.validates_option(&option.name) {
            continue;
        }
        let folded = crate::ascii::lower(&option.name);
        if let Some(rejection) = rejected_at_site(site, folded.as_str(), &option.name)
            && rejection.timing == OptionNameRejectionTiming::BeforeValue
        {
            return reject(rejection.message);
        }
        if !seen.insert(&option.name) {
            match site {
                ListSite::View => return Ok(()),
                ListSite::Namespace(namespace) if !namespace.repeats_an_option_name() => {}
                _ => return reject(specified_more_than_once(folded.as_str(), site)),
            }
        }
        constant_option_value(option, site)?;
        after_value(option)?;
    }
    Ok(())
}

fn constant_option_value(option: &r::ResolvedOption, site: &ListSite<'_>) -> Result<()> {
    match first_non_constant_part(&option.value, OptionEvaluator::Ddl) {
        Some(part) => match site.suffix(&option.name) {
            Some(suffix) => reject(part.message(&suffix)),
            None => Ok(()),
        },
        None => Ok(()),
    }
}

fn altered_option_values(alter: &r::AlterObjectStmt) -> Result<()> {
    for action in &alter.alter_action_list {
        match action {
            r::AlterAction::SetOptions { option_list } => match alter.object {
                r::AlterObject::Table => option_values_of(option_list, &ListSite::AlterTable)?,
                r::AlterObject::View => option_values_of(option_list, &ListSite::View)?,
                r::AlterObject::Schema => ordered_option_values(
                    option_list,
                    &ListSite::AlterSchema,
                    schema_option_values::rejected_setting,
                )?,
                r::AlterObject::ExternalSchema => option_values_of(
                    option_list,
                    &ListSite::Namespace(Namespace::AlterExternalSchema),
                )?,
                r::AlterObject::Connection => option_values_of(
                    option_list,
                    &ListSite::Namespace(Namespace::AlterConnection),
                )?,
                r::AlterObject::MaterializedView | r::AlterObject::Model => {}
            },
            r::AlterAction::AlterColumnOptions { option_list, .. }
                if matches!(alter.object, r::AlterObject::Table | r::AlterObject::View) =>
            {
                for (index, option) in option_list.iter().enumerate() {
                    if has_option(&option_list[..index], &option.name) {
                        return reject(specified_more_than_once(
                            &option.name,
                            &ListSite::AlterColumn,
                        ));
                    }
                    constant_option_value(option, &ListSite::AlterColumn)?;
                }
            }
            r::AlterAction::AddConstraint(_)
            | r::AlterAction::DropConstraint { .. }
            | r::AlterAction::DropPrimaryKey { .. }
            | r::AlterAction::AddColumn(_)
            | r::AlterAction::DropColumn { .. }
            | r::AlterAction::RenameColumn { .. }
            | r::AlterAction::RenameTo { .. }
            | r::AlterAction::SetCollate { .. }
            | r::AlterAction::AlterColumnOptions { .. }
            | r::AlterAction::AlterColumnDropNotNull { .. }
            | r::AlterAction::AlterColumnDropDefault { .. }
            | r::AlterAction::AlterColumnDropGenerated { .. }
            | r::AlterAction::AlterColumnSetDataType(_)
            | r::AlterAction::AlterColumnSetDefault(_)
            | r::AlterAction::Rebuild => {}
        }
    }
    Ok(())
}

pub(super) fn literal_of(value: &r::Expr) -> Option<&r::Value> {
    match value {
        r::Expr::Literal { value, .. } => Some(value),
        _ => None,
    }
}

fn specified_more_than_once(folded: &str, site: &ListSite<'_>) -> String {
    specified_more_than_once_in(folded, &site.describe())
}

impl ListSite<'_> {
    fn validates_option(&self, option: &str) -> bool {
        match self {
            ListSite::Function(_) | ListSite::TableFunction | ListSite::ExternalTable => self
                .option_target()
                .is_some_and(|site| ddl_option::lookup(site, option).is_some()),
            ListSite::Table
            | ListSite::AlterTable
            | ListSite::LoadDataTable
            | ListSite::SnapshotTable
            | ListSite::View
            | ListSite::MaterializedView
            | ListSite::AlterMaterializedView
            | ListSite::Schema
            | ListSite::AlterSchema
            | ListSite::Namespace(_)
            | ListSite::Field(_)
            | ListSite::LoadDataField(_)
            | ListSite::ExternalTableField(_)
            | ListSite::AlterColumn => true,
        }
    }

    fn suffix(&self, option: &str) -> Option<String> {
        if self.option_target().is_some_and(|site| {
            ddl_option::lookup(site, option).is_some_and(|declared| declared.fails_to_set_at(site))
        }) {
            return Some(failed_to_set(option));
        }
        if let ListSite::Function(language) = self
            && option.eq_ignore_case("library")
        {
            if language.eq_ignore_case("js") {
                return Some(failed_to_set(option));
            }
            if !language.eq_ignore_case("SQL") {
                return None;
            }
        }
        Some(failed_to_evaluate(option, &self.describe()))
    }
}
