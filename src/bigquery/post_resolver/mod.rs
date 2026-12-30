mod aggregate;
mod alter;
mod analytic;
mod body_variable;
mod cluster_by;
mod collation;
mod column_default;
mod column_walk;
mod composite_grouping;
mod connection_and_schema;
mod constraints;
mod declared_field;
mod differential_privacy;
mod embedding_column;
mod encryption;
mod entity;
mod export_data;
mod external_table;
mod fields;
mod graph_measure;
mod grouping_sets;
mod hints;
mod index;
mod join_predicate;
mod labels;
mod liveness;
mod match_recognize;
mod materialized_view;
mod measure_rewriter;
mod multilevel;
mod option_values;
mod partition_by;
mod pivot;
mod query_rules;
mod region_defaults;
mod rounding_mode;
mod routine;
mod schema_options;
mod set_operation;
mod simplified;
mod stored_body;
mod tablesample;
mod temporary_object;
mod unsupported_calls;
mod value_table;
mod walk;
mod with_recursive;

pub(crate) use fields::result_name_with_slash;
pub(crate) use temporary_object::TemporaryObjects;
pub(crate) use walk::Contents;

use std::borrow::Cow;

use crate::ascii::AsciiCase as _;
use crate::ast::{self, SchemaObjectKind};
use crate::error::{AnalysisKind, Error, Result};
use crate::function::{BuiltinFunction, BuiltinFunction as B, Function, bare_function_name};
use crate::resolved::visit::{Node, Visitable as _};
use crate::resolved::{self as r, Statement as S};
use crate::types::{Type, TypeParameterTree, TypeParameters};

use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::{Before, DeferredErrors};
use crate::bigquery::object_name;
use crate::bigquery::statement_type::StatementCategory;
use column_walk::ColumnWalk;
use declared_field::{DeclaredField, declared_fields};
use option_values::OptionValueChecker;
use query_rules::LaterChecks;
use walk::{nodes_except_options, nodes_through_called_bodies, push_children_except_options};

/// The constructs a statement uses that rules here check but its tree does not show.
#[derive(Clone, Copy, Default)]
pub(crate) struct StatementUses {
    pub(crate) stored_body: bool,
    pub(crate) measure_aggregate: bool,
}

/// What the validated statement tree was resolved from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnalysisRoot {
    Statement,
    Expression,
    /// A script expression that folds to a constant.
    FoldedExpression,
}

/// What the rules on a resolved statement read besides the statement.
#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    pub(crate) options: &'a crate::AnalyzeOptions,
    pub(crate) catalog: &'a dyn crate::Catalog,
    /// The catalog that evaluates option values, when a whole request is analyzed.
    pub(crate) request_catalog: Option<&'a dyn crate::Catalog>,
    pub(crate) root: AnalysisRoot,
    pub(crate) uses: StatementUses,
    pub(crate) contents: Contents,
    /// The hints ahead of the statement.
    pub(crate) hints: &'a [r::ResolvedOption],
}

pub(crate) fn validate(
    stmt: &mut r::Statement,
    context: Context<'_>,
    mut deferred: DeferredErrors,
) -> Result<()> {
    let mut values = OptionValueChecker::new(context.request_catalog);
    rules(stmt, context, &mut deferred, &mut values).map_err(|error| values.check_error(error))
}

fn rules(
    stmt: &mut r::Statement,
    context: Context<'_>,
    deferred: &mut DeferredErrors,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let checks_body = !defers_body(stmt, context.options.is_stored_definition);
    let contents = context.contents;
    if contents.recursive_query && (checks_body || !matches!(stmt, S::CreateView(_))) {
        with_recursive::validate(stmt, context.root)?;
    }
    if contents.sample {
        tablesample::reservoir_method(stmt)?;
    }
    deferred.report(Before::Rules)?;
    if contents.secure_context && !context.options.is_stored_definition {
        unsupported_calls::secure_context(stmt)?;
    }
    if contents.grouping_sets {
        grouping_sets::expansion_limits(stmt)?;
    }
    let is_view = view_base(stmt).is_some();
    if is_view {
        temporary_object::stored_body(stmt)?;
    }
    if let S::CreateFunction(function) = stmt {
        if function.is_temp {
            deferred.report(Before::Declaration)?;
        }
        routine::temporary_function(function)?;
    }
    if context.uses.stored_body && checks_body {
        stored_body::read_stored_bodies(stmt, context.catalog)?;
    }
    if !context.hints.is_empty() {
        hints::ddl_statement_hint(stmt)?;
    }
    body_variable::stored_body_variable(stmt)?;
    if context.uses.measure_aggregate {
        measure_rewriter::unsupported_measure_use(stmt)?;
    }
    declaration(stmt, context, deferred, values)?;
    if !is_view {
        temporary_object::stored_body(stmt)?;
    }
    if (contents.builtin_table_function || contents.user_defined_call) && checks_body {
        unsupported_calls::planned_builtin_table_functions(stmt, context.options)?;
    }
    if let S::CreateTable(create) = stmt {
        partition_by::clone_or_copy(create)?;
    }
    if let Some(view) = view_base(stmt) {
        collation::view_columns(view)?;
    }
    // External tables check names, duplicates and defaults with their own rules.
    if !matches!(stmt, S::CreateExternalTable(_))
        && let Some(columns) = declared_columns(stmt)
    {
        fields::ddl_field_names(columns)?;
    }
    match stmt {
        S::CreateView(view) => {
            values.check_plain_options(&view.base.option_list, OptionTarget::View)?;
        }
        S::CreateMaterializedView(view) => {
            option_values::materialized_view_options(view, values)?;
            if let Some(catalog) = context.request_catalog {
                materialized_view::evaluate_options(view, catalog)?;
            }
        }
        _ => {}
    }
    let stmt = &*stmt;
    let columns = declared_columns(stmt).filter(|_| !matches!(stmt, S::CreateExternalTable(_)));
    graph_measure::definitions(stmt)?;
    if contents.pivot {
        pivot::pivot_expression_restrictions(stmt)?;
    }
    if let S::CreateFunction(function) = stmt {
        routine::templated_aggregate_argument(function)?;
    }
    if contents.match_recognize && checks_body {
        match_recognize::nested(stmt)?;
    }
    let created = Created::of(stmt);
    deferred.report(Before::Query)?;
    let later = if checks_body {
        query_rules::first_query_violation(stmt, context)?
    } else {
        LaterChecks::default()
    };
    if (contents.option_or_hint || !context.hints.is_empty()) && checks_body {
        hints::query_plan_hint(stmt, context.hints)?;
    }
    if let Some(created) = created.filter(|created| created.writes_rows()) {
        cluster_by::repeated_write_column(created)?;
    }
    fields::repeated_internal_names(stmt)?;
    if contents.join_condition && (contents.subquery || contents.user_defined_call) && checks_body {
        join_predicate::subquery_in_a_join_predicate(stmt)?;
    }
    match stmt {
        S::CreateMaterializedView(view) => materialized_view::query(view, context.catalog, values)?,
        _ if contents.sample && checks_body => tablesample::sampled_table_read_again(stmt)?,
        _ => {}
    }
    export_data::formats_and_uris(stmt, values)?;
    let after_filters = |outcome: Result<()>| {
        outcome.or_else(|error| {
            context.catalog.check_partition_filters(stmt)?;
            Err(error)
        })
    };
    if later.simplified || contents.full_join && checks_body {
        after_filters(simplified::validate(stmt, later.in_called_bodies))?;
    }
    after_filters(reject_if(later.keyset_argument))?;
    if later.wrapped_keyset {
        after_filters(encryption::wrapped_keysets(stmt, &context))?;
    }
    if let Some(columns) = columns {
        fields::declared_field_repeated_in_another_case(columns)?;
        fields::declared_columns_in_order(columns, created, values)?;
    } else if let S::AlterObject(alter) = stmt {
        fields::added_field_repeated_in_another_case(alter)?;
        column_default::altered_column_defaults(alter, values)?;
        embedding_column::added_embedding_columns(alter, values)?;
    }
    let is_queried = context.root == AnalysisRoot::Statement || contents.subquery;
    after_filters(value_table::value_table_of_a_non_struct(stmt))?;
    after_filters(fields::query_output_schema(stmt, is_queried))?;
    after_filters(fields::published_names_repeating_in_another_case(stmt))?;
    after_filters(labels::labels(stmt, values))?;
    option_values::kms_key_name(stmt, values)?;
    if let Some(created) = created {
        after_filters(cluster_by::clustering_field_count_and_names(created))?;
        partition_by::partition_by_identity_column(created)?;
        cluster_by::unsupported_clustering_column(created)?;
    }
    deferred.report(Before::Names)?;
    constraints::columns_of_keys(stmt)?;
    materialized_view::refresh_options(stmt, context.catalog, values)?;
    let name = |path: &[String], error: fn(&[&str]) -> Option<String>| {
        reject_value_if(error(&path.iter().map(String::as_str).collect::<Vec<_>>()))
    };
    match stmt {
        S::CreateFunction(function) if !function.is_temp => {
            name(&function.name_path, object_name::created_routine_error)?;
            routine::python_types(function)?;
            routine::empty_body(function)?;
            routine::function_depth(function)
        }
        S::CreateTableFunction(function) => {
            name(&function.name_path, object_name::created_routine_error)?;
            routine::table_function_depth(function)
        }
        S::CreateSchema(schema) => name(&schema.name_path, object_name::changed_dataset_error),
        S::Drop(drop)
            if matches!(
                drop.object_kind,
                SchemaObjectKind::Schema | SchemaObjectKind::ExternalSchema
            ) =>
        {
            name(&drop.name_path, object_name::changed_dataset_error)
        }
        S::AlterObject(alter)
            if matches!(
                alter.object,
                ast::AlterObject::Schema | ast::AlterObject::ExternalSchema
            ) =>
        {
            name(&alter.name_path, object_name::changed_dataset_error)
        }
        _ => fields::declared_depth(stmt),
    }
}

/// The rules on what each kind of statement declares, which precede most of those on its query.
fn declaration(
    stmt: &mut r::Statement,
    context: Context<'_>,
    deferred: &mut DeferredErrors,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    match stmt {
        S::CreateEntity(_) | S::AlterEntity(_) | S::DropEntity(_) => {
            entity::generic_statement(stmt, context, values)
        }
        S::Drop(drop) if drop.object_kind == SchemaObjectKind::Connection => {
            connection_and_schema::connection_name(&drop.name_path)
        }
        S::CreateConnection(create) => connection_and_schema::created_connection(create, values),
        S::CreateExternalSchema(create) => {
            connection_and_schema::created_external_schema(create, values)
        }
        S::Undrop(undrop) => connection_and_schema::undropped_schema(undrop, values),
        S::CreatePropertyGraph(create) if create.is_temp => {
            reject!("CREATE TEMP PROPERTY GRAPH is unsupported")
        }
        S::CreatePropertyGraph(create) => {
            option_values::property_graph_option_values(create, values)
        }
        S::CreateSchema(schema) => {
            schema_options::evaluate_options(&mut schema.option_list, values)?;
            schema_options::not_for_a_new_schema(&schema.option_list)?;
            schema_options::expirations_are_positive(&schema.option_list)?;
            collation::supported(&schema.collation_name)?;
            schema_options::shortest_table_expiration(&schema.option_list)?;
            labels::label_values(&schema.option_list, OptionTarget::Schema, values)?;
            schema_options::time_travel(&schema.option_list)
        }
        S::CreateFunction(function) => {
            deferred.report(Before::Declaration)?;
            routine::temporary_or_aggregate_language(function)?;
            let (language, options) = (&function.language, &function.option_list);
            let target = if function.is_temp {
                OptionTarget::TemporaryFunction
            } else {
                OptionTarget::Function
            };
            let given = option_values::routine_options(language, options, target, values)?;
            routine::stored_scalar_language(function)?;
            if function.is_temp {
                return Ok(());
            }
            routine::language_options(language, &given)?;
            routine::remote_connection(function)?;
            routine::data_masking(function, &given)?;
            routine::stored_function_determinism(function)
        }
        S::CreateTableFunction(function) => {
            deferred.report(Before::Declaration)?;
            routine::table_function_query(function)?;
            let (language, options) = (&function.language, &function.option_list);
            let target = OptionTarget::TableFunction;
            let given = option_values::routine_options(language, options, target, values)?;
            routine::language_options(language, &given)?;
            routine::declared_table_columns(function)
        }
        S::CreateExternalTable(create) => {
            external_table::unsupported_clause(create)?;
            deferred.report(Before::Declaration)?;
            let files = external_table::options(create, values, &context)?;
            let columns = &create.base.column_definition_list;
            let mut walk = ColumnWalk::new(OptionTarget::ExternalTableColumn, values);
            walk.annotated_columns(columns)?;
            fields::ddl_field_names(columns)?;
            external_table::source_uris(create, &files)?;
            external_table::declared_schema(create, &files)
        }
        S::CreateSnapshotTable(snapshot) => {
            partition_by::whole_source(&snapshot.clone_from, "CLONE")?;
            values.check_plain_options(&snapshot.option_list, OptionTarget::SnapshotTable)
        }
        S::CreateView(view) => {
            deferred.report(Before::Declaration)?;
            ColumnWalk::new(OptionTarget::ViewColumn, values)
                .annotated_columns(&view.base.column_definition_list)
        }
        S::AlterObject(alter) => altered_object(alter, deferred, values),
        S::CreateIndex(create) => index::created_index(create, values),
        _ => {
            let Some(created) = Created::of(stmt) else {
                return deferred.report(Before::Declaration);
            };
            if created.table.is_none() {
                deferred.report(Before::Declaration)?;
            }
            partition_by::partition_by_expression(created)?;
            cluster_by::cluster_by_entries(created)?;
            deferred.report(Before::Declaration)?;
            let Some(table) = created.table else {
                return Ok(());
            };
            if !matches!(stmt, S::LoadData(_)) {
                collation::supported(&table.collation_name)?;
            }
            option_values::table_option_values(created, table, values)?;
            partition_by::partition_only_table_options(created, table, values)?;
            if table.connection.is_none() && !matches!(stmt, S::LoadData(_)) {
                unsupported_format_option(&table.option_list)?;
            }
            let (_, target) = created.option_targets();
            ColumnWalk::new(target, values).created_columns(table)?;
            if created.writes_rows() {
                column_walk::written_generated_column(table)?;
            }
            if let S::LoadData(load) = stmt {
                partition_by::loaded_partitions(load, context.catalog)?;
            }
            Ok(())
        }
    }
}

fn altered_object(
    alter: &mut r::AlterObjectStmt,
    deferred: &mut DeferredErrors,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    alter::mixed_actions(alter)?;
    if alter.object == ast::AlterObject::Connection {
        connection_and_schema::connection_name(&alter.name_path)?;
    }
    deferred.report(Before::Declaration)?;
    option_values::altered_option_values(alter, values)?;
    alter::action_after_set_options(alter)?;
    for action in &alter.alter_action_list {
        if let r::AlterAction::SetCollate { collation_name } = action {
            collation::supported(collation_name)?;
        }
    }
    if alter.object == ast::AlterObject::Schema {
        return schema_options::altered_schema(&alter.alter_action_list, values);
    }
    let mut lists = alter.alter_action_list.iter().filter_map(set_options_list);
    lists.try_for_each(unsupported_format_option)?;
    alter::conflicting_column_actions(alter)?;
    ColumnWalk::new(OptionTarget::Column, values).altered_columns(alter)?;
    alter::data_type_compatibility(alter)
}

/// The options of an Iceberg table that BigQuery names only to reject them.
fn unsupported_format_option(options: &[r::ResolvedOption]) -> Result<()> {
    let mut names = ["managed_table_type", "file_format", "table_format"].into_iter();
    let is_set = |name: &&str| {
        named_option(options, name).is_some_and(|option| !option.value.is_null_literal())
    };
    reject_if(
        names
            .find(is_set)
            .map(|name| format!("{name} is not supported")),
    )
}

/// Whether BigQuery leaves the rules on the query in `stmt` to the statements that read or call what
/// `stmt` creates.
fn defers_body(stmt: &r::Statement, is_stored_definition: bool) -> bool {
    match stmt {
        S::CreateRowAccessPolicy(_) => true,
        S::CreateView(_) | S::CreateFunction(_) | S::CreateTableFunction(_) => {
            !is_stored_definition
        }
        _ => false,
    }
}

fn view_base(stmt: &r::Statement) -> Option<&r::CreateViewBase> {
    match stmt {
        S::CreateView(view) => Some(&view.base),
        S::CreateMaterializedView(view) => Some(&view.base),
        _ => None,
    }
}

fn declared_columns(stmt: &r::Statement) -> Option<&[r::ColumnDefinition]> {
    match stmt {
        S::CreateExternalTable(create) => Some(&create.base.column_definition_list),
        _ => match view_base(stmt) {
            Some(view) => Some(&view.column_definition_list),
            None => Some(&created_table(stmt)?.column_definition_list),
        },
    }
}

/// The table or materialized view that a statement creates.
#[derive(Clone, Copy)]
struct Created<'a> {
    stmt: &'a r::Statement,
    /// `None` for a materialized view.
    table: Option<&'a r::CreateTableBase>,
    columns: &'a [r::ColumnDefinition],
    partition_by_list: &'a [r::Expr],
    cluster_by_list: &'a [r::Expr],
}

impl<'a> Created<'a> {
    fn of(stmt: &'a r::Statement) -> Option<Self> {
        let (table, partition_by_list, cluster_by_list) = match stmt {
            S::CreateTable(it) => (Some(&it.base), &it.partition_by_list, &it.cluster_by_list),
            S::CreateTableAsSelect(it) => {
                (Some(&it.base), &it.partition_by_list, &it.cluster_by_list)
            }
            S::LoadData(it) => (Some(&it.base), &it.partition_by_list, &it.cluster_by_list),
            S::CreateMaterializedView(it) => (None, &it.partition_by_list, &it.cluster_by_list),
            _ => return None,
        };
        Some(Created {
            stmt,
            table,
            columns: declared_columns(stmt)?,
            partition_by_list,
            cluster_by_list,
        })
    }

    /// Whether the statement declares the columns, so that no query does.
    fn declares_schema(self) -> bool {
        matches!(self.stmt, S::CreateTable(_) | S::LoadData(_))
    }

    fn is_clone_or_copy(self) -> bool {
        matches!(self.stmt, S::CreateTable(create) if is_clone_or_copy(create))
    }

    /// Whether a query or load job writes rows into the table.
    fn writes_rows(self) -> bool {
        matches!(self.stmt, S::CreateTableAsSelect(_) | S::LoadData(_))
    }

    /// The lists of the table's options and of its columns' options.
    fn option_targets(self) -> (OptionTarget, OptionTarget) {
        match self.stmt {
            S::LoadData(_) => (OptionTarget::LoadDataTable, OptionTarget::LoadDataColumn),
            _ => (OptionTarget::Table, OptionTarget::Column),
        }
    }

    fn pseudo_column(self, column: &r::ResolvedColumn) -> Option<&'a r::ResolvedColumn> {
        let mut pseudo_columns = self.table?.pseudo_column_list.iter();
        pseudo_columns.find(|pseudo| pseudo.id == column.id)
    }

    /// The definition of a column that a `PARTITION BY` or `CLUSTER BY` clause names.
    fn definition_of(self, column: &r::ResolvedColumn) -> Option<&'a r::ColumnDefinition> {
        let mut columns = self.columns.iter();
        columns.find(|definition| definition.column.id == column.id)
    }
}

fn created_table(stmt: &r::Statement) -> Option<&r::CreateTableBase> {
    match stmt {
        S::CreateTable(create) => Some(&create.base),
        S::CreateTableAsSelect(create) => Some(&create.base),
        S::LoadData(load) => Some(&load.base),
        _ => None,
    }
}

fn is_clone_or_copy(create: &r::CreateTableStmt) -> bool {
    create.clone_from.is_some() || create.copy_from.is_some()
}

/// Refuses what BigQuery reports as an invalid value.
fn reject_value<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::analysis(AnalysisKind::InvalidValue, message))
}

fn reject_if(message: Option<impl std::fmt::Display>) -> Result<()> {
    message.map_or(Ok(()), |message| reject!("{message}"))
}

fn reject_value_if(message: Option<impl Into<String>>) -> Result<()> {
    message.map_or(Ok(()), reject_value)
}

/// Whether `expr` calls a scalar function that `is_meant`.
fn calls(expr: &r::Expr, is_meant: impl Fn(&Function) -> bool) -> bool {
    expr.descendants().any(|node| {
        matches!(node.as_expr(), Some(r::Expr::FunctionCall { function, .. })
            if is_meant(function))
    })
}

fn is_session_user(function: &Function) -> bool {
    *function == Function::Builtin(B::SessionUser)
}

fn set_options_list(action: &r::AlterAction) -> Option<&[r::ResolvedOption]> {
    match action {
        r::AlterAction::SetOptions { option_list } => Some(option_list),
        _ => None,
    }
}

pub(super) fn has_option(options: &[r::ResolvedOption], name: &str) -> bool {
    named_option(options, name).is_some()
}

/// The first option in `options` named `name`, matched case-insensitively.
fn named_option<'o>(options: &'o [r::ResolvedOption], name: &str) -> Option<&'o r::ResolvedOption> {
    options
        .iter()
        .find(|option| option.name.eq_ignore_case(name))
}
