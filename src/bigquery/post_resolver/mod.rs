use crate::ascii::EqIgnoreCase as _;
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
mod dml;
mod dml_subquery;
mod encryption;
mod entity;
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
mod null_order;
mod option_values;
mod partition_by;
mod pivot;
mod query_rules;
mod rounding_mode;
mod routine;
mod schema_options;
mod set_operation;
mod simplified;
mod stored_body;
mod tablesample;
mod temporary_table;
mod unsupported_calls;
mod value_table;
mod walk;
mod with_recursive;

use std::borrow::Cow;

use crate::ast;
use crate::error::{Error, Result};
use crate::function::Function;
use crate::resolved::{self as r, Statement as S};
use crate::types::{Type, TypeParameterTree, TypeParameters};

use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::{DeferredErrors, ErrorPriority};
use crate::bigquery::statement_type::StatementCategory;
use column_walk::ColumnWalk;
use declared_field::{DeclaredField, declared_fields};
use option_values::OptionValueChecker;
use walk::{
    Contents, nodes_except_options, nodes_through_called_bodies, push_children_except_options,
};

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
}

pub(crate) fn validate(
    stmt: &mut r::Statement,
    context: Context<'_>,
    mut deferred: DeferredErrors,
) -> Result<()> {
    let mut values = OptionValueChecker::new(context.request_catalog);
    let outcome = rules(stmt, context, &mut deferred, &mut values);
    values.unsupported_after_a_skipped_value(outcome)
}

fn rules(
    stmt: &mut r::Statement,
    context: Context<'_>,
    deferred: &mut DeferredErrors,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let checking = Checking::of(stmt, context.options.stored_bodies);
    let checks_body = !checking.defers_body();
    let contents = Contents::of(stmt);
    // an option's value can hold a WITH of its own
    if contents.with || contents.option_or_hint {
        with_recursive::with_recursive_nesting_then_set_operation(stmt, checking, context.root)?;
    }
    if contents.sample {
        tablesample::reservoir_method(stmt)?;
    }
    deferred.report(ErrorPriority::DifferentialPrivacy)?;
    if contents.grouping_sets {
        grouping_sets::expansion_limits(stmt)?;
    }
    temporary_table::stored_body_temporary_table(stmt)?;
    if let S::CreateFunction(function) = stmt {
        routine::unsupported_function(function)?;
    }
    if context.uses.stored_body && checks_body {
        stored_body::read_stored_bodies(stmt, context.catalog)?;
    }
    hints::ddl_statement_hint(stmt)?;
    body_variable::stored_body_variable(stmt)?;
    if context.uses.measure_aggregate {
        measure_rewriter::unsupported_measure_use(stmt)?;
    }
    deferred.report(ErrorPriority::DmlFeature)?;
    dml_subquery::merge_clause_subqueries(stmt)?;
    dml::column_writes(stmt)?;
    deferred.report(ErrorPriority::GraphPathModeSimple)?;
    declaration(stmt, deferred, values)?;
    deferred.report(ErrorPriority::BuiltinTvf)?;
    if let S::CreateTable(create) = stmt {
        partition_by::clone_or_copy_partition_options(create)?;
    }
    if let Some(view) = view_base(stmt) {
        collation::view_columns(stmt, view)?;
    }
    if let S::CreateMaterializedView(view) = stmt {
        option_values::materialized_view_option_values(view)?;
        if let Some(catalog) = context.request_catalog {
            materialized_view::evaluate_options(view, catalog)?;
        }
    }
    if contents.user_defined_call && checks_body {
        composite_grouping::called_body_struct_grouping_key(stmt)?;
    }
    fields::ddl_field_names(declared_columns(stmt).unwrap_or_default())?;
    graph_measure::definitions(stmt)?;
    if contents.pivot {
        pivot::pivot_expression_restrictions(stmt)?;
    }
    if let S::CreateFunction(function) = stmt {
        routine::templated_aggregate_argument(function)?;
    }
    deferred.report(ErrorPriority::AggregateWhereInlining)?;
    if let S::CreateView(view) = stmt {
        option_values::unsupported_view_options(view)?;
    }
    if contents.match_recognize && checks_body {
        match_recognize::nested(stmt)?;
    }
    let stmt = &*stmt;
    let created = Created::of(stmt);
    let later = query_rules::first_query_violation(stmt, checking, context)?;
    if contents.option_or_hint && checking == Checking::Ordinary {
        hints::query_plan_hint(stmt)?;
    }
    if let Some(created) = created
        && matches!(stmt, S::CreateTableAsSelect(_) | S::LoadData(_))
    {
        cluster_by::repeated_column_of_a_query(created)?;
    }
    if contents.join_condition && (contents.subquery || contents.user_defined_call) && checks_body {
        join_predicate::subquery_in_a_join_predicate(stmt)?;
    }
    let simplified_query = || {
        if later.constant_argument || contents.full_join && checks_body {
            simplified::validate(stmt)?;
        }
        (later.unsupported_aggregate.as_deref()).map_or(Ok(()), |first| {
            unsupported_calls::unsupported_aggregate(stmt, first)
        })
    };
    let materialized_view = match stmt {
        S::CreateMaterializedView(view) => Some(view),
        _ => None,
    };
    if materialized_view.is_none() {
        if contents.sample && checks_body {
            tablesample::sampled_table_read_again(stmt)?;
        }
        simplified_query()?;
    }
    if later.encryption {
        encryption::validate(stmt, context.options)?;
    }
    fields::field_repeated_in_another_case(stmt)?;
    if let Some(view) = materialized_view {
        materialized_view::materialized_view_operations(view, context.catalog)?;
        simplified_query()?;
    }
    if let Some(created) = created.filter(|created| created.table.is_some()) {
        rounding_mode::rounding_mode_outside_numeric(created, values)?;
    }
    fields::reserved_field_name_then_column_default(stmt)?;
    deferred.report(ErrorPriority::AlteredFieldName)?;
    option_values::export_data_option_values(stmt, values)?;
    value_table::value_table_of_a_non_struct(stmt)?;
    fields::query_output_names(stmt)?;
    fields::published_names_repeating_in_another_case(stmt)?;
    labels::labels(stmt, values)?;
    option_values::kms_key_name(stmt, values)?;
    if let Some(created) = created {
        cluster_by::clustering_field_count_and_names(created)?;
        partition_by::partition_by_identity_column(created)?;
        cluster_by::unsupported_clustering_column(created)?;
    }
    deferred.report(ErrorPriority::PrimaryKeyName)?;
    deferred.report(ErrorPriority::AlteredPartitionOption)?;
    constraints::columns_of_keys(stmt)?;
    if let Some(view) = materialized_view
        && context.request_catalog.is_none()
    {
        materialized_view::non_incremental_definition_without_max_staleness(view)?;
    }
    Ok(())
}

/// The rules on what each kind of statement declares, which precede most of those on its query.
fn declaration(
    stmt: &mut r::Statement,
    deferred: &mut DeferredErrors,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    match stmt {
        S::CreateEntity(_) | S::AlterEntity(_) => entity::generic_statement(stmt),
        S::Drop(drop) if drop.object_type == "CONNECTION" => {
            connection_and_schema::connection_name(&drop.name_path)
        }
        S::Drop(_) => entity::generic_statement(stmt),
        S::CreateConnection(create) => connection_and_schema::created_connection(create),
        S::CreateExternalSchema(create) => connection_and_schema::created_external_schema(create),
        S::Undrop(undrop) => connection_and_schema::undropped_schema(undrop),
        S::CreatePropertyGraph(create) if create.is_temp => {
            reject("CREATE TEMP PROPERTY GRAPH is unsupported")
        }
        S::CreateSchema(schema) => {
            schema_options::created_option_values(&schema.option_list)?;
            schema_options::expirations_are_positive(&mut schema.option_list, values)?;
            collation::supported(&schema.collation_name)?;
            schema_options::expiration_labels_then_time_travel(&schema.option_list, true, values)
        }
        S::CreateFunction(function) => {
            deferred.report(ErrorPriority::RoutineOptionName)?;
            routine::temporary_or_aggregate_language(function)?;
            option_values::function_option_values(function)?;
            routine::stored_scalar_language(function)?;
            deferred.report(ErrorPriority::RoutineBody)?;
            routine::stored_function_determinism(function)
        }
        S::CreateTableFunction(function) => {
            deferred.report(ErrorPriority::RoutineOptionName)?;
            routine::table_function_query(function)?;
            option_values::constant_options(&function.option_list, OptionTarget::TableFunction)?;
            routine::declared_table_columns(function)
        }
        S::CreateExternalTable(create) => {
            external_table::default_collation(create)?;
            external_table::option_values(create, values)?;
            external_table::required_options(create, values)?;
            let columns = &create.base.column_definition_list;
            let mut walk = ColumnWalk::new(OptionTarget::ExternalTableColumn, values, deferred);
            walk.visible_columns(columns)?;
            external_table::declared_schema(create, values)
        }
        S::CreateSnapshotTable(snapshot) => {
            deferred.report(ErrorPriority::CloneOrCopyFromPartition)?;
            option_values::constant_options(&snapshot.option_list, OptionTarget::SnapshotTable)
        }
        S::CreateView(view) => {
            if view.base.recursive {
                return reject("CREATE RECURSIVE VIEW is not supported.");
            }
            if view.base.is_temp {
                return reject("CREATE TEMP VIEW is unsupported");
            }
            ColumnWalk::new(OptionTarget::ViewColumn, values, deferred)
                .annotated_columns(&view.base.column_definition_list)?;
            option_values::view_option_values(view)
        }
        S::CreateMaterializedView(view) if view.base.recursive => {
            reject("CREATE MATERIALIZED RECURSIVE VIEW is not supported.")
        }
        S::AlterTableSetOptions(alter) => {
            let options = &mut alter.option_list;
            option_values::altered_options(options, OptionTarget::AlterTableSetOptions, values)?;
            unsupported_format_option(options)
        }
        S::AlterObject(alter) => altered_object(alter, deferred, values),
        S::CreateIndex(create) => index::created_index(create, values),
        _ => {
            let Some(created) = Created::of(stmt) else {
                return Ok(());
            };
            partition_by::partition_by_expression(created)?;
            cluster_by::cluster_by_entries(created)?;
            let Some(table) = created.table else {
                return Ok(());
            };
            constraints::key_constraints(constraints::declared_keys(table), deferred)?;
            option_values::table_option_values(created, table, values)?;
            partition_by::partition_only_table_options(created, table)?;
            if table.connection.is_none() {
                unsupported_format_option(&table.option_list)?;
            }
            deferred.report(ErrorPriority::CloneOrCopyFromPartition)?;
            let (_, target) = created.option_targets();
            ColumnWalk::new(target, values, deferred).created_columns(stmt, table)?;
            if matches!(stmt, S::CreateTableAsSelect(_) | S::LoadData(_)) {
                column_walk::written_identity_column(table)?;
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
    if alter.object == r::AlterObject::Connection {
        connection_and_schema::connection_name(&alter.name_path)?;
    }
    constraints::key_constraints(constraints::added_keys(alter), deferred)?;
    option_values::altered_option_values(alter, values)?;
    alter::action_after_set_options(alter)?;
    if alter.object == r::AlterObject::Schema {
        return schema_options::altered_schema(&alter.alter_action_list, values);
    }
    deferred.report(ErrorPriority::AlteredIdentity)?;
    alter::conflicting_column_actions(alter)?;
    ColumnWalk::new(OptionTarget::Column, values, deferred).altered_columns(alter)?;
    alter::data_type_compatibility(alter)
}

/// The options of an Iceberg table that BigQuery names only to reject them.
fn unsupported_format_option(options: &[r::ResolvedOption]) -> Result<()> {
    let mut names = ["file_format", "table_format"].into_iter();
    let unsupported = names.find(|name| has_option(options, name));
    reject_if(unsupported.map(|name| format!("{name} is not supported")))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Checking {
    Ordinary,
    ViewBodyOnRead,
    FunctionBodyOnCall,
    Dml,
    Dcl,
}

impl Checking {
    fn of(stmt: &r::Statement, stored_bodies: crate::StoredBodies) -> Checking {
        let as_created = stored_bodies == crate::StoredBodies::AsCreated;
        match stmt {
            r::Statement::CreateView(_) if as_created => Checking::ViewBodyOnRead,
            r::Statement::CreateFunction(_) | r::Statement::CreateTableFunction(_)
                if as_created =>
            {
                Checking::FunctionBodyOnCall
            }
            _ => match stmt.category() {
                StatementCategory::Dml => Checking::Dml,
                StatementCategory::Dcl => Checking::Dcl,
                _ => Checking::Ordinary,
            },
        }
    }

    fn defers_body(self) -> bool {
        matches!(
            self,
            Checking::ViewBodyOnRead | Checking::FunctionBodyOnCall
        )
    }
}

fn view_base(stmt: &r::Statement) -> Option<&r::CreateViewBase> {
    match stmt {
        r::Statement::CreateView(view) => Some(&view.base),
        r::Statement::CreateMaterializedView(view) => Some(&view.base),
        _ => None,
    }
}

fn declared_columns(stmt: &r::Statement) -> Option<&[r::ColumnDefinition]> {
    match stmt {
        r::Statement::CreateExternalTable(create) => Some(&create.base.column_definition_list),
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

fn bare_called_name(function: &Function, alias: Option<u8>) -> Cow<'_, str> {
    match function.called_name(alias) {
        Cow::Borrowed(name) => Cow::Borrowed(crate::function::bare_function_name(name)),
        Cow::Owned(name) => Cow::Owned(crate::function::bare_function_name(&name).to_owned()),
    }
}

fn reject<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::bigquery_restriction(None, message))
}

/// As [`reject`], for what BigQuery reports as an invalid value.
fn reject_value<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::invalid_value(None, message))
}

fn reject_if(message: Option<impl Into<String>>) -> Result<()> {
    message.map_or(Ok(()), reject)
}

fn reject_value_if(message: Option<impl Into<String>>) -> Result<()> {
    message.map_or(Ok(()), reject_value)
}

fn calls_a_user_defined_function(expr: &r::Expr) -> bool {
    r::visit::Node::Expr(expr).descendants().any(|node| {
        matches!(node.as_expr(), Some(r::Expr::FunctionCall { function, .. })
            if matches!(function, Function::UserDefined(_)))
    })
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

#[cfg(test)]
mod tests {
    use crate::catalog::SimpleCatalog;

    #[test]
    fn a_materialized_view_reaches_the_rules_a_view_body_checked_on_read_skips() {
        for (body, message) in [
            (
                "SELECT 1 AS x FROM (SELECT 1 AS y) TABLESAMPLE BERNOULLI (10 PERCENT)",
                "Unsupported sampling method BERNOULLI for TABLESAMPLE.",
            ),
            (
                "SELECT 1 AS x FROM (SELECT 1 AS y) TABLESAMPLE SYSTEM (10 ROWS)",
                "Units for SYSTEM sampling must be PERCENT.",
            ),
            (
                "SELECT 1 AS x FROM (SELECT 'a' AS y) WHERE COLLATE(y, 'binary') = 'x'",
                "Collation 'binary' in collate function is not supported.",
            ),
        ] {
            let materialized = format!("CREATE MATERIALIZED VIEW m AS {body}");
            let error = crate::analyze(&materialized, &SimpleCatalog::new()).expect_err(
                "dry runs 2026-08-02 over sq_scratch.sweep, each `CREATE MATERIALIZED VIEW \
                 sq_scratch.mv AS <body>`: a materialized view body reaches post_resolver where \
                 a stored view body does not, because BigQuery evaluates it at creation",
            );
            assert_eq!(
                error.to_string(),
                message,
                "`{materialized}` answered {error:?}",
            );
            let plain = format!("CREATE VIEW m AS {body}");
            crate::analyze(&plain, &SimpleCatalog::new())
                .expect("a stored view body is exempt from every one of these");
        }
    }

    #[test]
    fn a_collated_output_column_is_rejected_in_both_view_kinds() {
        for head in ["CREATE VIEW", "CREATE MATERIALIZED VIEW"] {
            let sql = format!("{head} m AS SELECT COLLATE('a', 'binary') AS x");
            let error = crate::analyze(&sql, &SimpleCatalog::new()).expect_err(
                "dry runs 2026-08-02: `CREATE {MATERIALIZED ,}VIEW sq_scratch.<n> AS SELECT \
                 COLLATE(c_string, 'binary') AS a FROM sq_scratch.sweep` both answer the \
                 created-column sentence, not the collate-call one",
            );
            assert_eq!(
                error.to_string(),
                "Collation 'binary' is unsupported.",
                "`{sql}` answered {error:?}",
            );
        }
    }
}
