use crate::ascii::EqIgnoreCase as _;
mod aggregate;
mod aggregation_threshold;
mod alter;
mod analytic;
mod body_variable;
mod cluster_by;
mod collation;
mod column_default;
mod column_walk;
mod composite_grouping;
mod connection_and_schema;
mod constant_argument;
mod constraints;
mod dml;
mod dml_subquery;
mod encryption;
mod entity;
mod external_table;
mod fields;
mod graph_measure;
mod grouping_sets;
mod hints;
mod iceberg_options;
mod join_predicate;
mod labels;
mod liveness;
mod materialized_view;
mod measure_rewriter;
mod multilevel;
mod null_order;
mod option_values;
mod partition_by;
mod pivot;
mod query_rules;
mod rounding_mode;
mod routine_language;
mod routine_options;
mod schema_options;
mod set_operation;
mod stored_body;
mod table_function;
mod tablesample;
mod temporary_table;
mod unsupported_calls;
mod value_table;
mod view_kind;
mod walk;
mod with_recursive;

use std::borrow::Cow;

use crate::ast;
use crate::error::{Error, Result};
use crate::function::Function;
use crate::resolved as r;
use crate::types::{ParameterBound, Type, TypeParameterTree, TypeParameters};

use crate::bigquery::deferred_errors::{DeferredErrors, ErrorPriority};
use constraints::references_no_primary_key;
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

/// The labels, then the clustering rules of a table schema; a materialized view's definition
/// rules and field names come first. A table with a foreign key that does not reference the
/// referenced table's primary key reaches neither before that key's error.
fn labels_then_clustering(
    stmt: &r::Statement,
    checking: Checking,
    values: &mut option_values::OptionValueChecker<'_>,
) -> Result<()> {
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        labels::labels(stmt, values)?;
        cluster_by::cluster_by_field_count(stmt)?;
        cluster_by::repeated_column_of_a_schema(stmt)?;
        cluster_by::cluster_by_collation(stmt)?;
    }
    cluster_by::cluster_by_unsupported_types(stmt)
}

pub(crate) fn validate(
    stmt: &mut r::Statement,
    context: Context<'_>,
    mut deferred: DeferredErrors,
) -> Result<()> {
    deferred.report(ErrorPriority::PrivacyPolicyOption)?;
    deferred.report(ErrorPriority::DifferentialPrivacyOptionValue)?;
    routine_options::temporary_function_option(stmt)?;
    temporary_table::stored_body_reading_a_temporary_table(stmt)?;
    routine_language::unsupported_language(stmt)?;
    let checking = Checking::of(stmt, context.options.stored_bodies());
    if context.uses.stored_body && !checking.defers_body() {
        stored_body::read_stored_bodies(stmt, context.catalog)?;
    }
    hints::statement_hint_on_a_ddl_job(stmt)?;
    body_variable::variable_in_a_stored_body(stmt)?;
    entity::generic_statement(stmt)?;
    connection_and_schema::unsupported_modifier(stmt)?;
    option_values::connection_and_schema_option_values(stmt)?;
    connection_and_schema::undrop_snapshot(stmt)?;
    let contents = Contents::of(stmt);
    // an option's value can hold a WITH of its own
    if contents.with || contents.option_or_hint {
        with_recursive::with_recursive_nesting_then_set_operation(stmt, checking, context.root)?;
    }
    if context.uses.measure_aggregate {
        measure_rewriter::unsupported_measure_use(stmt)?;
    }
    deferred.report(ErrorPriority::MaterializedViewExplicitColumns)?;
    deferred.report(ErrorPriority::DdlValueTable)?;
    deferred.report(ErrorPriority::DmlFeature)?;
    dml_subquery::merge_clause_subqueries(stmt)?;
    dml::column_writes(stmt)?;
    if contents.sample {
        tablesample::tablesample_method(stmt, checking)?;
    }
    deferred.report(ErrorPriority::GraphPathModeSimple)?;
    view_kind::unsupported_view_kind(stmt)?;
    partition_by::partition_by_shape(stmt)?;
    alter::alter_object_mixed_actions(stmt)?;
    option_values::alter_schema_options(stmt)?;
    alter::alter_object_set_options_order(stmt)?;
    connection_and_schema::connection_name(stmt)?;
    connection_and_schema::required_option(stmt)?;
    cluster_by::cluster_by_unsupported_shapes(stmt)?;
    constraints::key_constraints(stmt)?;
    let mut values = option_values::OptionValueChecker::new(context.request_catalog);
    let outcome = rules_from_table_option_values(
        stmt,
        context,
        checking,
        &contents,
        &mut deferred,
        &mut values,
    );
    values.settle(outcome)
}

fn rules_from_table_option_values(
    stmt: &mut r::Statement,
    context: Context<'_>,
    checking: Checking,
    contents: &Contents,
    deferred: &mut DeferredErrors,
    values: &mut option_values::OptionValueChecker<'_>,
) -> Result<()> {
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        option_values::table_option_values(stmt, values)?;
        partition_by::partition_only_table_options(stmt)?;
    }
    deferred.report(ErrorPriority::RoutineOptionName)?;
    routine_language::temporary_function_language(stmt)?;
    routine_language::aggregate_or_table_function_language(stmt)?;
    table_function::duplicate_output_column(stmt)?;
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        external_table::default_collation(stmt)?;
        option_values::other_option_values(stmt, values)?;
        external_table::required_options(stmt, values)?;
    }
    schema_options::schema_expirations_are_positive(stmt, values)?;
    routine_language::scalar_function_language(stmt)?;
    deferred.report(ErrorPriority::RoutineBody)?;
    routine_language::stored_function_determinism(stmt)?;
    iceberg_options::file_format_and_table_format(stmt)?;
    deferred.report(ErrorPriority::CloneOrCopyFromPartition)?;
    option_values::snapshot_table_option_values(stmt)?;
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        column_walk::column_annotations(stmt, values)?;
        external_table::declared_schema(stmt, values)?;
    }
    option_values::view_option_values(stmt)?;
    deferred.report(ErrorPriority::BuiltinTvf)?;
    partition_by::clone_or_copy_partition_options(stmt)?;
    let creates_a_materialized_view = matches!(stmt, r::Statement::CreateMaterializedView(_));
    alter::alter_column_set_data_type_compatibility(stmt)?;
    collation::collation_name_of_a_schema_or_a_view_column(stmt)?;
    schema_options::schema_table_expiration_labels_then_time_travel(stmt, values)?;
    option_values::materialized_view_option_values(stmt)?;
    materialized_view::evaluate_options(stmt, context.request_catalog)?;
    if contents.user_defined_call && !checking.defers_body() {
        composite_grouping::struct_grouping_key_in_a_called_body(stmt)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        fields::ddl_field_names(stmt)?;
    }
    graph_measure::definitions(stmt)?;
    if contents.pivot {
        pivot::pivot_expression_restrictions(stmt)?;
    }
    aggregate::templated_aggregate_argument(stmt)?;
    deferred.report(ErrorPriority::AggregateWhereInlining)?;
    if contents.privacy_aggregate || contents.user_defined_call {
        aggregation_threshold::privacy_restrictions(stmt, checking, deferred)?;
    } else {
        deferred.report(ErrorPriority::DifferentialPrivacyFunction)?;
    }
    if contents.grouping_sets && checking != Checking::ForeignKeyWithoutPrimaryKey {
        grouping_sets::grouping_set_size_limits(stmt)?;
    }
    option_values::unsupported_view_options(stmt)?;
    let later = query_rules::first_query_violation(stmt, checking, context)?;
    if contents.option_or_hint
        && matches!(
            checking,
            Checking::Ordinary | Checking::ForeignKeyWithoutPrimaryKey
        )
    {
        hints::hint_kept_by_the_query_plan(stmt)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        cluster_by::repeated_column_of_a_query(stmt)?;
    }
    if contents.join_condition && contents.subquery && !checking.defers_body() {
        join_predicate::subquery_in_a_join_predicate(stmt)?;
    }
    if contents.sample && !checking.defers_body() && !creates_a_materialized_view {
        tablesample::sampled_table_read_again(stmt)?;
    }
    if later.constant_argument {
        constant_argument::validate(stmt)?;
    }
    reject_if(later.unsupported_aggregate)?;
    if later.encryption {
        encryption::validate(stmt, context.options)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        fields::field_repeated_in_another_case(stmt)?;
        rounding_mode::rounding_mode_outside_numeric(stmt, values)?;
        if !creates_a_materialized_view {
            fields::reserved_field_name_then_column_default(stmt)?;
        }
    }
    deferred.report(ErrorPriority::AlteredFieldName)?;
    option_values::export_data_option_values(stmt)?;
    value_table::value_table_of_a_non_struct(stmt)?;
    fields::query_output_names(stmt)?;
    fields::published_names_repeating_in_another_case(stmt)?;
    if !creates_a_materialized_view {
        labels_then_clustering(stmt, checking, values)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        constraints::primary_key_shape(stmt)?;
    }
    constraints::alter_foreign_key_references_self(stmt)?;
    materialized_view::materialized_view_operations(stmt, Some(context.catalog))?;
    if creates_a_materialized_view {
        fields::reserved_field_name_then_column_default(stmt)?;
        labels_then_clustering(stmt, checking, values)?;
    }
    if context.request_catalog.is_none() {
        materialized_view::non_incremental_definition_without_max_staleness(stmt)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Checking {
    Ordinary,
    ViewBodyOnRead,
    FunctionBodyOnCall,
    Dml,
    Dcl,
    ForeignKeyWithoutPrimaryKey,
}

/// The kind of job BigQuery runs a statement as. A statement that creates a table or a model
/// from a query runs as that query.
#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Ddl,
    Dml,
    Dcl,
    Other,
}

impl JobKind {
    /// The one exhaustive match over statements here, which places every new statement.
    fn of(stmt: &r::Statement) -> JobKind {
        match stmt {
            r::Statement::CreateTable(_)
            | r::Statement::CreateExternalTable(_)
            | r::Statement::CreateSnapshotTable(_)
            | r::Statement::CreateSchema(_)
            | r::Statement::CreateView(_)
            | r::Statement::CreateMaterializedView(_)
            | r::Statement::CreateFunction(_)
            | r::Statement::CreateTableFunction(_)
            | r::Statement::CreateProcedure(_)
            | r::Statement::CreatePropertyGraph(_)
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
            | r::Statement::AlterObject(_)
            | r::Statement::AlterTableSetOptions(_)
            | r::Statement::CreateConnection(_)
            | r::Statement::CreateExternalSchema(_)
            | r::Statement::Undrop(_) => JobKind::Ddl,
            r::Statement::Insert(_)
            | r::Statement::Delete(_)
            | r::Statement::Update(_)
            | r::Statement::Merge(_)
            | r::Statement::Truncate(_) => JobKind::Dml,
            r::Statement::Grant(_) | r::Statement::Revoke(_) => JobKind::Dcl,
            r::Statement::Query(_)
            | r::Statement::CreateTableAsSelect(_)
            | r::Statement::CreateModel(_)
            | r::Statement::ExportData(_)
            | r::Statement::ExportModel(_)
            | r::Statement::LoadData(_)
            | r::Statement::Assert(_)
            | r::Statement::Call(_)
            | r::Statement::Begin(_)
            | r::Statement::Commit(_)
            | r::Statement::Rollback(_) => JobKind::Other,
        }
    }
}

impl Checking {
    fn of(stmt: &r::Statement, stored_bodies: crate::StoredBodies) -> Checking {
        if created_table(stmt)
            .is_some_and(|table| table.foreign_key_list.iter().any(references_no_primary_key))
        {
            return Checking::ForeignKeyWithoutPrimaryKey;
        }
        let as_created = stored_bodies == crate::StoredBodies::AsCreated;
        match stmt {
            r::Statement::CreateView(_) if as_created => Checking::ViewBodyOnRead,
            r::Statement::CreateFunction(_) | r::Statement::CreateTableFunction(_)
                if as_created =>
            {
                Checking::FunctionBodyOnCall
            }
            _ => match JobKind::of(stmt) {
                JobKind::Dml => Checking::Dml,
                JobKind::Dcl => Checking::Dcl,
                JobKind::Ddl | JobKind::Other => Checking::Ordinary,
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
    match view_base(stmt) {
        Some(view) => Some(&view.column_definition_list),
        None => Some(&created_table(stmt)?.column_definition_list),
    }
}

/// A table or materialized view a statement creates.
#[derive(Clone, Copy)]
struct Created<'a> {
    declares_schema: bool,
    /// `None` for a materialized view.
    table: Option<&'a r::CreateTableBase>,
    partition_by_list: &'a [r::Expr],
    cluster_by_list: &'a [r::Expr],
}

impl<'a> Created<'a> {
    fn of(stmt: &'a r::Statement) -> Option<Self> {
        let (declares_schema, table, partition_by_list, cluster_by_list) = match stmt {
            r::Statement::CreateTable(create) => (
                true,
                Some(&create.base),
                &create.partition_by_list,
                &create.cluster_by_list,
            ),
            r::Statement::CreateTableAsSelect(create) => (
                false,
                Some(&create.base),
                &create.partition_by_list,
                &create.cluster_by_list,
            ),
            r::Statement::LoadData(load) => (
                true,
                Some(&load.base),
                &load.partition_by_list,
                &load.cluster_by_list,
            ),
            r::Statement::CreateMaterializedView(view) => {
                (false, None, &view.partition_by_list, &view.cluster_by_list)
            }
            _ => return None,
        };
        Some(Created {
            declares_schema,
            table,
            partition_by_list,
            cluster_by_list,
        })
    }

    fn pseudo_column_list(self) -> &'a [r::ResolvedColumn] {
        self.table.map_or(&[], |table| &table.pseudo_column_list)
    }
}

fn created_table(stmt: &r::Statement) -> Option<&r::CreateTableBase> {
    Created::of(stmt)?.table
}

fn bare_called_name(function: &Function, alias: Option<u8>) -> Cow<'_, str> {
    match function.called_name(alias) {
        Cow::Borrowed(name) => Cow::Borrowed(crate::function::bare_function_name(name)),
        Cow::Owned(name) => Cow::Owned(crate::function::bare_function_name(&name).to_owned()),
    }
}

fn reject<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::product_restriction(None, message))
}

fn reject_if(message: Option<impl Into<String>>) -> Result<()> {
    message.map_or(Ok(()), reject)
}

fn set_options_list(action: &r::AlterAction) -> Option<&[r::ResolvedOption]> {
    match action {
        r::AlterAction::SetOptions { option_list } => Some(option_list),
        _ => None,
    }
}

fn has_option(options: &[r::ResolvedOption], name: &str) -> bool {
    named_option(options, name).is_some()
}

/// The first option in `options` named `name`, matched case-insensitively.
fn named_option<'o>(options: &'o [r::ResolvedOption], name: &str) -> Option<&'o r::ResolvedOption> {
    options
        .iter()
        .find(|option| option.name.eq_ignore_case(name))
}

fn any_list_has_option(lists: &[&[r::ResolvedOption]], name: &str) -> bool {
    lists.iter().any(|list| has_option(list, name))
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
