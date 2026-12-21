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
mod namespace;
mod null_order;
mod option_constant_expression;
mod partition_by;
mod pivot;
mod pre_order;
mod query_rules;
mod rejected_calls;
mod rounding_mode;
mod routine_language;
mod routine_options;
mod schema_option_values;
mod set_operation;
mod stored_body;
mod table_function;
mod tablesample;
mod temporary_table;
mod value_table;
mod view_kind;
mod with_recursive;

use std::borrow::Cow;

use crate::error::{Error, Result};
use crate::function::Function;
use crate::resolved as r;
use crate::types::{ParameterBound, Type, TypeParameterTree, TypeParameters};

use crate::bigquery::ddl_option::OptionSite;
use crate::bigquery::rejection_priority::{CollectedRejections, RejectionPriority};
use constraints::references_no_primary_key;
use pre_order::{Following, Nodes, nodes_except_options, push_children_except_options};

#[derive(Clone, Copy)]
pub(crate) struct ResolverFacts<'a> {
    pub(crate) stored_body_catalog: Option<&'a dyn crate::catalog::Catalog>,
    pub(crate) stored_bodies: crate::StoredBodies,
    pub(crate) with_recursive_placed: bool,
    pub(crate) resolves_measure_aggregate: bool,
}

/// The labels, then the clustering rules of a table schema; a materialized view's definition
/// rules and field names come first. A table with a foreign key that does not reference the
/// referenced table's primary key reaches neither before that key's rejection.
fn labels_then_clustering(
    stmt: &r::Statement,
    checking: Checking,
    values: &mut option_constant_expression::OptionValueChecker<'_>,
) -> Result<()> {
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        labels::labels(stmt, values)?;
        cluster_by::cluster_by_field_count(stmt)?;
        cluster_by::a_schema_clustering_repeat(stmt)?;
        cluster_by::cluster_by_collation(stmt)?;
    }
    cluster_by::cluster_by_unsupported_types(stmt)
}

pub(crate) fn validate(
    stmt: &mut r::Statement,
    mut collected: CollectedRejections,
    facts: ResolverFacts<'_>,
    options: &crate::AnalyzeOptions,
    folded_script: bool,
    request_catalog: Option<&dyn crate::Catalog>,
    catalog: &dyn crate::Catalog,
) -> Result<()> {
    collected.raise_at(RejectionPriority::PrivacyPolicyOption)?;
    collected.raise_at(RejectionPriority::DifferentialPrivacyOptionValue)?;
    routine_options::temporary_function_option(stmt)?;
    temporary_table::stored_body_reading_a_temporary_table(stmt)?;
    routine_language::unsupported_language(stmt)?;
    let checking = Checking::of(stmt, facts.stored_bodies);
    if !checking.defers_body() {
        stored_body::read_stored_bodies(stmt, facts.stored_body_catalog)?;
    }
    hints::statement_hint_on_a_ddl_job(stmt)?;
    body_variable::variable_in_a_stored_body(stmt)?;
    entity::rejected_verb(stmt)?;
    entity::rejected_modifier(stmt)?;
    namespace::rejected_statement(stmt)?;
    option_constant_expression::entity_option_values(stmt)?;
    option_constant_expression::namespace_option_values(stmt)?;
    namespace::undrop_snapshot(stmt)?;
    entity::single_action_alter(stmt)?;
    entity::rejected_name(stmt)?;
    with_recursive::with_recursive_nesting_then_set_operation(
        stmt,
        checking,
        facts.with_recursive_placed,
    )?;
    if facts.resolves_measure_aggregate {
        measure_rewriter::rejected_shape(stmt)?;
    }
    collected.raise_at(RejectionPriority::MaterializedViewExplicitColumns)?;
    collected.raise_at(RejectionPriority::DdlValueTable)?;
    collected.raise_at(RejectionPriority::DmlSurface)?;
    dml_subquery::merge_clause_subqueries(stmt)?;
    dml::column_writes(stmt)?;
    tablesample::tablesample_method(stmt, checking)?;
    collected.raise_at(RejectionPriority::GraphPathModeSimple)?;
    view_kind::rejected_view_kind(stmt)?;
    partition_by::partition_by_shape(stmt)?;
    alter::alter_object_mixed_actions(stmt)?;
    option_constant_expression::alter_schema_options(stmt)?;
    alter::alter_object_set_options_order(stmt)?;
    namespace::unplaceable_connection_name(stmt)?;
    namespace::required_option(stmt)?;
    cluster_by::cluster_by_unsupported_shapes(stmt)?;
    constraints::key_constraints(stmt)?;
    let mut values = option_constant_expression::OptionValueChecker::new(request_catalog);
    let outcome = rules_from_table_option_values(
        stmt,
        checking,
        &mut collected,
        options,
        folded_script,
        catalog,
        &mut values,
    );
    values.settle(outcome)
}

fn rules_from_table_option_values(
    stmt: &mut r::Statement,
    checking: Checking,
    collected: &mut CollectedRejections,
    options: &crate::AnalyzeOptions,
    folded_script: bool,
    catalog: &dyn crate::Catalog,
    values: &mut option_constant_expression::OptionValueChecker<'_>,
) -> Result<()> {
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        option_constant_expression::table_option_values(stmt, values)?;
        partition_by::partition_only_table_options(stmt)?;
    }
    collected.raise_at(RejectionPriority::RoutineOptionName)?;
    routine_language::temporary_function_language(stmt)?;
    routine_language::language_rejected_before_option_values(stmt)?;
    table_function::duplicate_output_column(stmt)?;
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        external_table::default_collation(stmt)?;
        option_constant_expression::option_values(stmt, values)?;
        external_table::required_options(stmt, values)?;
    }
    schema_option_values::schema_expirations_are_positive(stmt, values)?;
    routine_language::language_rejected_after_option_values(stmt)?;
    collected.raise_at(RejectionPriority::RoutineBody)?;
    routine_language::stored_function_determinism(stmt)?;
    iceberg_options::file_format_and_table_format(stmt)?;
    collected.raise_at(RejectionPriority::CloneOrCopyFromPartition)?;
    option_constant_expression::snapshot_table_option_values(stmt)?;
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        column_walk::first_rejected_column(stmt, values)?;
        external_table::declared_schema(stmt, values)?;
    }
    let request_catalog = values.request_catalog();
    option_constant_expression::view_option_values(stmt)?;
    collected.raise_at(RejectionPriority::BuiltinTvf)?;
    partition_by::clone_or_copy_partition_options(stmt)?;
    let creates_a_materialized_view = matches!(stmt, r::Statement::CreateMaterializedView(_));
    alter::alter_column_set_data_type_compatibility(stmt)?;
    collation::collation_name_of_a_schema_or_a_view_column(stmt)?;
    schema_option_values::schema_table_expiration_labels_then_time_travel(stmt, values)?;
    option_constant_expression::materialized_view_option_values(stmt)?;
    materialized_view::evaluate_options(stmt, request_catalog)?;
    let following = if checking.defers_body() {
        Following::NoCall
    } else {
        Following::EveryCall
    };
    let mut nodes = Nodes::of(stmt, following);
    composite_grouping::struct_grouping_key_in_a_called_body(&nodes)?;
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        fields::ddl_field_names(stmt)?;
    }
    graph_measure::definitions(&nodes)?;
    pivot::pivot_expression_restrictions(&nodes)?;
    aggregate::templated_aggregate_argument(stmt)?;
    collected.raise_at(RejectionPriority::AggregateWhereInlining)?;
    aggregation_threshold::privacy_restrictions(&nodes, checking, collected)?;
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        grouping_sets::grouping_set_size_limits(&nodes)?;
    }
    constraints::view_option_list(stmt)?;
    let checks_encryption = query_rules::first_query_violation(
        stmt,
        nodes.take_buffers(),
        following,
        checking,
        folded_script,
        options,
    )?;
    if checking == Checking::Ordinary || checking == Checking::ForeignKeyWithoutPrimaryKey {
        hints::hint_kept_by_the_query_plan(stmt)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        cluster_by::a_query_clustering_repeat(stmt)?;
    }
    if !checking.defers_body() {
        join_predicate::subquery_in_a_join_predicate(stmt)?;
    }
    if checks_encryption {
        encryption::validate(stmt, &nodes, options)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        fields::field_repeated_in_another_case(stmt)?;
        rounding_mode::rounding_mode_outside_numeric(stmt, values)?;
        if !creates_a_materialized_view {
            fields::reserved_field_name_then_column_default(stmt)?;
        }
    }
    collected.raise_at(RejectionPriority::AlteredFieldName)?;
    value_table::query_value_table_element_type(stmt)?;
    fields::query_output_names(stmt)?;
    fields::published_names_repeating_in_another_case(stmt)?;
    if !creates_a_materialized_view {
        labels_then_clustering(stmt, checking, values)?;
    }
    if checking != Checking::ForeignKeyWithoutPrimaryKey {
        constraints::primary_key_shape(stmt)?;
    }
    constraints::alter_foreign_key_references_self(stmt)?;
    materialized_view::materialized_view_operations(stmt, Some(catalog))?;
    if creates_a_materialized_view {
        fields::reserved_field_name_then_column_default(stmt)?;
        labels_then_clustering(stmt, checking, values)?;
    }
    if request_catalog.is_none() {
        materialized_view::non_incremental_definition_without_max_staleness(stmt)?;
    }
    option_constant_expression::export_data_option_values(stmt)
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

impl Checking {
    fn of(stmt: &r::Statement, stored_bodies: crate::StoredBodies) -> Checking {
        if TableCreation::of(stmt)
            .is_some_and(|table| has_a_foreign_key_without_primary_key(table.base()))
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
            r::Statement::Insert(_)
            | r::Statement::Delete(_)
            | r::Statement::Update(_)
            | r::Statement::Merge(_)
            | r::Statement::Truncate(_) => Checking::Dml,
            r::Statement::Grant(_) | r::Statement::Revoke(_) => Checking::Dcl,
            r::Statement::Query(_)
            | r::Statement::CreateView(_)
            | r::Statement::CreateFunction(_)
            | r::Statement::CreateTableFunction(_)
            | r::Statement::CreateTable(_)
            | r::Statement::CreateTableAsSelect(_)
            | r::Statement::LoadData(_)
            | r::Statement::CreateMaterializedView(_)
            | r::Statement::CreateExternalTable(_)
            | r::Statement::CreateModel(_)
            | r::Statement::CreateSchema(_)
            | r::Statement::CreateProcedure(_)
            | r::Statement::CreateRowAccessPolicy(_)
            | r::Statement::Drop(_)
            | r::Statement::DropFunction(_)
            | r::Statement::DropTableFunction(_)
            | r::Statement::DropMaterializedView(_)
            | r::Statement::CreateSnapshotTable(_)
            | r::Statement::DropSnapshotTable(_)
            | r::Statement::DropRowAccessPolicy(_)
            | r::Statement::CreateEntity(_)
            | r::Statement::AlterEntity(_)
            | r::Statement::CreateIndex(_)
            | r::Statement::AlterIndex(_)
            | r::Statement::DropIndex(_)
            | r::Statement::ExportData(_)
            | r::Statement::ExportModel(_)
            | r::Statement::CreateConnection(_)
            | r::Statement::CreateExternalSchema(_)
            | r::Statement::Undrop(_)
            | r::Statement::AlterObject(_)
            | r::Statement::AlterTableSetOptions(_)
            | r::Statement::CreatePropertyGraph(_)
            | r::Statement::Assert(_)
            | r::Statement::Call(_)
            | r::Statement::Begin(_)
            | r::Statement::Commit(_)
            | r::Statement::Rollback(_) => Checking::Ordinary,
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
        r::Statement::Query(_)
        | r::Statement::Insert(_)
        | r::Statement::Delete(_)
        | r::Statement::Update(_)
        | r::Statement::Merge(_)
        | r::Statement::Truncate(_)
        | r::Statement::CreateTable(_)
        | r::Statement::CreateTableAsSelect(_)
        | r::Statement::CreateExternalTable(_)
        | r::Statement::CreateModel(_)
        | r::Statement::CreateSchema(_)
        | r::Statement::CreateFunction(_)
        | r::Statement::CreateTableFunction(_)
        | r::Statement::CreateProcedure(_)
        | r::Statement::CreateRowAccessPolicy(_)
        | r::Statement::Drop(_)
        | r::Statement::DropFunction(_)
        | r::Statement::DropTableFunction(_)
        | r::Statement::DropMaterializedView(_)
        | r::Statement::CreateSnapshotTable(_)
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
        | r::Statement::AlterObject(_)
        | r::Statement::AlterTableSetOptions(_)
        | r::Statement::CreatePropertyGraph(_)
        | r::Statement::Grant(_)
        | r::Statement::Revoke(_)
        | r::Statement::Assert(_)
        | r::Statement::Call(_)
        | r::Statement::Begin(_)
        | r::Statement::Commit(_)
        | r::Statement::Rollback(_) => None,
    }
}

fn declared_columns(stmt: &r::Statement) -> Option<&[r::ColumnDefinition]> {
    match view_base(stmt) {
        Some(view) => Some(&view.column_definition_list),
        None => Some(&TableCreation::of(stmt)?.base().column_definition_list),
    }
}

#[derive(Clone, Copy)]
enum TableCreation<'a> {
    Schema(&'a r::CreateTableStmt),
    Query(&'a r::CreateTableAsSelectStmt),
    Load(&'a r::LoadDataStmt),
}

impl<'a> TableCreation<'a> {
    fn of(stmt: &'a r::Statement) -> Option<Self> {
        match stmt {
            r::Statement::CreateTable(c) => Some(TableCreation::Schema(c)),
            r::Statement::CreateTableAsSelect(c) => Some(TableCreation::Query(c)),
            r::Statement::LoadData(c) => Some(TableCreation::Load(c)),
            r::Statement::Query(_)
            | r::Statement::Insert(_)
            | r::Statement::Delete(_)
            | r::Statement::Update(_)
            | r::Statement::Merge(_)
            | r::Statement::Truncate(_)
            | r::Statement::ExportData(_)
            | r::Statement::ExportModel(_)
            | r::Statement::CreateConnection(_)
            | r::Statement::CreateExternalSchema(_)
            | r::Statement::Undrop(_)
            | r::Statement::CreateExternalTable(_)
            | r::Statement::CreateModel(_)
            | r::Statement::CreateView(_)
            | r::Statement::CreateMaterializedView(_)
            | r::Statement::CreateSchema(_)
            | r::Statement::CreateRowAccessPolicy(_)
            | r::Statement::Drop(_)
            | r::Statement::DropFunction(_)
            | r::Statement::DropTableFunction(_)
            | r::Statement::DropMaterializedView(_)
            | r::Statement::CreateSnapshotTable(_)
            | r::Statement::DropSnapshotTable(_)
            | r::Statement::DropRowAccessPolicy(_)
            | r::Statement::CreateEntity(_)
            | r::Statement::AlterEntity(_)
            | r::Statement::CreateIndex(_)
            | r::Statement::AlterIndex(_)
            | r::Statement::DropIndex(_)
            | r::Statement::AlterObject(_)
            | r::Statement::AlterTableSetOptions(_)
            | r::Statement::CreateFunction(_)
            | r::Statement::CreateTableFunction(_)
            | r::Statement::CreateProcedure(_)
            | r::Statement::CreatePropertyGraph(_)
            | r::Statement::Grant(_)
            | r::Statement::Revoke(_)
            | r::Statement::Assert(_)
            | r::Statement::Call(_)
            | r::Statement::Begin(_)
            | r::Statement::Commit(_)
            | r::Statement::Rollback(_) => None,
        }
    }

    fn base(self) -> &'a r::CreateTableBase {
        match self {
            TableCreation::Schema(c) => &c.base,
            TableCreation::Query(c) => &c.base,
            TableCreation::Load(c) => &c.base,
        }
    }

    fn partition_by_list(self) -> &'a [r::Expr] {
        match self {
            TableCreation::Schema(c) => &c.partition_by_list,
            TableCreation::Query(c) => &c.partition_by_list,
            TableCreation::Load(c) => &c.partition_by_list,
        }
    }

    fn cluster_by_list(self) -> &'a [r::Expr] {
        match self {
            TableCreation::Schema(c) => &c.cluster_by_list,
            TableCreation::Query(c) => &c.cluster_by_list,
            TableCreation::Load(c) => &c.cluster_by_list,
        }
    }

    fn option_list_site(self) -> ListSite<'a> {
        match self {
            TableCreation::Schema(_) | TableCreation::Query(_) => ListSite::Table,
            TableCreation::Load(_) => ListSite::LoadDataTable,
        }
    }

    fn clone_or_copy_source(self) -> Option<&'a r::TableScan> {
        let TableCreation::Schema(stmt) = self else {
            return None;
        };
        let scan = stmt.clone_from.as_deref().or(stmt.copy_from.as_deref())?;
        match scan {
            r::Scan::Table(scan) => Some(scan),
            r::Scan::Filter(filter) => match &*filter.input {
                r::Scan::Table(scan) => Some(scan),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum PartitionedCreation<'a> {
    Table(TableCreation<'a>),
    MaterializedView(&'a r::CreateMaterializedViewStmt),
}

impl<'a> PartitionedCreation<'a> {
    fn of(stmt: &'a r::Statement) -> Option<Self> {
        if let r::Statement::CreateMaterializedView(view) = stmt {
            return Some(PartitionedCreation::MaterializedView(view));
        }
        TableCreation::of(stmt).map(PartitionedCreation::Table)
    }

    fn partition_by_list(self) -> &'a [r::Expr] {
        match self {
            PartitionedCreation::Table(table) => table.partition_by_list(),
            PartitionedCreation::MaterializedView(view) => &view.partition_by_list,
        }
    }

    fn cluster_by_list(self) -> &'a [r::Expr] {
        match self {
            PartitionedCreation::Table(table) => table.cluster_by_list(),
            PartitionedCreation::MaterializedView(view) => &view.cluster_by_list,
        }
    }

    fn pseudo_column_list(self) -> &'a [r::ResolvedColumn] {
        match self {
            PartitionedCreation::Table(table) => &table.base().pseudo_column_list,
            PartitionedCreation::MaterializedView(_) => &[],
        }
    }
}

enum ListSite<'a> {
    Table,
    AlterTable,
    LoadDataTable,
    SnapshotTable,
    ExternalTable,
    View,
    MaterializedView,
    AlterMaterializedView,
    Schema,
    AlterSchema,
    Namespace(crate::bigquery::namespace::Namespace),
    Function(&'a str),
    TableFunction,
    Field(&'a str),
    LoadDataField(&'a str),
    ExternalTableField(&'a str),
    AlterColumn,
}

impl ListSite<'_> {
    fn describe(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            ListSite::Table | ListSite::AlterTable | ListSite::LoadDataTable | ListSite::View => {
                "table OPTIONS"
            }
            ListSite::SnapshotTable => "snapshot table OPTIONS",
            ListSite::ExternalTable => "external table OPTIONS",
            ListSite::MaterializedView | ListSite::AlterMaterializedView => {
                "materialized view OPTIONS"
            }
            ListSite::Schema | ListSite::AlterSchema => "schema OPTIONS",
            ListSite::Namespace(namespace) => {
                return Cow::Owned(format!("{} OPTIONS", namespace.option_list_noun()));
            }
            ListSite::Function(_) => "function OPTIONS",
            ListSite::TableFunction => "table valued function OPTIONS",
            ListSite::Field(path)
            | ListSite::LoadDataField(path)
            | ListSite::ExternalTableField(path) => {
                return Cow::Owned(crate::bigquery::option_setting::options_for_field(path));
            }
            ListSite::AlterColumn => "ALTER COLUMN options",
        })
    }

    fn option_site(&self) -> Option<OptionSite> {
        Some(match self {
            ListSite::Table => OptionSite::Table,
            ListSite::AlterTable => OptionSite::AlterTableSetOptions,
            ListSite::LoadDataTable => OptionSite::LoadDataTable,
            ListSite::SnapshotTable => OptionSite::SnapshotTable,
            ListSite::ExternalTable => OptionSite::ExternalTable,
            ListSite::View => OptionSite::View,
            ListSite::MaterializedView => OptionSite::MaterializedView,
            ListSite::AlterMaterializedView => OptionSite::AlterMaterializedView,
            ListSite::Schema | ListSite::AlterSchema => OptionSite::Schema,
            ListSite::Namespace(namespace) => namespace.option_site(),
            ListSite::Function(_) => OptionSite::Function,
            ListSite::TableFunction => OptionSite::TableFunction,
            ListSite::Field(_)
            | ListSite::LoadDataField(_)
            | ListSite::ExternalTableField(_)
            | ListSite::AlterColumn => return None,
        })
    }
}

fn bare_echoed_name(written_alias: r::WrittenAlias, function: &Function) -> Cow<'_, str> {
    match written_alias.echoed_name(function) {
        Cow::Borrowed(name) => Cow::Borrowed(crate::function::bare_function_name(name)),
        Cow::Owned(name) => Cow::Owned(crate::function::bare_function_name(&name).to_owned()),
    }
}

fn reject<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::product_restriction(None, message))
}

fn set_options_list(action: &r::AlterAction) -> Option<&[r::ResolvedOption]> {
    match action {
        r::AlterAction::SetOptions { option_list } => Some(option_list),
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
        | r::AlterAction::AlterColumnDropGenerated { .. }
        | r::AlterAction::AlterColumnDropDefault { .. }
        | r::AlterAction::AlterColumnSetDefault(_)
        | r::AlterAction::AlterColumnSetDataType(_)
        | r::AlterAction::Rebuild => None,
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

fn rejected_at_site(site: &ListSite, name: &str, written: &str) -> Option<OptionNameRejection> {
    let (rejected, timing) = match site {
        ListSite::Table | ListSite::AlterTable => (
            REJECTED_AT_A_TABLE.contains(&name),
            OptionNameRejectionTiming::BeforeValue,
        ),
        ListSite::LoadDataTable => (
            REJECTED_AT_A_TABLE.contains(&name) || names_a_from_files_option(name),
            OptionNameRejectionTiming::BeforeValue,
        ),
        ListSite::View => (
            name == "use_longest_match",
            OptionNameRejectionTiming::Deferred,
        ),
        ListSite::Field(_) | ListSite::LoadDataField(_) if name == "asynchronous" => {
            return Some(OptionNameRejection {
                message: "asynchronous option is only supported for generated columns.".to_string(),
                timing: OptionNameRejectionTiming::AfterValue,
            });
        }
        ListSite::Field(_) => (
            REJECTED_AT_A_COLUMN.contains(&name),
            OptionNameRejectionTiming::BeforeValue,
        ),
        ListSite::LoadDataField(_) => (
            REJECTED_AT_A_COLUMN.contains(&name) || names_a_from_files_option(name),
            OptionNameRejectionTiming::BeforeValue,
        ),
        // The resolver admits the external table's own option names here, and BigQuery
        // rejects every one of them but `description` on a column.
        ListSite::ExternalTableField(_) => (
            name != "description",
            OptionNameRejectionTiming::BeforeValue,
        ),
        ListSite::Schema
        | ListSite::SnapshotTable
        | ListSite::ExternalTable
        | ListSite::MaterializedView
        | ListSite::AlterMaterializedView
        | ListSite::Namespace(_) => (
            name == "use_longest_match",
            OptionNameRejectionTiming::BeforeValue,
        ),
        ListSite::AlterSchema
        | ListSite::Function(_)
        | ListSite::TableFunction
        | ListSite::AlterColumn => (false, OptionNameRejectionTiming::BeforeValue),
    };
    rejected.then(|| OptionNameRejection {
        message: format!("Unsupported option '{written}' in {}", site.describe()),
        timing,
    })
}

fn names_a_from_files_option(name: &str) -> bool {
    crate::bigquery::ddl_option::lookup(OptionSite::LoadDataFromFiles, name).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionNameRejectionTiming {
    BeforeValue,
    AfterValue,
    Deferred,
}

struct OptionNameRejection {
    message: String,
    timing: OptionNameRejectionTiming,
}

const REJECTED_AT_A_TABLE: [&str; 2] = ["asynchronous", "use_longest_match"];

const REJECTED_AT_A_COLUMN: [&str; 15] = [
    "default_rounding_mode",
    "enable_change_history",
    "enable_fine_grained_mutations",
    "expiration_timestamp",
    "file_format",
    "friendly_name",
    "kms_key_name",
    "labels",
    "max_staleness",
    "partition_expiration_days",
    "require_partition_filter",
    "storage_uri",
    "table_format",
    "tags",
    "use_longest_match",
];

fn has_a_foreign_key_without_primary_key(base: &r::CreateTableBase) -> bool {
    base.foreign_key_list.iter().any(references_no_primary_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bigquery::ddl_option::{OptionSite, lookup};
    use crate::catalog::SimpleCatalog;

    #[test]
    fn a_materialized_view_reaches_the_rules_a_view_body_checked_on_read_skips() {
        for (body, rejection) in [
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
                rejection,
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

    #[test]
    fn every_rejected_name_is_one_the_resolver_admits_at_that_site() {
        for (site, names) in [
            (OptionSite::Table, &REJECTED_AT_A_TABLE[..]),
            (OptionSite::AlterTableSetOptions, &REJECTED_AT_A_TABLE[..]),
            (OptionSite::LoadDataTable, &REJECTED_AT_A_TABLE[..]),
            (OptionSite::View, &["use_longest_match"][..]),
            (OptionSite::MaterializedView, &["use_longest_match"][..]),
            (
                OptionSite::AlterMaterializedView,
                &["use_longest_match"][..],
            ),
            (
                OptionSite::Schema,
                &[
                    "use_longest_match",
                    "failover_reservation",
                    "primary_replica",
                    "replica_kms_key",
                ][..],
            ),
            (OptionSite::Column, &REJECTED_AT_A_COLUMN[..]),
            (OptionSite::Column, &["asynchronous"][..]),
            (OptionSite::LoadDataColumn, &REJECTED_AT_A_COLUMN[..]),
            (OptionSite::LoadDataColumn, &["asynchronous"][..]),
        ] {
            for name in names {
                assert!(
                    lookup(site, name).is_some(),
                    "`{name}` is rejected at {site:?} by post_resolver but the resolver \
                     never admits it there",
                );
            }
        }
    }
}
