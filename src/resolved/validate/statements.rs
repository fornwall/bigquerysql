use super::{IdSet, Named, Scope, Validator, ViolationKind, field_path_root};
use crate::resolved::visit::Node;
use crate::resolved::*;
use crate::types::Type;

impl Validator<'_> {
    /// Checks the node itself and returns the columns its children can refer to, for those
    /// `walk` gives no scope of their own.
    pub(super) fn check_node(&mut self, node: Node<'_>, scope: &Scope) -> IdSet {
        match node {
            Node::Statement(stmt) => self.check_hint_list("Statement", stmt.hint_list()),
            Node::CallStmt(call) => self.check_call_stmt(call),
            Node::DropRowAccessPolicyStmt(d) => report! { self, "DropRowAccessPolicyStmt",
                ContradictoryStatementModifiers if d.is_drop_all && d.is_if_exists =>
                    "drops all policies and yet names one to skip if absent";
            },
            Node::CreatePropertyGraphStmt(c) => self.check_create_property_graph(c),
            Node::AlterObjectStmt(alter) => self.check_alter_object(alter),
            Node::AlterAction(action) => self.check_alter_action(action),
            Node::AssertStmt(stmt) => {
                self.check_expr_type("AssertStmt", "expression", &stmt.expression, &Type::Bool);
            }
            Node::CreateEntityStmt(c) => {
                self.check_entity_type("CreateEntityStmt", &c.entity_type);
                report! { self, "CreateEntityStmt",
                    ContradictoryStatementModifiers if c.entity_body_json.is_some()
                        && c.entity_body_text.is_some() =>
                        "a generic entity body is JSON or text, never both";
                }
            }
            Node::AlterEntityStmt(alter) => {
                self.check_entity_type("AlterEntityStmt", &alter.entity_type);
                self.check_alter_actions(
                    "AlterEntityStmt",
                    &alter.alter_action_list,
                    "a generic entity",
                    |action| matches!(action, AlterAction::SetOptions { .. }),
                );
            }
            Node::AlterIndexStmt(alter) => self.check_alter_actions(
                "AlterIndexStmt",
                &alter.alter_action_list,
                "an index",
                |action| {
                    matches!(
                        action,
                        AlterAction::SetOptions { .. } | AlterAction::Rebuild
                    )
                },
            ),
            Node::ExportModelStmt(export) => {
                self.check_name_path("ExportModelStmt", &export.model_name_path, "a model");
            }
            Node::CreateConnectionStmt(c) => {
                self.check_name_path("CreateConnectionStmt", &c.name_path, "a connection");
            }
            Node::CreateExternalSchemaStmt(c) => {
                self.check_name_path(
                    "CreateExternalSchemaStmt",
                    &c.name_path,
                    "an external schema",
                );
                report! { self, "CreateExternalSchemaStmt",
                    ContradictoryStatementModifiers if c.create_mode == CreateMode::CreateOrReplace =>
                        "replaces an external schema, which BigQuery rejects";
                }
            }
            Node::UndropStmt(undrop) => {
                self.check_name_path("UndropStmt", &undrop.name_path, "an undropped");
                report! { self, "UndropStmt",
                    UnknownEntityType if undrop.schema_object_kind != "SCHEMA" =>
                        "UNDROP over {}", undrop.schema_object_kind;
                }
                if let Some(expr) = &undrop.for_system_time_expr {
                    self.check_snapshot("UndropStmt", expr);
                }
            }
            Node::CreateSnapshotTableStmt(c) => {
                self.check_clone_source("CreateSnapshotTableStmt", &c.clone_from);
            }
            Node::CreateSchemaStmt(c) => {
                self.check_collation_name("CreateSchemaStmt", &Type::String, &c.collation_name);
            }
            Node::ColumnDefinition(cd) => self.check_column_definition(cd),
            Node::MatchRecognizePatternExpr(pattern) => {
                if let MatchRecognizePatternExpr::Quantification {
                    lower_bound,
                    upper_bound,
                    ..
                } = pattern
                {
                    for bound in [Some(lower_bound), upper_bound.as_ref()]
                        .into_iter()
                        .flatten()
                    {
                        let node = "MatchRecognizePatternExpr";
                        self.check_expr_type(node, "quantifier bound", bound, &Type::Int64);
                    }
                }
            }
            Node::MergeStmt(m) => self.check_merge_stmt(m),
            Node::InsertStmt(i) => self.check_insert_stmt(i),
            Node::CreateProcedureStmt(c) => self.check_create_procedure(c),
            Node::TableScan(t) => self.check_table_scan(t),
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
            | Node::Connection(_) => {}
            Node::Scan(scan) => {
                self.check_hint_list("Scan", scan.hint_list());
                return self.check_scan(scan, scope);
            }
            Node::Expr(expr) => {
                self.check_expr(expr, scope);
                return scope.visible.clone();
            }
            Node::AnalyticFunctionGroup(group) => {
                self.check_analytic_group(group, scope);
                return scope.visible.clone();
            }
            Node::ResolvedOption(option) => {
                self.check_option(option);
                return scope.visible.clone();
            }
            Node::ComputedColumn(ComputedColumn { column, expr }) => {
                self.check_expr_type("ComputedColumn", "expr", expr, &column.ty);
                return scope.visible.clone();
            }
            Node::MatchRecognizeVariableDefinition(definition) => {
                self.check_expr_type(
                    "MatchRecognizeVariableDefinition",
                    "predicate",
                    &definition.predicate,
                    &Type::Bool,
                );
                return scope.visible.clone();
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
            | Node::MergeWhen(_) => return scope.visible.clone(),
            Node::ColumnDefaultValue(default_value) => report! { self, "ColumnDefaultValue",
                UnrecordedWrittenSql if default_value.sql.is_empty() =>
                    "the SQL of the default expression was not recorded";
            },
            Node::QueryStmt(q) => {
                return self.check_query_output(
                    "QueryStmt",
                    Some(&q.query),
                    &q.output_columns,
                    q.is_value_table,
                );
            }
            Node::ExportDataStmt(export) => {
                return self.check_query_output(
                    "ExportDataStmt",
                    Some(&export.query),
                    &export.output_column_list,
                    export.is_value_table,
                );
            }
            Node::CreateModelAliasedQuery(q) => {
                return self.check_query_output(
                    "CreateModelAliasedQuery",
                    Some(&q.query),
                    &q.output_column_list,
                    false,
                );
            }
            Node::CreateRowAccessPolicyStmt(c) => {
                self.check_expr_type(
                    "CreateRowAccessPolicyStmt",
                    "predicate",
                    &c.predicate,
                    &Type::Bool,
                );
                return IdSet::of(&c.table_scan.column_list);
            }
            Node::GraphElementTable(table) => {
                report! { self, "GraphElementTable",
                    BadGraphReference if table.key_list.is_empty() =>
                        "element table {} declares no key", table.alias;
                }
                return IdSet::of(&table.input_scan.column_list);
            }
            Node::GraphNodeTableReference(reference) => {
                let referenced = &reference.node_table_column_list;
                check_len! { self, "GraphNodeTableReference",
                "edge_table_column_list": reference.edge_table_column_list,
                "node_table_column_list": referenced }
                return scope
                    .visible
                    .with(referenced.iter().filter_map(field_path_root));
            }
            Node::CreateIndexStmt(c) => return self.check_create_index(c),
            Node::LoadDataStmt(load) => return self.check_load_data(load),
            Node::DeleteStmt(d) => {
                self.check_column_access("DeleteStmt", &d.table_scan, &d.column_access_list);
                return IdSet::of(&d.table_scan.column_list);
            }
            Node::TruncateStmt(t) => return IdSet::of(&t.table_scan.column_list),
            Node::UpdateStmt(u) => {
                self.check_column_access("UpdateStmt", &u.table_scan, &u.column_access_list);
                let target = IdSet::of(&u.table_scan.column_list);
                self.check_update_targets("UpdateItem", &u.update_item_list, &target);
                return target.with(u.from_scan.iter().flat_map(Scan::column_list));
            }
            Node::CreateTableStmt(c) => {
                self.check_derived_table_sources(c);
                return self.check_create_table_base("CreateTableStmt", &c.base);
            }
            Node::CreateTableAsSelectStmt(c) => {
                const NODE: &str = "CreateTableAsSelectStmt";
                self.check_query_output(NODE, Some(&c.query), &c.output_column_list, false);
                let columns = self.check_create_table_base(NODE, &c.base);
                return columns.with(c.query.column_list());
            }
            Node::CreateExternalTableStmt(c) => return self.check_create_external_table(c),
            Node::CreateModelStmt(c) => return self.check_create_model(c),
            Node::CreateFunctionStmt(c) => return self.check_create_function(c),
            Node::CreateTableFunctionStmt(c) => return self.check_create_table_function(c),
            Node::CreateViewStmt(c) => return self.check_create_view("CreateViewStmt", &c.base),
            Node::CreateMaterializedViewStmt(c) => return self.check_create_materialized_view(c),
        }
        IdSet::default()
    }

    /// Checks the output columns of a statement's query, and returns the query's columns.
    pub(super) fn check_query_output(
        &mut self,
        node: &'static str,
        query: Option<&Scan>,
        outputs: &[OutputColumn],
        is_value_table: bool,
    ) -> IdSet {
        let produced = IdSet::of(query.map_or_default(Scan::column_list));
        self.check_output_columns(node, outputs, &produced);
        if is_value_table && query.is_some() {
            self.check_value_table_output(node, outputs);
        }
        produced
    }

    fn check_call_stmt(&mut self, call: &CallStmt) {
        let Some(procedure) = call.system_procedure else {
            return;
        };
        let count = call.argument_list.len();
        report! { self, "CallStmt",
            ContradictoryStatementModifiers if !procedure.accepts_arity(count)
                || call.signature != procedure.signature(count)
                || call.procedure_name_path != procedure.name_path() =>
                "system procedure identity, signature and arguments disagree";
        }
        let field = match procedure {
            SystemProcedure::AbortSession => "session_id",
            SystemProcedure::RefreshMaterializedView => "materialized_view_name",
        };
        for argument in &call.argument_list {
            self.check_expr_type("CallStmt", field, &argument.expr, &Type::String);
        }
    }

    fn check_name_path(&mut self, node: &'static str, path: &[String], what: &str) {
        report! { self, node,
            MalformedFieldPath if path.is_empty() => "{what} name path with no parts";
        }
    }

    fn check_entity_type(&mut self, node: &'static str, entity_type: &str) {
        let known = crate::bigquery::entity::Entity::of(entity_type).is_some();
        report! { self, node, UnknownEntityType if !known => "the entity type {entity_type}" }
    }

    fn check_insert_stmt(&mut self, i: &InsertStmt) {
        self.check_column_access("InsertStmt", &i.table_scan, &i.column_access_list);
        self.check_insert_columns("InsertStmt", &i.insert_column_list, &i.table_scan);
        match &i.source {
            InsertSource::Query {
                query,
                output_column_list,
            } => {
                let produced = IdSet::of(query.column_list());
                for column in output_column_list {
                    report! { self, "InsertStmt",
                        ColumnNotVisible if !produced.contains(column.id) =>
                            "query output column {} is not produced by the query", Named(column);
                    }
                }
                check_len! { self, "InsertStmt", "insert_column_list": i.insert_column_list,
                "query_output_column_list": output_column_list }
            }
            InsertSource::Rows(rows) => {
                for (at, row) in rows.iter().enumerate() {
                    check_len! { self, "InsertRow", "insert_column_list": i.insert_column_list,
                    "row_list[{at}].value_list": row.value_list }
                }
            }
        }
    }

    fn check_insert_columns(
        &mut self,
        node: &'static str,
        columns: &[ResolvedColumn],
        target: &TableScan,
    ) {
        let target = IdSet::of(&target.column_list);
        for column in columns {
            self.check_type(node, column);
            report! { self, node,
                ColumnNotVisible if !target.contains(column.id) =>
                    "insert column {} is not a column of the target scan", Named(column);
            }
        }
    }

    fn check_merge_stmt(&mut self, m: &MergeStmt) {
        self.check_column_access("MergeStmt", &m.table_scan, &m.column_access_list);
        self.check_expr_type("MergeStmt", "merge_expr", &m.merge_expr, &Type::Bool);
        let target = IdSet::of(&m.table_scan.column_list);
        for (at, when) in m.when_clause_list.iter().enumerate() {
            if let Some(expr) = &when.match_expr {
                let field = format!("when_clause_list[{at}].match_expr");
                self.check_expr_type("MergeWhen", &field, expr, &Type::Bool);
            }
            let action = when.action_type;
            let inserts = action == MergeActionType::Insert;
            let updates = action == MergeActionType::Update;
            let without_target = when.match_type == MergeMatchType::NotMatchedByTarget;
            report! { self, "MergeWhen",
                TypeMismatch if inserts != without_target =>
                    "{action:?} action at index {at} for rows matched by {:?}", when.match_type;
                LengthMismatch if inserts != when.insert_row.is_some()
                    || !inserts && !when.insert_column_list.is_empty() =>
                    "INSERT fields do not fit the {action:?} action at index {at}";
                LengthMismatch if updates == when.update_item_list.is_empty() =>
                    "update_item_list does not fit the {action:?} action at index {at}";
            }
            if let Some(row) = &when.insert_row {
                check_len! { self, "MergeWhen", "insert_column_list": when.insert_column_list,
                "insert_row.value_list": row.value_list }
            }
            self.check_insert_columns("MergeWhen", &when.insert_column_list, &m.table_scan);
            self.check_update_targets("MergeWhen", &when.update_item_list, &target);
        }
    }

    fn check_column_access(
        &mut self,
        node: &'static str,
        target: &TableScan,
        accesses: &[ObjectAccess],
    ) {
        check_len! { self, node,
        "table_scan.column_list": target.column_list, "column_access_list": accesses }
    }

    fn check_update_targets(
        &mut self,
        node: &'static str,
        items: &[UpdateItem],
        target_columns: &IdSet,
    ) {
        for UpdateItem { target, .. } in items {
            match field_path_root(target) {
                Some(column) => report! { self, node,
                    ColumnNotVisible if !target_columns.contains(column.id) =>
                        "SET target {} is not a column of the target scan", Named(column);
                },
                None => report! { self, node,
                    MalformedFieldPath =>
                        "SET target of type {} is not a chain of field accesses over a column \
                         reference", target.ty();
                },
            }
        }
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
    fn an_undrop_snapshot_the_bigquery_layer_never_builds_is_reported() {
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
             rejected, so no resolved tree may carry that snapshot",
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
