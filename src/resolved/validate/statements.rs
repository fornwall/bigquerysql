use super::{Ctx, IdSet, Named, Validator, ViolationKind, field_path_root};
use crate::catalog::TableValuedFunctionResult;
use crate::resolved::visit::{Node, Visitable};
use crate::resolved::{
    AlterAction, CreateMode, CreateModelStmt, CreateTableBase, Expr, IndexType, InsertSource,
    MergeActionType, MergeStmt, ResolvedColumn, ScalarFunctionSignatureType, SqlSecurity,
    TableScan,
};
use crate::types::Type;
use std::rc::Rc;

fn presence(held: bool) -> &'static str {
    if held { "present" } else { "absent" }
}

fn base_column_ids(base: &CreateTableBase) -> impl Iterator<Item = usize> + '_ {
    base.column_definition_list
        .iter()
        .map(|cd| cd.column.id)
        .chain(base.pseudo_column_list.iter().map(|c| c.id))
}

impl Validator<'_> {
    pub(super) fn check_node(&mut self, node: Node<'_>, ctx: &Ctx) -> Option<Rc<IdSet>> {
        match node {
            Node::Statement(stmt) => {
                self.check_hint_list("Statement", stmt.hint_list());
                None
            }
            Node::CallArgument(_)
            | Node::BeginStmt(_)
            | Node::CommitStmt(_)
            | Node::RollbackStmt(_)
            | Node::AssertRowsModified(_)
            | Node::ColumnAnnotations(_)
            | Node::ForeignKey(_)
            | Node::OutputColumn(_)
            | Node::OrderByItem(_)
            | Node::GroupingCall(_)
            | Node::PivotColumn(_)
            | Node::SetOperationItem(_)
            | Node::WithEntry(_)
            | Node::PrimaryKey(_)
            | Node::TvfArgument(_)
            | Node::DropStmt(_)
            | Node::DropFunctionStmt(_)
            | Node::DropTableFunctionStmt(_)
            | Node::DropMaterializedViewStmt(_)
            | Node::DropSnapshotTableStmt(_)
            | Node::DropIndexStmt(_)
            | Node::GrantStmt(_)
            | Node::RevokeStmt(_)
            | Node::Privilege(_)
            | Node::ObjectUnit(_)
            | Node::AlterTableSetOptionsStmt(_)
            | Node::GraphElementLabel(_)
            | Node::GraphPropertyDeclaration(_)
            | Node::WithPartitionColumns(_)
            | Node::Connection(_) => None,
            Node::CallStmt(call) => {
                if let Some(procedure) = call.system_procedure {
                    self.report_if(
                        !procedure.accepts_arity(call.argument_list.len())
                            || call.signature != procedure.signature(call.argument_list.len())
                            || !call
                                .procedure_name_path
                                .iter()
                                .map(String::as_str)
                                .eq(procedure.name_path().iter().copied()),
                        ViolationKind::ContradictoryStatementModifiers,
                        "CallStmt",
                        || "system procedure identity, signature and arguments disagree",
                    );
                    for argument in &call.argument_list {
                        match procedure {
                            crate::resolved::SystemProcedure::AbortSession => self.check_expr_type(
                                "CallStmt",
                                "session_id",
                                &argument.expr,
                                &Type::String,
                            ),
                            crate::resolved::SystemProcedure::RefreshMaterializedView => self
                                .check_expr_type(
                                    "CallStmt",
                                    "materialized_view_name",
                                    &argument.expr,
                                    &Type::String,
                                ),
                        };
                    }
                }
                None
            }
            Node::DropRowAccessPolicyStmt(d) => {
                self.report_if(
                    d.is_drop_all && d.is_if_exists,
                    ViolationKind::ContradictoryStatementModifiers,
                    "DropRowAccessPolicyStmt",
                    || "drops all policies and yet names one to skip if absent",
                );
                None
            }
            Node::CreateRowAccessPolicyStmt(c) => {
                self.check_expr_type(
                    "CreateRowAccessPolicyStmt",
                    "predicate",
                    &c.predicate,
                    &Type::Bool,
                );
                Some(Rc::new(IdSet::from_columns(&c.table_scan.column_list)))
            }
            Node::CreatePropertyGraphStmt(c) => {
                self.check_create_property_graph_stmt(c);
                None
            }
            Node::GraphElementTable(table) => {
                self.report_if(
                    table.key_list.is_empty(),
                    ViolationKind::BadGraphReference,
                    "GraphElementTable",
                    || format!("element table {} declares no key", table.alias),
                );
                Some(Rc::new(IdSet::from_columns(&table.input_scan.column_list)))
            }
            Node::GraphNodeTableReference(reference) => {
                if reference.edge_table_column_list.len() != reference.node_table_column_list.len()
                {
                    self.report(
                        ViolationKind::LengthMismatch,
                        "GraphNodeTableReference",
                        format!(
                            "{} referencing columns against {} referenced columns",
                            reference.edge_table_column_list.len(),
                            reference.node_table_column_list.len()
                        ),
                    );
                }
                let mut visible = (*ctx.visible).clone();
                for expr in &reference.node_table_column_list {
                    if let Expr::ColumnRef { column, .. } = expr {
                        visible.insert(column.id);
                    }
                }
                Some(Rc::new(visible))
            }
            Node::AlterObjectStmt(alter) => {
                self.check_alter_object_column_actions(alter);
                None
            }
            Node::AlterAction(action) => {
                self.check_alter_action(action);
                None
            }
            Node::AssertStmt(stmt) => {
                self.check_expr_type("AssertStmt", "expression", &stmt.expression, &Type::Bool);
                None
            }
            Node::CreateEntityStmt(create) => {
                self.check_entity_type("CreateEntityStmt", &create.entity_type);
                self.report_if(
                    create.entity_body_json.is_some() && create.entity_body_text.is_some(),
                    ViolationKind::ContradictoryStatementModifiers,
                    "CreateEntityStmt",
                    || "a generic entity body is JSON or text, never both",
                );
                None
            }
            Node::AlterEntityStmt(alter) => {
                self.check_entity_type("AlterEntityStmt", &alter.entity_type);
                self.report_if(
                    alter.alter_action_list.is_empty(),
                    ViolationKind::MalformedAlterAction,
                    "AlterEntityStmt",
                    || "an alter action list with no actions",
                );
                for action in &alter.alter_action_list {
                    self.report_if(
                        !matches!(action, AlterAction::SetOptions { .. }),
                        ViolationKind::MalformedAlterAction,
                        "AlterEntityStmt",
                        || format!("the action {} on a generic entity", action.written()),
                    );
                }
                None
            }
            Node::CreateIndexStmt(create) => {
                self.report_if(
                    create.index_all_columns && !create.index_item_list.is_empty(),
                    ViolationKind::ContradictoryStatementModifiers,
                    "CreateIndexStmt",
                    || "indexes every column and yet names some",
                );
                self.report_if(
                    create.index_all_columns && create.index_type != IndexType::Search,
                    ViolationKind::ContradictoryStatementModifiers,
                    "CreateIndexStmt",
                    || "indexes every column outside a search index",
                );
                self.report_if(
                    !create.index_all_columns && create.index_item_list.is_empty(),
                    ViolationKind::ContradictoryStatementModifiers,
                    "CreateIndexStmt",
                    || "names no column and does not index every column",
                );
                let mut indexed = IdSet::default();
                for item in &create.index_item_list {
                    let Expr::ColumnRef { column, .. } = &item.column_ref else {
                        self.report(
                            ViolationKind::MalformedFieldPath,
                            "IndexItem",
                            "an index item that is not a column reference",
                        );
                        continue;
                    };
                    self.report_if(
                        indexed.contains(column.id),
                        ViolationKind::DuplicateColumnId,
                        "IndexItem",
                        || format!("column indexed twice: {}", Named(column)),
                    );
                    indexed.insert(column.id);
                }
                Some(Rc::new(IdSet::from_columns(&create.table_scan.column_list)))
            }
            Node::ExportDataStmt(export) => {
                let produced = IdSet::from_columns(export.query.column_list());
                self.check_output_columns("ExportDataStmt", &export.output_column_list, &produced);
                if export.is_value_table {
                    self.check_value_table_output("ExportDataStmt", &export.output_column_list);
                }
                Some(Rc::new(produced))
            }
            Node::ExportModelStmt(export) => {
                self.report_if(
                    export.model_name_path.is_empty(),
                    ViolationKind::MalformedFieldPath,
                    "ExportModelStmt",
                    || "a model name path with no parts",
                );
                None
            }
            Node::LoadDataStmt(load) => {
                self.check_create_table_base("LoadDataStmt", &load.base);
                self.report_if(
                    load.base.like_table.is_some(),
                    ViolationKind::ContradictoryStatementModifiers,
                    "LoadDataStmt",
                    || "copies a table it has no LIKE clause to name",
                );
                self.report_if(
                    load.base.is_value_table,
                    ViolationKind::ContradictoryStatementModifiers,
                    "LoadDataStmt",
                    || "writes a value table from a file list",
                );
                self.report_if(
                    !load.base.pseudo_column_list.is_empty()
                        && load.partition_by_list.is_empty()
                        && load.cluster_by_list.is_empty(),
                    ViolationKind::ContradictoryStatementModifiers,
                    "LoadDataStmt",
                    || "carries pseudo columns without a partitioning clause",
                );
                Some(Rc::new(IdSet::of(base_column_ids(&load.base))))
            }
            Node::CreateConnectionStmt(create) => {
                self.report_if(
                    create.name_path.is_empty(),
                    ViolationKind::MalformedFieldPath,
                    "CreateConnectionStmt",
                    || "a connection name path with no parts",
                );
                None
            }
            Node::CreateExternalSchemaStmt(create) => {
                self.report_if(
                    create.name_path.is_empty(),
                    ViolationKind::MalformedFieldPath,
                    "CreateExternalSchemaStmt",
                    || "an external schema name path with no parts",
                );
                self.report_if(
                    create.create_mode == CreateMode::CreateOrReplace,
                    ViolationKind::ContradictoryStatementModifiers,
                    "CreateExternalSchemaStmt",
                    || "replaces an external schema, which the service refuses",
                );
                None
            }
            Node::UndropStmt(undrop) => {
                self.report_if(
                    undrop.name_path.is_empty(),
                    ViolationKind::MalformedFieldPath,
                    "UndropStmt",
                    || "an undropped name path with no parts",
                );
                self.report_if(
                    undrop.schema_object_kind != "SCHEMA",
                    ViolationKind::UnknownEntityType,
                    "UndropStmt",
                    || format!("UNDROP over {}", undrop.schema_object_kind),
                );
                self.report_if(
                    undrop
                        .for_system_time_expr
                        .as_ref()
                        .is_some_and(|expr| *expr.ty() != Type::Timestamp),
                    ViolationKind::TypeMismatch,
                    "UndropStmt",
                    || "a FOR SYSTEM_TIME AS OF expression that is not a TIMESTAMP",
                );
                self.report_if(
                    undrop.for_system_time_expr.as_ref().is_some_and(|expr| {
                        crate::product::time_travel::snapshot_expression_offence(expr).is_some()
                    }),
                    ViolationKind::NonConstantSnapshot,
                    "UndropStmt",
                    || "a FOR SYSTEM_TIME AS OF expression the service cannot evaluate",
                );
                None
            }
            Node::AlterIndexStmt(alter) => {
                self.report_if(
                    alter.alter_action_list.is_empty(),
                    ViolationKind::MalformedAlterAction,
                    "AlterIndexStmt",
                    || "an alter action list with no actions",
                );
                for action in &alter.alter_action_list {
                    self.report_if(
                        !matches!(
                            action,
                            AlterAction::SetOptions { .. } | AlterAction::Rebuild
                        ),
                        ViolationKind::MalformedAlterAction,
                        "AlterIndexStmt",
                        || format!("the action {} on an index", action.written()),
                    );
                }
                None
            }
            Node::CreateSnapshotTableStmt(c) => {
                self.check_clone_source_shape("CreateSnapshotTableStmt", &c.clone_from);
                None
            }
            Node::CreateSchemaStmt(schema) => {
                self.check_collation("CreateSchemaStmt", &Type::String, &schema.collation_name);
                None
            }
            Node::ColumnDefinition(cd) => {
                if let Some(a) = &cd.annotations {
                    self.check_annotation_shape(&cd.ty, a);
                }
                if let Some(default_value) = &cd.default_value
                    && default_value.expression.ty() != &cd.ty
                {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "ColumnDefaultValue",
                        format!(
                            "default value of column {} has type {}, not the column's {}",
                            cd.name,
                            default_value.expression.ty().debug_string(),
                            cd.ty.debug_string(),
                        ),
                    );
                }
                None
            }
            Node::ColumnDefaultValue(default_value) => {
                self.report_if(
                    default_value.sql.is_empty(),
                    ViolationKind::UnrecordedWrittenSql,
                    "ColumnDefaultValue",
                    || "the written SQL of the default expression was not recorded",
                );
                Some(Rc::new(IdSet::default()))
            }
            Node::ResolvedOption(option) => {
                self.check_option_shape(option);
                Some(Rc::clone(&ctx.visible))
            }
            Node::ComputedColumn(computed) => {
                self.check_expr_type(
                    "ComputedColumn",
                    "expr",
                    &computed.expr,
                    &computed.column.ty,
                );
                Some(Rc::clone(&ctx.visible))
            }
            Node::UnpivotArg(_)
            | Node::InsertRow(_)
            | Node::DmlValue(_)
            | Node::UpdateItem(_)
            | Node::MeasureGroup(_)
            | Node::GroupingSet(_)
            | Node::GroupingSetMultiColumn(_)
            | Node::GraphPropertyDefinition(_)
            | Node::IndexItem(_)
            | Node::MergeWhen(_) => Some(Rc::clone(&ctx.visible)),
            Node::MatchRecognizeVariableDefinition(definition) => {
                self.check_expr_type(
                    "MatchRecognizeVariableDefinition",
                    "predicate",
                    &definition.predicate,
                    &Type::Bool,
                );
                Some(Rc::clone(&ctx.visible))
            }
            Node::MatchRecognizePatternExpr(pattern) => {
                if let crate::resolved::MatchRecognizePatternExpr::Quantification {
                    lower_bound,
                    upper_bound,
                    ..
                } = pattern
                {
                    for (name, bound) in [
                        ("lower_bound", Some(lower_bound.as_ref())),
                        ("upper_bound", upper_bound.as_deref()),
                    ] {
                        if let Some(bound) = bound {
                            self.check_expr_type(
                                "MatchRecognizePatternExpr",
                                name,
                                bound,
                                &Type::Int64,
                            );
                        }
                    }
                }
                None
            }
            Node::QueryStmt(q) => {
                let produced = IdSet::from_columns(q.query.column_list());
                self.check_output_columns("QueryStmt", &q.output_columns, &produced);
                if q.is_value_table {
                    self.check_value_table_output("QueryStmt", &q.output_columns);
                }
                Some(Rc::new(produced))
            }
            Node::InsertStmt(i) => self.check_insert_stmt(i),
            Node::DeleteStmt(d) => {
                self.check_dml_access("DeleteStmt", &d.table_scan, d.column_access_list.len());
                Some(Rc::new(IdSet::from_columns(&d.table_scan.column_list)))
            }
            Node::TruncateStmt(t) => Some(Rc::new(IdSet::from_columns(&t.table_scan.column_list))),
            Node::UpdateStmt(u) => {
                self.check_dml_access("UpdateStmt", &u.table_scan, u.column_access_list.len());
                let target = IdSet::from_columns(&u.table_scan.column_list);
                for item in &u.update_item_list {
                    self.check_update_item_target(
                        "UpdateItem",
                        &item.target,
                        &target,
                        "a column of the target scan",
                    );
                }
                Some(Rc::new(match &u.from_scan {
                    None => target,
                    Some(from) => IdSet::union_of(&u.table_scan.column_list, from.column_list()),
                }))
            }
            Node::MergeStmt(m) => {
                self.check_merge_stmt(m);
                None
            }
            Node::CreateTableStmt(c) => {
                self.check_create_table_base("CreateTableStmt", &c.base);
                self.check_derived_table_sources(c);
                Some(Rc::new(IdSet::of(base_column_ids(&c.base))))
            }
            Node::CreateTableAsSelectStmt(c) => {
                self.check_create_table_base("CreateTableAsSelectStmt", &c.base);
                let produced = IdSet::from_columns(c.query.column_list());
                self.check_output_columns(
                    "CreateTableAsSelectStmt",
                    &c.output_column_list,
                    &produced,
                );
                Some(Rc::new(IdSet::of(
                    base_column_ids(&c.base).chain(c.query.column_list().iter().map(|c| c.id)),
                )))
            }
            Node::CreateExternalTableStmt(c) => self.check_create_external_table_stmt(c),
            Node::CreateModelStmt(c) => self.check_create_model_stmt(c),
            Node::CreateModelAliasedQuery(q) => {
                let produced = IdSet::from_columns(q.query.column_list());
                self.check_output_columns(
                    "CreateModelAliasedQuery",
                    &q.output_column_list,
                    &produced,
                );
                Some(Rc::new(produced))
            }
            Node::CreateFunctionStmt(c) => self.check_create_function_stmt(c),
            Node::CreateTableFunctionStmt(c) => self.check_create_table_function_stmt(c),
            Node::CreateProcedureStmt(c) => {
                self.check_create_procedure_stmt(c);
                None
            }
            Node::CreateViewStmt(c) => Some(Rc::new(
                self.check_create_view_base("CreateViewStmt", &c.base),
            )),
            Node::CreateMaterializedViewStmt(c) => self.check_create_materialized_view_stmt(c),
            Node::TableScan(t) => {
                self.check_table_scan(t);
                None
            }
            Node::AnalyticFunctionGroup(g) => {
                if let Some(partitioning) = &g.partition_by {
                    self.check_hint_list("WindowPartitioning", &partitioning.hint_list);
                }
                if let Some(ordering) = &g.order_by {
                    self.check_hint_list("WindowOrdering", &ordering.hint_list);
                }
                self.check_analytic_group(g, ctx);
                Some(Rc::clone(&ctx.visible))
            }
            Node::Scan(scan) => {
                self.check_hint_list("Scan", scan.hint_list());
                self.check_scan(scan, ctx)
            }
            Node::Expr(expr) => {
                self.check_expr(expr, ctx);
                Some(Rc::clone(&ctx.visible))
            }
        }
    }

    fn check_entity_type(&mut self, node: &'static str, entity_type: &str) {
        let known = crate::product::entity::Entity::of(entity_type).is_some();
        self.report_if(!known, ViolationKind::UnknownEntityType, node, || {
            format!("the entity type {entity_type}")
        });
    }

    fn check_insert_stmt(&mut self, i: &crate::resolved::InsertStmt) -> Option<Rc<IdSet>> {
        self.check_dml_access("InsertStmt", &i.table_scan, i.column_access_list.len());
        let target = IdSet::from_columns(&i.table_scan.column_list);
        for c in &i.insert_column_list {
            self.check_type("InsertStmt", c);
            if !target.contains(c.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "InsertStmt",
                    format!(
                        "insert column {} is not a column of the target scan",
                        Named(c),
                    ),
                );
            }
        }
        match &i.source {
            InsertSource::Query {
                query,
                output_column_list,
            } => {
                let produced = IdSet::from_columns(query.column_list());
                for c in output_column_list {
                    if !produced.contains(c.id) {
                        self.report(
                            ViolationKind::ColumnNotVisible,
                            "InsertStmt",
                            format!(
                                "query output column {} is not produced by the query",
                                Named(c),
                            ),
                        );
                    }
                }
                self.check_len(
                    "InsertStmt",
                    "insert_column_list",
                    i.insert_column_list.len(),
                    "query_output_column_list",
                    output_column_list.len(),
                );
            }
            InsertSource::Rows(row_list) => {
                for (at, row) in row_list.iter().enumerate() {
                    self.check_len(
                        "InsertRow",
                        "insert_column_list",
                        i.insert_column_list.len(),
                        &format!("row_list[{at}].value_list"),
                        row.value_list.len(),
                    );
                }
            }
        }
        None
    }

    fn check_merge_stmt(&mut self, m: &MergeStmt) {
        self.check_dml_access("MergeStmt", &m.table_scan, m.column_access_list.len());
        self.check_expr_type("MergeStmt", "merge_expr", &m.merge_expr, &Type::Bool);
        let target = IdSet::from_columns(&m.table_scan.column_list);
        for (at, when) in m.when_clause_list.iter().enumerate() {
            if let Some(expr) = &when.match_expr {
                self.check_expr_type(
                    "MergeWhen",
                    &format!("when_clause_list[{at}].match_expr"),
                    expr,
                    &Type::Bool,
                );
            }
            match when.action_type {
                MergeActionType::Insert => {
                    self.report_if(
                        when.match_type != crate::resolved::MergeMatchType::NotMatchedByTarget,
                        ViolationKind::TypeMismatch,
                        "MergeWhen",
                        || format!("INSERT action at index {at} is not NOT_MATCHED_BY_TARGET"),
                    );
                    self.report_if(
                        !when.update_item_list.is_empty(),
                        ViolationKind::LengthMismatch,
                        "MergeWhen",
                        || format!("INSERT action at index {at} has an update_item_list"),
                    );
                    let Some(row) = &when.insert_row else {
                        self.report(
                            ViolationKind::LengthMismatch,
                            "MergeWhen",
                            format!("INSERT action at index {at} has no insert_row"),
                        );
                        continue;
                    };
                    self.check_len(
                        "MergeWhen",
                        "insert_column_list",
                        when.insert_column_list.len(),
                        "insert_row.value_list",
                        row.value_list.len(),
                    );
                    for column in &when.insert_column_list {
                        self.check_type("MergeWhen", column);
                        self.report_if(
                            !target.contains(column.id),
                            ViolationKind::ColumnNotVisible,
                            "MergeWhen",
                            || format!("insert column {} is not a target column", Named(column)),
                        );
                    }
                }
                MergeActionType::Update => {
                    self.report_if(
                        when.match_type == crate::resolved::MergeMatchType::NotMatchedByTarget,
                        ViolationKind::TypeMismatch,
                        "MergeWhen",
                        || format!("UPDATE action at index {at} is NOT_MATCHED_BY_TARGET"),
                    );
                    self.report_if(
                        when.insert_row.is_some() || !when.insert_column_list.is_empty(),
                        ViolationKind::LengthMismatch,
                        "MergeWhen",
                        || format!("UPDATE action at index {at} has INSERT fields"),
                    );
                    self.report_if(
                        when.update_item_list.is_empty(),
                        ViolationKind::LengthMismatch,
                        "MergeWhen",
                        || format!("UPDATE action at index {at} has no update items"),
                    );
                    for item in &when.update_item_list {
                        self.check_update_item_target(
                            "MergeWhen",
                            &item.target,
                            &target,
                            "a target column",
                        );
                    }
                }
                MergeActionType::Delete => {
                    self.report_if(
                        when.match_type == crate::resolved::MergeMatchType::NotMatchedByTarget,
                        ViolationKind::TypeMismatch,
                        "MergeWhen",
                        || format!("DELETE action at index {at} is NOT_MATCHED_BY_TARGET"),
                    );
                    if when.insert_row.is_some()
                        || !when.insert_column_list.is_empty()
                        || !when.update_item_list.is_empty()
                    {
                        self.report(
                            ViolationKind::LengthMismatch,
                            "MergeWhen",
                            format!("DELETE action at index {at} has action operands"),
                        );
                    }
                }
            }
        }
    }

    fn check_dml_access(&mut self, node: &'static str, target: &TableScan, accesses: usize) {
        self.check_len(
            node,
            "table_scan.column_list",
            target.column_list.len(),
            "column_access_list",
            accesses,
        );
    }

    fn check_update_item_target(
        &mut self,
        node: &'static str,
        target: &Expr,
        visible: &IdSet,
        role: &str,
    ) {
        let Some(column) = field_path_root(target) else {
            self.report(
                ViolationKind::MalformedFieldPath,
                node,
                format!(
                    "SET target of type {} is not a chain of field accesses over a column \
                     reference",
                    target.ty().debug_string()
                ),
            );
            return;
        };
        self.report_if(
            !visible.contains(column.id),
            ViolationKind::ColumnNotVisible,
            node,
            || format!("SET target {} is not {role}", Named(column)),
        );
    }

    fn check_create_external_table_stmt(
        &mut self,
        c: &crate::resolved::CreateExternalTableStmt,
    ) -> Option<Rc<IdSet>> {
        self.check_create_table_base("CreateExternalTableStmt", &c.base);
        self.report_if(
            c.base.is_value_table,
            ViolationKind::ContradictoryStatementModifiers,
            "CreateExternalTableStmt",
            || "is a value table, which only a statement with a query can be",
        );
        let partition_columns = c
            .with_partition_columns
            .iter()
            .flat_map(|w| w.column_definition_list.iter());
        self.check_distinct_column_names(
            "CreateExternalTableStmt",
            c.base
                .column_definition_list
                .iter()
                .chain(partition_columns.clone()),
        );
        Some(Rc::new(IdSet::of(
            base_column_ids(&c.base).chain(partition_columns.map(|cd| cd.column.id)),
        )))
    }

    fn check_create_model_stmt(&mut self, c: &CreateModelStmt) -> Option<Rc<IdSet>> {
        self.check_create_model(c);
        let query_columns: &[ResolvedColumn] =
            c.query.as_ref().map_or(&[], |query| query.column_list());
        self.check_output_columns(
            "CreateModelStmt",
            &c.output_column_list,
            &IdSet::from_columns(query_columns),
        );
        Some(Rc::new(IdSet::of(
            query_columns.iter().map(|c| c.id).chain(
                c.input_column_definition_list
                    .iter()
                    .chain(&c.output_column_definition_list)
                    .map(|cd| cd.column.id),
            ),
        )))
    }

    fn check_create_function_stmt(
        &mut self,
        c: &crate::resolved::CreateFunctionStmt,
    ) -> Option<Rc<IdSet>> {
        if let ScalarFunctionSignatureType::Concrete(result) = &c.signature.result
            && c.return_type != *result
        {
            self.report(
                ViolationKind::TypeMismatch,
                "CreateFunctionStmt",
                format!(
                    "return_type is {} where the signature returns {}",
                    c.return_type.debug_string(),
                    result.debug_string(),
                ),
            );
        }
        let templated = c
            .signature
            .arguments
            .iter()
            .any(|argument| matches!(argument.ty, ScalarFunctionSignatureType::AnyType));
        let carries_a_body = c.language == "SQL" && !templated;
        if carries_a_body != c.function_expression.is_some() {
            self.report(
                ViolationKind::LengthMismatch,
                "CreateFunctionStmt",
                format!(
                    "language is {:?} and function_expression is {}; a non-templated SQL \
                     function carries its resolved body, and every other declaration \
                     carries none because a templated body waits for the concrete \
                     argument types a call supplies",
                    c.language,
                    presence(c.function_expression.is_some()),
                ),
            );
        }
        if let Some(body) = &c.function_expression
            && *body.ty() != c.return_type
        {
            self.report(
                ViolationKind::TypeMismatch,
                "CreateFunctionStmt",
                format!(
                    "the function body produces {} where the declared return type is {}; \
                     the resolver coerces the body rather than leaving the two apart",
                    body.ty().debug_string(),
                    c.return_type.debug_string(),
                ),
            );
        }
        if !c.aggregate_expression_list.is_empty() && !c.is_aggregate {
            self.report(
                ViolationKind::MisplacedAggregate,
                "CreateFunctionStmt",
                "only CREATE AGGREGATE FUNCTION resolves a body whose aggregates are computed \
                 before the final expression",
            );
        }
        Some(Rc::new(IdSet::of(
            c.aggregate_expression_list
                .iter()
                .map(|computed| computed.column.id),
        )))
    }

    fn check_create_procedure_stmt(&mut self, c: &crate::resolved::CreateProcedureStmt) {
        self.check_len(
            "CreateProcedureStmt",
            "argument_name_list",
            c.argument_name_list.len(),
            "signature arguments",
            c.signature.arguments.len(),
        );
        for (written, argument) in c.argument_name_list.iter().zip(&c.signature.arguments) {
            if *written != argument.name {
                self.report(
                    ViolationKind::UnrecordedWrittenSql,
                    "CreateProcedureStmt",
                    format!(
                        "argument_name_list names {written:?} where the signature names \
                         {:?}; the two lists are one declaration read twice",
                        argument.name
                    ),
                );
            }
            if matches!(
                argument.kind,
                crate::resolved::ProcedureArgumentKind::AnyTable
                    | crate::resolved::ProcedureArgumentKind::Relation(_)
            ) && matches!(
                argument.mode,
                crate::resolved::ProcedureArgumentMode::Out
                    | crate::resolved::ProcedureArgumentMode::InOut
            ) {
                self.report(
                    ViolationKind::ContradictoryStatementModifiers,
                    "CreateProcedureStmt",
                    format!(
                        "table argument {:?} carries mode {:?}, which the resolver refuses \
                         with `Table parameters cannot have OUT or INOUT mode`",
                        argument.name,
                        argument.mode.label(),
                    ),
                );
            }
        }
        if c.procedure_body.is_empty() == c.language.is_empty() {
            self.report(
                ViolationKind::ContradictoryStatementModifiers,
                "CreateProcedureStmt",
                format!(
                    "procedure_body is {} and language is {}; a procedure is written either \
                     as a BEGIN...END body or as a LANGUAGE declaration, never as both and \
                     never as neither",
                    presence(!c.procedure_body.is_empty()),
                    presence(!c.language.is_empty()),
                ),
            );
        }
        if !c.code.is_empty() && c.language.is_empty() {
            self.report(
                ViolationKind::ContradictoryStatementModifiers,
                "CreateProcedureStmt",
                "code is present where language is absent; only a LANGUAGE declaration \
                 admits an AS <code> body",
            );
        }
        if c.external_security != crate::resolved::SqlSecurity::Unspecified
            && !c.procedure_body.is_empty()
        {
            self.report(
                ViolationKind::ContradictoryStatementModifiers,
                "CreateProcedureStmt",
                "external_security is set on a procedure with a BEGIN...END body, which the \
                 resolver refuses with `EXTERNAL SECURITY clause cannot be used with BEGIN \
                 END statement`",
            );
        }
    }

    fn check_create_property_graph_stmt(&mut self, c: &crate::resolved::CreatePropertyGraphStmt) {
        self.report_if(
            c.node_table_list.is_empty(),
            ViolationKind::BadGraphReference,
            "CreatePropertyGraphStmt",
            || "a property graph declares no node table",
        );
        for table in c.node_table_list.iter().chain(&c.edge_table_list) {
            for label in &table.label_name_list {
                self.report_if(
                    !c.label_list
                        .iter()
                        .any(|held| held.name.eq_ignore_ascii_case(label)),
                    ViolationKind::BadGraphReference,
                    "GraphElementTable",
                    || format!("label {label} is not in the statement's label_list"),
                );
            }
            for definition in &table.property_definition_list {
                if definition.is_measure {
                    self.report_if(
                        definition.sql.is_empty(),
                        ViolationKind::UnrecordedWrittenSql,
                        "GraphPropertyDefinition",
                        || "a measure keeps its inner expression SQL",
                    );
                    for node in definition.expr.descendants() {
                        match node.as_expr() {
                            Some(Expr::CatalogColumnRef { name, ty }) => {
                                let property =
                                    table.property_definition_list.iter().find(|property| {
                                        !property.is_measure
                                            && property
                                                .property_declaration_name
                                                .eq_ignore_ascii_case(name)
                                    });
                                self.report_if(property.is_none_or(|property| property.expr.ty() != ty),
                                    ViolationKind::BadGraphReference, "CatalogColumnRef",
                                    || format!("{name} does not name a scalar property of this element table with type {ty}"));
                            }
                            Some(Expr::ColumnRef { .. }) => self.report(
                                ViolationKind::BadGraphReference,
                                "GraphPropertyDefinition",
                                "a measure cannot refer directly to a source scan column",
                            ),
                            _ => {}
                        }
                    }
                }
                let name = &definition.property_declaration_name;
                match c
                    .property_declaration_list
                    .iter()
                    .find(|held| held.name.eq_ignore_ascii_case(name))
                {
                    Some(declaration) if &declaration.ty != definition.expr.ty() => {
                        self.report(
                            ViolationKind::TypeMismatch,
                            "GraphPropertyDefinition",
                            format!(
                                "{name} is declared {} and defined {}",
                                declaration.ty,
                                definition.expr.ty()
                            ),
                        );
                    }
                    Some(_) => {}
                    None => self.report(
                        ViolationKind::BadGraphReference,
                        "GraphPropertyDefinition",
                        format!("{name} is not in the statement's property_declaration_list"),
                    ),
                }
            }
            for reference in [&table.source_node_reference, &table.dest_node_reference]
                .into_iter()
                .flatten()
            {
                let named = c
                    .node_table_list
                    .iter()
                    .find(|held| held.alias == reference.node_table_identifier);
                let Some(named) = named else {
                    self.report(
                        ViolationKind::BadGraphReference,
                        "GraphNodeTableReference",
                        format!(
                            "{} is not a node table of this graph",
                            reference.node_table_identifier
                        ),
                    );
                    continue;
                };
                let visible = IdSet::from_columns(&named.input_scan.column_list);
                for expr in &reference.node_table_column_list {
                    if let Expr::ColumnRef { column, .. } = expr
                        && !visible.contains(column.id)
                    {
                        self.report(
                            ViolationKind::ColumnNotVisible,
                            "GraphNodeTableReference",
                            format!("{} is not a column of {}", Named(column), named.alias),
                        );
                    }
                }
            }
        }
        for label in &c.label_list {
            for name in &label.property_declaration_name_list {
                if !c
                    .property_declaration_list
                    .iter()
                    .any(|held| held.name.eq_ignore_ascii_case(name))
                {
                    self.report(
                        ViolationKind::BadGraphReference,
                        "GraphElementLabel",
                        format!("{name} is not in the statement's property_declaration_list"),
                    );
                }
            }
        }
    }

    fn check_create_table_function_stmt(
        &mut self,
        c: &crate::resolved::CreateTableFunctionStmt,
    ) -> Option<Rc<IdSet>> {
        self.check_len(
            "CreateTableFunctionStmt",
            "argument_name_list",
            c.argument_name_list.len(),
            "signature arguments",
            c.signature.arguments.len(),
        );
        let templated = c.signature.arguments.iter().any(|argument| {
            matches!(
                argument.kind,
                crate::catalog::TableValuedFunctionArgumentKind::AnyScalar
                    | crate::catalog::TableValuedFunctionArgumentKind::AnyRelation
            )
        });
        let carries_a_body = c.language == "SQL" && !templated;
        if carries_a_body != c.query.is_some() {
            self.report(
                ViolationKind::LengthMismatch,
                "CreateTableFunctionStmt",
                format!(
                    "language is {:?} and query is {}; a non-templated SQL table \
                     function carries its resolved body, and every other declaration \
                     carries none because a templated body waits for the concrete \
                     argument types a call supplies",
                    c.language,
                    presence(c.query.is_some()),
                ),
            );
        }
        if c.has_explicit_return_schema
            && !matches!(
                c.signature.result,
                TableValuedFunctionResult::RelationWithSchema(_)
            )
        {
            self.report(
                ViolationKind::TypeMismatch,
                "CreateTableFunctionStmt",
                "has_explicit_return_schema is set, so RETURNS TABLE<...> named the \
                 columns the signature must carry rather than ANY TABLE",
            );
        }
        if c.is_value_table && c.query.is_some() {
            self.check_value_table_output("CreateTableFunctionStmt", &c.output_column_list);
        }
        match &c.query {
            Some(query) => {
                let produced = IdSet::from_columns(query.column_list());
                self.check_output_columns(
                    "CreateTableFunctionStmt",
                    &c.output_column_list,
                    &produced,
                );
                Some(Rc::new(produced))
            }
            None => {
                if !c.output_column_list.is_empty() {
                    self.report(
                        ViolationKind::ColumnNotProduced,
                        "CreateTableFunctionStmt",
                        format!(
                            "{} output column(s) are named where there is no resolved \
                             body to produce them",
                            c.output_column_list.len()
                        ),
                    );
                }
                None
            }
        }
    }

    fn check_create_materialized_view_stmt(
        &mut self,
        c: &crate::resolved::CreateMaterializedViewStmt,
    ) -> Option<Rc<IdSet>> {
        let produced = self.check_create_view_base("CreateMaterializedViewStmt", &c.base);
        if c.replica_source.is_some() {
            self.report_if(
                c.base.query.is_some(),
                ViolationKind::ContradictoryStatementModifiers,
                "CreateMaterializedViewStmt",
                || "a query and a replica source cannot both be present",
            );
            self.report_if(
                c.base.sql_security != SqlSecurity::Unspecified,
                ViolationKind::ContradictoryStatementModifiers,
                "CreateMaterializedViewStmt",
                || "SQL SECURITY cannot be specified with AS REPLICA OF",
            );
        }
        Some(Rc::new(IdSet::of(
            c.base
                .column_definition_list
                .iter()
                .map(|cd| cd.column.id)
                .chain(produced.0.iter().copied()),
        )))
    }
}

#[cfg(test)]
mod tests {
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{Violation, ViolationKind, validate};
    use crate::resolved::visit::{Node, NodeMut, Visitable};
    use crate::resolved::{
        ComputedColumn, Expr, InsertSource, InsertStmt, ProjectScan, ResolvedColumn, Scan,
        SqlSecurity, Statement,
    };
    use crate::types::{StructField, Type};
    use std::sync::Arc;

    #[test]
    fn computed_column_types_compare_struct_field_names_case_insensitively() {
        let cases = [
            (
                "SELECT CAST(NULL AS STRUCT<field INT64>)",
                std::convert::identity::<Type> as fn(Type) -> Type,
            ),
            ("SELECT CAST(NULL AS ARRAY<STRUCT<field INT64>>)", |ty| {
                Type::Array(ty.into())
            }),
            (
                "SELECT CAST(NULL AS STRUCT<outer_field STRUCT<field INT64>>)",
                |ty| Type::Struct(vec![StructField::named("outer_field", ty)].into()),
            ),
        ];
        for (sql, wrap) in cases {
            for (name, field_type, valid) in [
                ("FIELD", Type::Int64, true),
                ("other", Type::Int64, false),
                ("field", Type::String, false),
            ] {
                let replacement = wrap(Type::Struct(
                    vec![StructField::named(name, field_type)].into(),
                ));
                let statement = perturbed!(sql,
                    NodeMut::Expr(Expr::Literal { ty, .. }) => *ty = replacement.clone());
                let violations = validate(&statement);
                if valid {
                    assert_eq!(violations, Vec::new(), "{sql}");
                } else {
                    assert!(
                        matches!(
                            violations.as_slice(),
                            [Violation {
                                kind: ViolationKind::TypeMismatch,
                                node: "ComputedColumn",
                                ..
                            }]
                        ),
                        "{sql}: {violations:?}",
                    );
                }
            }
        }
    }

    #[test]
    fn computed_columns_require_the_expression_type_in_every_scope() {
        for sql in [
            "SELECT x + 1 FROM t",
            "SELECT x, SUM(x) FROM t GROUP BY x",
            "SELECT SUM(x) OVER (PARTITION BY x ORDER BY x) FROM t",
            "SELECT WITH(a AS x, b AS a + 1, b) FROM t",
        ] {
            let original = analyzed(sql);
            let count = original
                .descendants()
                .filter(|node| matches!(node, Node::ComputedColumn(_)))
                .count();
            assert!(count > 0, "{sql}");
            for index in 0..count {
                let mut statement = original.clone();
                let mut remaining = index;
                perturb(&mut statement, |node| {
                    let NodeMut::ComputedColumn(computed) = node else {
                        return false;
                    };
                    if remaining > 0 {
                        remaining -= 1;
                        return false;
                    }
                    computed.expr = Expr::Literal {
                        value: crate::resolved::Value::String("wrong type".into()),
                        ty: Type::String,
                        has_explicit_type: false,
                        float_literal_id: Default::default(),
                    };
                    true
                });
                assert_eq!(
                    validate(&statement),
                    vec![Violation {
                        kind: ViolationKind::TypeMismatch,
                        node: "ComputedColumn",
                        detail: "expr has type STRING, not INT64".into(),
                    }],
                    "{sql}: computed column {index}",
                );
            }
        }
    }

    #[test]
    fn an_undrop_snapshot_the_product_layer_never_builds_is_reported() {
        let mut fixture = analyzed("SELECT (SELECT CURRENT_TIMESTAMP()) AS ts");
        let subquery = perturb_take(&mut fixture, |node| match node {
            NodeMut::Expr(expr @ Expr::SubqueryExpr(_)) => Some(expr.clone()),
            _ => None,
        });
        let planted = |snapshot: Expr| -> Vec<ViolationKind> {
            let mut stmt =
                analyzed("UNDROP SCHEMA ds FOR SYSTEM_TIME AS OF TIMESTAMP '2020-01-01'");
            let Statement::Undrop(undrop) = &mut stmt else {
                unreachable!("the fixture is an UNDROP")
            };
            undrop.for_system_time_expr = Some(snapshot);
            kinds(&stmt)
        };
        assert_eq!(
            planted(subquery),
            vec![ViolationKind::NonConstantSnapshot],
            "`UNDROP SCHEMA sq_scratch FOR SYSTEM_TIME AS OF (SELECT CURRENT_TIMESTAMP())` is \
             refused, so no resolved tree may carry that snapshot",
        );
        assert_eq!(
            planted(Expr::Literal {
                value: crate::resolved::Value::Timestamp(0),
                ty: Type::Timestamp,
                has_explicit_type: true,
                float_literal_id: crate::resolved::FloatLiteralId::default(),
            }),
            Vec::new(),
        );
    }

    #[test]
    fn an_update_target_that_is_not_a_field_path_over_a_visible_column_is_reported() {
        let retarget = |target: Expr| -> Vec<Violation> {
            let mut stmt = analyzed("UPDATE structured SET s.a = 1 WHERE true");
            let Statement::Update(update) = &mut stmt else {
                unreachable!("the fixture is an UPDATE")
            };
            update.update_item_list[0].target = target;
            validate(&stmt)
        };

        let reported = retarget(int64(1));
        assert_eq!(
            reported.iter().map(|v| v.kind).collect::<Vec<_>>(),
            vec![ViolationKind::MalformedFieldPath],
        );
        assert_eq!(reported[0].node, "UpdateItem");

        let Statement::Update(update) = analyzed("UPDATE structured SET s.a = 1 WHERE true") else {
            unreachable!("the fixture is an UPDATE")
        };
        let Expr::GetStructField { expr, ty, .. } = &update.update_item_list[0].target else {
            unreachable!("a struct field path resolves into a GetStructField")
        };
        assert_eq!(
            retarget(Expr::GetStructField {
                expr: Box::new(Expr::ColumnRef {
                    column: ResolvedColumn::new(987, "elsewhere", "gone", expr.ty().clone()),
                    is_correlated: false,
                }),
                field_idx: 0,
                ty: ty.clone(),
                field_expr_is_positional: false,
            })
            .iter()
            .map(|v| v.kind)
            .collect::<Vec<_>>(),
            vec![ViolationKind::ColumnNotVisible; 2],
            "the visibility check follows the field path down to the column it is rooted at, and \
             the generic expression walk reports the same reference a second time",
        );
    }

    #[test]
    fn a_materialized_view_that_carries_both_a_query_and_a_replica_source_is_reported() {
        let mut stmt = analyzed(REPLICA_FIXTURE);
        let view = materialized_view(&mut stmt);
        let borrowed = view.replica_source.clone();
        view.base.query = Some(Scan::Table(Box::new(
            borrowed.expect("AS REPLICA OF built a scan"),
        )));
        view.base.sql = "REPLICA OF u".to_string();
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::ContradictoryStatementModifiers]
        );

        let mut stmt = analyzed(REPLICA_FIXTURE);
        materialized_view(&mut stmt).base.sql_security = SqlSecurity::Invoker;
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::ContradictoryStatementModifiers]
        );

        let mut stmt = analyzed(REPLICA_FIXTURE);
        materialized_view(&mut stmt).base.sql = "SELECT 1".to_string();
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::ContradictoryStatementModifiers],
            "AS REPLICA OF leaves the query absent, and the clip is taken from the query alone",
        );
    }

    #[test]
    fn an_assert_expression_that_is_not_bool_is_a_violation() {
        let mut stmt = analyzed("ASSERT TRUE AS 'a reason'");
        let Statement::Assert(assert) = &mut stmt else {
            unreachable!("ASSERT resolves to an AssertStmt")
        };
        assert.expression = int64(1);
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::TypeMismatch],
            "`coerce_to_bool` makes this shape unreachable from SQL, which is why the invariant \
             is asserted over a hand-built tree",
        );
    }

    #[test]
    fn a_value_table_statement_produces_exactly_one_anonymous_column() {
        let struct_column = ResolvedColumn::new(
            1,
            "$make_struct",
            "$struct",
            Type::Struct(Arc::new(vec![StructField {
                name: Some("a".to_string()),
                ty: Type::Int64,
            }])),
        );
        let make_struct = || {
            Scan::Project(ProjectScan {
                hint_list: Vec::new(),
                is_ordered: false,
                input: crate::resolved::ScanSpine::new(Scan::SingleRow),
                exprs: vec![ComputedColumn {
                    column: struct_column.clone(),
                    expr: Expr::MakeStruct {
                        fields: vec![int64(1)],
                        ty: struct_column.ty.clone(),
                    },
                }],
                column_list: vec![struct_column.clone()],
                node_source: None,
            })
        };
        let mut stmt = query_of("$struct", struct_column.clone(), make_struct(), true);
        assert_eq!(validate(&stmt), Vec::new());
        perturb(&mut stmt, |node| match node {
            NodeMut::QueryStmt(q) => {
                q.output_columns.push(q.output_columns[0].clone());
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::ValueTableShape));

        let made = make_struct();
        let mut stmt = query_of("named", struct_column, made, true);
        assert!(
            kinds(&stmt).contains(&ViolationKind::ValueTableShape),
            "a named output column on a value table is what a SELECT AS that forgot to rename \
             to $struct / $value_column looks like"
        );
        perturb(&mut stmt, |node| match node {
            NodeMut::QueryStmt(q) => {
                q.is_value_table = false;
                true
            }
            _ => false,
        });
        assert_eq!(validate(&stmt), Vec::new());
    }

    #[test]
    fn a_matched_update_action_with_no_update_items_is_reported() {
        let stmt = perturbed!("MERGE t USING u ON t.x = u.k WHEN MATCHED THEN UPDATE SET x = 1",
            NodeMut::MergeWhen(when) => when.update_item_list.clear());
        let found = kinds(&stmt);
        assert!(
            found.contains(&ViolationKind::LengthMismatch),
            "no analyzer path builds a WHEN MATCHED ... THEN UPDATE with an empty list, so \
             nothing but a perturbation makes this arm report: {found:?}"
        );
    }

    #[test]
    fn a_query_output_naming_a_column_the_query_does_not_produce_is_reported() {
        let mut stmt = analyzed("SELECT x FROM t");
        let Statement::Query(q) = &mut stmt else {
            panic!("expected a query");
        };
        q.output_columns[0].column = fabricated(NOWHERE, Type::Int64);
        let violations = validate(&stmt);
        assert!(
            violations.iter().any(|violation| {
                violation.kind == ViolationKind::ColumnNotVisible
                    && violation.detail
                        == "output column x names #9999 ($fabricated.ghost), which the query \
                            does not produce"
            }),
            "the rendered column stands beside a plain output name here, two adjacent `Display` \
             arguments the compiler cannot tell apart. Got: {violations:?}",
        );
    }

    #[test]
    fn an_insert_whose_values_stopped_matching_its_column_list_is_reported() {
        let mut stmt = analyzed("INSERT INTO t (x, label) VALUES (1, 'a')");
        let Statement::Insert(InsertStmt {
            source: InsertSource::Rows(row_list),
            ..
        }) = &mut stmt
        else {
            panic!("expected an insert from VALUES");
        };
        row_list[0].value_list.pop();
        assert!(kinds(&stmt).contains(&ViolationKind::LengthMismatch));
    }

    #[test]
    fn a_dml_access_list_that_stopped_covering_the_target_is_reported() {
        let mut stmt = analyzed("DELETE FROM t WHERE x = 1");
        let Statement::Delete(d) = &mut stmt else {
            panic!("expected a delete");
        };
        d.column_access_list.pop();
        assert!(kinds(&stmt).contains(&ViolationKind::LengthMismatch));
    }

    #[test]
    fn an_update_target_outside_the_target_table_is_reported() {
        let mut stmt = analyzed("UPDATE t SET x = 1 WHERE x = 0");
        let Statement::Update(u) = &mut stmt else {
            panic!("expected an update");
        };
        u.update_item_list[0].target = Expr::ColumnRef {
            column: fabricated(NOWHERE, Type::Int64),
            is_correlated: false,
        };
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotVisible));
    }
}
