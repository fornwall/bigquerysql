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
mod fields;
mod graph_measure;
mod grouping_sets;
mod hints;
mod iceberg_options;
mod join_predicate;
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
mod primary_key;
mod refused_calls;
mod routine_language;
mod routine_options;
mod schema_option_values;
mod stored_body;
mod table_function;
mod tablesample;
mod temporary_table;
mod text_analysis;
mod value_table;
mod with_recursive;

use std::borrow::Cow;

use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{ParameterBound, Type, TypeParameterTree, TypeParameters};

use crate::product::ddl_option::OptionSite;
use crate::product::rejection_priority::{CollectedRejections, RejectionPriority};
use constraints::is_unanswered;
use pre_order::{Following, Nodes, nodes_a_rule_reads, push_children_a_rule_reads};

#[derive(Clone, Copy)]
pub(crate) struct StatementReads<'a> {
    pub(crate) stored_body_catalog: Option<&'a dyn crate::catalog::Catalog>,
    pub(crate) stored_bodies: crate::StoredBodies,
    pub(crate) with_recursive_placed: bool,
    pub(crate) resolves_the_measure_aggregate: bool,
}

pub(crate) fn validate(
    stmt: &mut r::Statement,
    mut collected: CollectedRejections,
    reads: StatementReads<'_>,
    options: &crate::AnalyzeOptions,
    folded_script: bool,
    request_catalog: Option<&dyn crate::Catalog>,
    catalog: &dyn crate::Catalog,
) -> Result<()> {
    collected.raise_at(RejectionPriority::PrivacyPolicyOption)?;
    collected.raise_at(RejectionPriority::DifferentialPrivacyOptionValue)?;
    routine_options::a_temporary_function_option(stmt)?;
    if creates_a_temporary_view(stmt) {
        return Ok(());
    }
    temporary_table::a_stored_body_reading_a_temporary_table(stmt)?;
    routine_language::a_language_not_modelled(stmt)?;
    let checking = Checking::of(stmt, reads.stored_bodies);
    if !checking.defers_a_body() {
        stored_body::a_stored_body_the_statement_reads(stmt, reads.stored_body_catalog)?;
    }
    hints::a_statement_hint_on_a_ddl_job(stmt)?;
    body_variable::variable_in_a_stored_body(stmt)?;
    entity::a_generic_entity_verb_the_service_refuses(stmt)?;
    entity::a_generic_entity_modifier_the_service_refuses(stmt)?;
    namespace::a_namespace_statement_the_service_refuses(stmt)?;
    option_constant_expression::entity_option_values(stmt)?;
    option_constant_expression::namespace_option_values(stmt)?;
    namespace::an_undrop_snapshot_the_service_cannot_evaluate(stmt)?;
    entity::an_alter_the_entity_grammar_takes_only_one_action_for(stmt)?;
    entity::a_generic_entity_name_the_service_refuses(stmt)?;
    with_recursive::with_recursive_nesting_then_set_operation(
        stmt,
        checking,
        reads.with_recursive_placed,
    )?;
    if reads.resolves_the_measure_aggregate {
        measure_rewriter::a_shape_the_measure_rewriter_refuses(stmt)?;
    }
    collected.raise_at(RejectionPriority::MaterializedViewExplicitColumns)?;
    collected.raise_at(RejectionPriority::DdlValueTable)?;
    collected.raise_at(RejectionPriority::DmlSurface)?;
    dml_subquery::merge_clause_subqueries(stmt)?;
    dml::column_writes(stmt)?;
    tablesample::tablesample_method(stmt, checking)?;
    collected.raise_at(RejectionPriority::GraphPathModeSimple)?;
    partition_by::partition_by_shape(stmt)?;
    alter::alter_object_mixed_actions(stmt)?;
    option_constant_expression::alter_schema_options(stmt)?;
    alter::alter_object_set_options_order(stmt)?;
    namespace::a_connection_name_the_service_cannot_place(stmt)?;
    namespace::a_namespace_option_the_service_requires(stmt)?;
    cluster_by::cluster_by_unsupported_shapes(stmt)?;
    constraints::key_constraints(stmt)?;
    let mut values = option_constant_expression::OptionValueJudge::new(request_catalog);
    let outcome = the_rules_from_the_table_option_values(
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

fn the_rules_from_the_table_option_values(
    stmt: &mut r::Statement,
    checking: Checking,
    collected: &mut CollectedRejections,
    options: &crate::AnalyzeOptions,
    folded_script: bool,
    catalog: &dyn crate::Catalog,
    values: &mut option_constant_expression::OptionValueJudge<'_>,
) -> Result<()> {
    if checking != Checking::UnansweredForeignKey {
        option_constant_expression::table_option_values(stmt, values)?;
        partition_by::partition_only_table_options(stmt)?;
    }
    collected.raise_at(RejectionPriority::RoutineOptionName)?;
    routine_language::a_temporary_function_language(stmt)?;
    routine_language::a_language_refused_before_option_values(stmt)?;
    table_function::a_duplicate_output_column(stmt)?;
    if checking != Checking::UnansweredForeignKey {
        option_constant_expression::option_values(stmt)?;
    }
    schema_option_values::schema_expirations_are_positive(stmt, values)?;
    routine_language::a_language_refused_after_option_values(stmt)?;
    collected.raise_at(RejectionPriority::RoutineBody)?;
    iceberg_options::file_format_and_table_format(stmt)?;
    collected.raise_at(RejectionPriority::CloneOrCopyFromPartition)?;
    option_constant_expression::snapshot_table_option_values(stmt)?;
    if checking != Checking::UnansweredForeignKey {
        column_walk::the_first_refused_column(stmt, values)?;
    }
    the_rules_after_the_column_walk(
        stmt,
        checking,
        collected,
        options,
        folded_script,
        values.request_catalog(),
        catalog,
    )
}

fn the_rules_after_the_column_walk(
    stmt: &mut r::Statement,
    checking: Checking,
    collected: &mut CollectedRejections,
    options: &crate::AnalyzeOptions,
    folded_script: bool,
    request_catalog: Option<&dyn crate::Catalog>,
    catalog: &dyn crate::Catalog,
) -> Result<()> {
    option_constant_expression::view_option_values(stmt)?;
    collected.raise_at(RejectionPriority::BuiltinTvf)?;
    partition_by::clone_or_copy_partition_options(stmt)?;
    let creates_a_materialized_view = matches!(stmt, r::Statement::CreateMaterializedView(_));
    alter::alter_column_set_data_type_compatibility(stmt)?;
    collation::collation_name_of_a_schema_or_a_view_column(stmt)?;
    schema_option_values::schema_table_expiration_then_time_travel(stmt)?;
    option_constant_expression::materialized_view_option_values(stmt)?;
    materialized_view::evaluate_options(stmt, request_catalog)?;
    let following = if checking.defers_a_body() {
        Following::NoCall
    } else {
        Following::EveryCall
    };
    let nodes = Nodes::of(stmt, following);
    composite_grouping::struct_grouping_key_in_a_called_body(&nodes)?;
    if checking != Checking::UnansweredForeignKey {
        fields::ddl_field_names(stmt)?;
    }
    if checking != Checking::ViewBodyOnRead {
        tablesample::tablesample_shape(&nodes)?;
    }
    if checking != Checking::ViewBodyOnRead && checking != Checking::UnansweredForeignKey {
        composite_grouping::set_operation_composite_column(&nodes)?;
    }
    graph_measure::definitions(&nodes)?;
    pivot::pivot_expression_restrictions(&nodes)?;
    aggregate::a_templated_argument_on_an_aggregate_declaration(stmt)?;
    collected.raise_at(RejectionPriority::AggregateWhereInlining)?;
    let multilevel_rewrite = if checking == Checking::UnansweredForeignKey {
        collected.raise_at(RejectionPriority::DifferentialPrivacyFunction)?;
        aggregate::MultilevelRewriteRefusals::default()
    } else {
        aggregate::aggregate_call_restrictions(&nodes, checking, collected)?
    };
    let call_checks = if matches!(checking, Checking::Ordinary | Checking::Dml | Checking::Dcl)
        && !folded_script
    {
        refused_calls::the_first_refused_function_call(&nodes)?
    } else {
        refused_calls::CallChecks::default()
    };
    multilevel_rewrite.raise()?;
    if call_checks.text_analysis {
        text_analysis::validate(&nodes)?;
    }
    constraints::view_option_list(stmt)?;
    if checking != Checking::ViewBodyOnRead && checking != Checking::UnansweredForeignKey {
        collation::a_collation_the_service_refuses(&nodes, checking, folded_script)?;
        composite_grouping::distinct_from_then_partition_by_composite(&nodes, folded_script)?;
        grouping_sets::grouping_set_size_limits(&nodes)?;
        analytic::analytic_distinct_null_order_then_is_first_count(
            stmt, &nodes, checking, options,
        )?;
    }
    if checking == Checking::Ordinary || checking == Checking::UnansweredForeignKey {
        hints::a_hint_the_query_plan_keeps(stmt)?;
    }
    if checking != Checking::UnansweredForeignKey {
        cluster_by::cluster_by_repeat(stmt)?;
    }
    if !checking.defers_a_body() {
        join_predicate::subquery_in_a_join_predicate(stmt)?;
    }
    if call_checks.encryption {
        encryption::validate(stmt, &nodes, options)?;
    }
    if checking != Checking::UnansweredForeignKey {
        fields::a_field_repeated_in_another_case(stmt)?;
        if !creates_a_materialized_view {
            fields::reserved_field_name_then_column_default(stmt)?;
        }
    }
    collected.raise_at(RejectionPriority::AlteredFieldName)?;
    value_table::query_value_table_element_type(stmt)?;
    fields::query_output_names(stmt)?;
    fields::published_names_repeating_in_another_case(stmt)?;
    if checking != Checking::UnansweredForeignKey {
        cluster_by::cluster_by_field_count(stmt)?;
        cluster_by::cluster_by_collation(stmt)?;
    }
    cluster_by::cluster_by_unsupported_types(stmt)?;
    if checking != Checking::UnansweredForeignKey {
        primary_key::primary_key_shape(stmt)?;
    }
    constraints::alter_foreign_key_references_self(stmt)?;
    materialized_view::materialized_view_operations(stmt, Some(catalog))?;
    if creates_a_materialized_view {
        fields::reserved_field_name_then_column_default(stmt)?;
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
    UnansweredForeignKey,
}

impl Checking {
    fn of(stmt: &r::Statement, stored_bodies: crate::StoredBodies) -> Checking {
        if TableCreation::of(stmt).is_some_and(|table| has_an_unanswered_foreign_key(table.base()))
        {
            return Checking::UnansweredForeignKey;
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

    fn defers_a_body(self) -> bool {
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
        PartitionedCreation::of(stmt).and_then(PartitionedCreation::table)
    }

    fn base(self) -> &'a r::CreateTableBase {
        match self {
            TableCreation::Schema(c) => &c.base,
            TableCreation::Query(c) => &c.base,
            TableCreation::Load(c) => &c.base,
        }
    }

    fn option_list_site(self) -> ListSite<'a> {
        match self {
            TableCreation::Schema(_) | TableCreation::Query(_) => ListSite::Table,
            TableCreation::Load(_) => ListSite::LoadDataTable,
        }
    }

    fn partitioned(self) -> PartitionedCreation<'a> {
        match self {
            TableCreation::Schema(c) => PartitionedCreation::Table(c),
            TableCreation::Query(c) => PartitionedCreation::Query(c),
            TableCreation::Load(c) => PartitionedCreation::Load(c),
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

fn creates_a_temporary_view(stmt: &r::Statement) -> bool {
    let scope = match stmt {
        r::Statement::CreateView(view) => view.base.create_scope,
        r::Statement::CreateMaterializedView(view) => view.base.create_scope,
        _ => return false,
    };
    scope == r::CreateScope::CreateTemp
}

#[derive(Clone, Copy)]
enum PartitionedCreation<'a> {
    Table(&'a r::CreateTableStmt),
    Query(&'a r::CreateTableAsSelectStmt),
    MaterializedView(&'a r::CreateMaterializedViewStmt),
    Load(&'a r::LoadDataStmt),
}

impl<'a> PartitionedCreation<'a> {
    fn of(stmt: &'a r::Statement) -> Option<Self> {
        match stmt {
            r::Statement::CreateTable(c) => Some(PartitionedCreation::Table(c)),
            r::Statement::CreateTableAsSelect(c) => Some(PartitionedCreation::Query(c)),
            r::Statement::CreateMaterializedView(c) => {
                Some(PartitionedCreation::MaterializedView(c))
            }
            r::Statement::LoadData(c) => Some(PartitionedCreation::Load(c)),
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

    fn table(self) -> Option<TableCreation<'a>> {
        match self {
            PartitionedCreation::Table(c) => Some(TableCreation::Schema(c)),
            PartitionedCreation::Query(c) => Some(TableCreation::Query(c)),
            PartitionedCreation::Load(c) => Some(TableCreation::Load(c)),
            PartitionedCreation::MaterializedView(_) => None,
        }
    }

    fn partition_by_list(self) -> &'a [r::Expr] {
        match self {
            PartitionedCreation::Table(c) => &c.partition_by_list,
            PartitionedCreation::Query(c) => &c.partition_by_list,
            PartitionedCreation::MaterializedView(c) => &c.partition_by_list,
            PartitionedCreation::Load(c) => &c.partition_by_list,
        }
    }

    fn cluster_by_list(self) -> &'a [r::Expr] {
        match self {
            PartitionedCreation::Table(c) => &c.cluster_by_list,
            PartitionedCreation::Query(c) => &c.cluster_by_list,
            PartitionedCreation::MaterializedView(c) => &c.cluster_by_list,
            PartitionedCreation::Load(c) => &c.cluster_by_list,
        }
    }

    fn pseudo_column_list(self) -> &'a [r::ResolvedColumn] {
        self.table()
            .map_or(&[], |table| &table.base().pseudo_column_list)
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
    Namespace(crate::product::namespace::Namespace),
    Function(&'a str),
    TableFunction,
    Field(&'a str),
    LoadDataField(&'a str),
    AlterColumn,
}

impl ListSite<'_> {
    fn describe(&self) -> String {
        match self {
            ListSite::Table | ListSite::AlterTable | ListSite::LoadDataTable | ListSite::View => {
                "table OPTIONS".to_string()
            }
            ListSite::SnapshotTable => "snapshot table OPTIONS".to_string(),
            ListSite::ExternalTable => "external table OPTIONS".to_string(),
            ListSite::MaterializedView | ListSite::AlterMaterializedView => {
                "materialized view OPTIONS".to_string()
            }
            ListSite::Schema | ListSite::AlterSchema => "schema OPTIONS".to_string(),
            ListSite::Namespace(namespace) => {
                format!("{} OPTIONS", namespace.option_list_noun())
            }
            ListSite::Function(_) => "function OPTIONS".to_string(),
            ListSite::TableFunction => "table valued function OPTIONS".to_string(),
            ListSite::Field(path) | ListSite::LoadDataField(path) => {
                crate::product::option_setting::options_for_field(path)
            }
            ListSite::AlterColumn => "ALTER COLUMN options".to_string(),
        }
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
            ListSite::Field(_) | ListSite::LoadDataField(_) | ListSite::AlterColumn => return None,
        })
    }
}

fn bare_echoed_name(written_alias: r::WrittenAlias, function: &crate::Function) -> Cow<'_, str> {
    match written_alias.echoed_name(function) {
        Cow::Borrowed(name) => Cow::Borrowed(crate::function::bare_function_name(name)),
        Cow::Owned(name) => Cow::Owned(crate::function::bare_function_name(&name).to_owned()),
    }
}

fn refuse<T>(message: impl Into<String>) -> Result<T> {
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

fn names_it(options: &[r::ResolvedOption], name: &str) -> bool {
    options
        .iter()
        .any(|option| option.name.eq_ignore_ascii_case(name))
}

fn any_list_names_it(lists: &[&[r::ResolvedOption]], name: &str) -> bool {
    lists.iter().any(|list| names_it(list, name))
}

fn refused_at_site(site: &ListSite, name: &str, written: &str) -> Option<OptionNameRefusal> {
    let (refused, timing) = match site {
        ListSite::Table | ListSite::AlterTable => (
            REFUSED_AT_A_TABLE.contains(&name),
            OptionNameRefusalTiming::BeforeValue,
        ),
        ListSite::LoadDataTable => (
            REFUSED_AT_A_TABLE.contains(&name) || names_a_from_files_option(name),
            OptionNameRefusalTiming::BeforeValue,
        ),
        ListSite::View => (
            name == "use_longest_match",
            OptionNameRefusalTiming::Deferred,
        ),
        ListSite::Field(_) | ListSite::LoadDataField(_) if name == "asynchronous" => {
            return Some(OptionNameRefusal {
                message: "asynchronous option is only supported for generated columns.".to_string(),
                timing: OptionNameRefusalTiming::AfterValue,
            });
        }
        ListSite::Field(_) => (
            REFUSED_AT_A_COLUMN.contains(&name),
            OptionNameRefusalTiming::BeforeValue,
        ),
        ListSite::LoadDataField(_) => (
            REFUSED_AT_A_COLUMN.contains(&name) || names_a_from_files_option(name),
            OptionNameRefusalTiming::BeforeValue,
        ),
        ListSite::Schema
        | ListSite::SnapshotTable
        | ListSite::ExternalTable
        | ListSite::MaterializedView
        | ListSite::AlterMaterializedView
        | ListSite::Namespace(_) => (
            name == "use_longest_match",
            OptionNameRefusalTiming::BeforeValue,
        ),
        ListSite::AlterSchema
        | ListSite::Function(_)
        | ListSite::TableFunction
        | ListSite::AlterColumn => (false, OptionNameRefusalTiming::BeforeValue),
    };
    refused.then(|| OptionNameRefusal {
        message: format!("Unsupported option '{written}' in {}", site.describe()),
        timing,
    })
}

fn names_a_from_files_option(name: &str) -> bool {
    crate::product::ddl_option::lookup(OptionSite::LoadDataFromFiles, name).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionNameRefusalTiming {
    BeforeValue,
    AfterValue,
    Deferred,
}

struct OptionNameRefusal {
    message: String,
    timing: OptionNameRefusalTiming,
}

const REFUSED_AT_A_TABLE: [&str; 2] = ["asynchronous", "use_longest_match"];

const REFUSED_AT_A_COLUMN: [&str; 15] = [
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

fn has_an_unanswered_foreign_key(base: &r::CreateTableBase) -> bool {
    base.foreign_key_list.iter().any(is_unanswered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::SimpleCatalog;
    use crate::product::ddl_option::{OptionSite, lookup};

    #[test]
    fn a_materialized_view_reaches_the_rules_a_view_body_checked_on_read_skips() {
        for (body, refusal) in [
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
                error.bigquery_string(),
                refusal,
                "`{materialized}` answered {error:?}",
            );
            let plain = format!("CREATE VIEW m AS {body}");
            crate::analyze(&plain, &SimpleCatalog::new())
                .expect("a stored view body is exempt from every one of these");
        }
    }

    #[test]
    fn a_collated_output_column_is_refused_in_both_view_kinds() {
        for head in ["CREATE VIEW", "CREATE MATERIALIZED VIEW"] {
            let sql = format!("{head} m AS SELECT COLLATE('a', 'binary') AS x");
            let error = crate::analyze(&sql, &SimpleCatalog::new()).expect_err(
                "dry runs 2026-08-02: `CREATE {MATERIALIZED ,}VIEW sq_scratch.<n> AS SELECT \
                 COLLATE(c_string, 'binary') AS a FROM sq_scratch.sweep` both answer the \
                 created-column sentence, not the collate-call one",
            );
            assert_eq!(
                error.bigquery_string(),
                "Collation 'binary' is unsupported.",
                "`{sql}` answered {error:?}",
            );
        }
    }

    #[test]
    fn every_refused_name_is_one_the_resolver_admits_at_that_site() {
        for (site, names) in [
            (OptionSite::Table, &REFUSED_AT_A_TABLE[..]),
            (OptionSite::AlterTableSetOptions, &REFUSED_AT_A_TABLE[..]),
            (OptionSite::LoadDataTable, &REFUSED_AT_A_TABLE[..]),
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
            (OptionSite::Column, &REFUSED_AT_A_COLUMN[..]),
            (OptionSite::Column, &["asynchronous"][..]),
            (OptionSite::LoadDataColumn, &REFUSED_AT_A_COLUMN[..]),
            (OptionSite::LoadDataColumn, &["asynchronous"][..]),
        ] {
            for name in names {
                assert!(
                    lookup(site, name).is_some(),
                    "`{name}` is refused at {site:?} by post_resolver but the resolver \
                     never admits it there",
                );
            }
        }
    }
}
