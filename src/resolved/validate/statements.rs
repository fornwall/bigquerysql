use super::{IdSet, Scope, Validator};
use crate::resolved::visit::Node;
use crate::resolved::*;
use crate::types::Type;

impl Validator<'_> {
    /// Checks the node itself and returns the columns its children can refer to, for those
    /// `walk` gives no scope of their own.
    pub(super) fn check_node(&mut self, node: Node<'_>, scope: &Scope) -> IdSet {
        match node {
            Node::Scan(scan) => return self.check_scan(scan, scope),
            Node::TableScan(t) => self.check_table_scan(t),
            Node::Expr(expr) => {
                self.check_expr(expr, scope);
                return scope.visible.clone();
            }
            Node::AnalyticFunctionGroup(group) => {
                self.check_analytic_group(group, scope);
                return scope.visible.clone();
            }
            Node::ComputedColumn(ComputedColumn { column, expr }) => {
                self.check_expr_type("expr", expr, &column.ty);
                return scope.visible.clone();
            }
            Node::MatchRecognizeVariableDefinition(definition) => {
                self.check_expr_type("predicate", &definition.predicate, &Type::Bool);
                return scope.visible.clone();
            }
            Node::ResolvedOption(_)
            | Node::UnpivotArg(_)
            | Node::InsertRow(_)
            | Node::DmlValue(_)
            | Node::UpdateItem(_)
            | Node::MeasureGroup(_)
            | Node::GroupingSet(_)
            | Node::GroupingSetMultiColumn(_)
            | Node::GraphPropertyDefinition(_)
            | Node::IndexItem(_)
            | Node::AlterAction(AlterAction::AddColumn(_))
            | Node::MergeWhen(_) => return scope.visible.clone(),
            Node::QueryStmt(q) => {
                let query = Some(&q.query);
                return self.check_query_output(query, &q.output_columns, q.is_value_table);
            }
            Node::ExportDataStmt(e) => {
                let query = Some(&e.query);
                return self.check_query_output(query, &e.output_column_list, e.is_value_table);
            }
            Node::CreateModelAliasedQuery(q) => {
                return self.check_query_output(Some(&q.query), &q.output_column_list, false);
            }
            Node::CreateModelStmt(c) => {
                let inputs = c.input_column_definition_list.iter();
                let columns = inputs.chain(&c.output_column_definition_list);
                return self
                    .check_query_output(c.query.as_ref(), &c.output_column_list, false)
                    .with(columns.map(|definition| &definition.column));
            }
            Node::CreateTableFunctionStmt(c) => {
                let query = c.query.as_ref();
                return self.check_query_output(query, &c.output_column_list, c.is_value_table);
            }
            Node::CreateFunctionStmt(c) => {
                if let (Some(body), Some(result)) = (&c.function_expression, &c.signature.result) {
                    self.check_expr_type("function_expression", body, result);
                }
                let aggregates = c.aggregate_expression_list.iter();
                return IdSet::of(aggregates.map(|computed| &computed.column));
            }
            Node::CreateViewStmt(CreateViewStmt { base, .. })
            | Node::CreateMaterializedViewStmt(CreateMaterializedViewStmt { base, .. }) => {
                return self.check_view(base);
            }
            Node::CreateTableStmt(c) => return self.check_table(&c.base),
            Node::CreateTableAsSelectStmt(c) => {
                self.check_query_output(Some(&c.query), &c.output_column_list, false);
                return self.check_table(&c.base).with(c.query.column_list());
            }
            Node::CreateExternalTableStmt(CreateExternalTableStmt {
                base,
                with_partition_columns,
            })
            | Node::LoadDataStmt(LoadDataStmt {
                base,
                with_partition_columns,
                ..
            }) => {
                let partitions = with_partition_columns.iter();
                let partitions = partitions.flat_map(|with| &with.column_definition_list);
                return self
                    .check_table(base)
                    .with(partitions.map(|definition| &definition.column));
            }
            Node::CreateSchemaStmt(c) => {
                self.check_collation_name(&Type::String, &c.collation_name);
            }
            Node::CreateIndexStmt(c) => return IdSet::of(&c.table_scan.column_list),
            Node::CreateRowAccessPolicyStmt(c) => {
                self.check_expr_type("predicate", &c.predicate, &Type::Bool);
                return IdSet::of(&c.table_scan.column_list);
            }
            Node::ColumnDefinition(definition) => {
                if let Some(annotations) = &definition.annotations {
                    self.check_annotations(&definition.ty, annotations);
                }
                if let Some(generated) = &definition.generated {
                    let expression = &generated.expression;
                    self.check_expr_type("generated column", expression, &definition.ty);
                }
                if let Some(default) = &definition.default_value {
                    let expression = &default.checked_expression;
                    self.check_expr_type("default value", expression, &definition.ty);
                }
                return scope.visible.clone();
            }
            Node::AlterObjectStmt(alter) => {
                let added = alter
                    .alter_action_list
                    .iter()
                    .filter_map(|action| match action {
                        AlterAction::AddColumn(add) => Some(&add.column_definition.column),
                        _ => None,
                    });
                let scan = alter.table_scan.iter();
                return IdSet::of(scan.flat_map(|scan| &scan.column_list)).with(added);
            }
            Node::GraphElementTable(table) => return IdSet::of(&table.input_scan.column_list),
            Node::GraphNodeTableReference(reference) => {
                let referenced = &reference.node_table_column_list;
                check_len! { self,
                    "edge_table_column_list": reference.edge_table_column_list,
                    "node_table_column_list": referenced
                }
                return scope
                    .visible
                    .with(referenced.iter().filter_map(field_path_root));
            }
            Node::AssertStmt(stmt) => {
                self.check_expr_type("expression", &stmt.expression, &Type::Bool);
            }
            Node::TruncateStmt(t) => return IdSet::of(&t.table_scan.column_list),
            Node::DeleteStmt(d) => return IdSet::of(&d.table_scan.column_list),
            Node::UpdateStmt(u) => {
                let target = IdSet::of(&u.table_scan.column_list);
                self.check_update_targets(&u.update_item_list, &target);
                return target.with(u.from_scan.iter().flat_map(Scan::column_list));
            }
            Node::InsertStmt(i) => self.check_insert(i),
            Node::MergeStmt(m) => self.check_merge(m),
            Node::Statement(_)
            | Node::CallStmt(_)
            | Node::DropRowAccessPolicyStmt(_)
            | Node::CreatePropertyGraphStmt(_)
            | Node::AlterAction(_)
            | Node::CreateEntityStmt(_)
            | Node::AlterEntityStmt(_)
            | Node::DropEntityStmt(_)
            | Node::AlterIndexStmt(_)
            | Node::ExportModelStmt(_)
            | Node::CreateConnectionStmt(_)
            | Node::CreateExternalSchemaStmt(_)
            | Node::UndropStmt(_)
            | Node::CreateSnapshotTableStmt(_)
            | Node::CreateProcedureStmt(_)
            | Node::MatchRecognizePatternExpr(_)
            | Node::ColumnDefaultValue(_)
            | Node::CallArgument(_)
            | Node::TransactionStmt(_)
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
            | Node::DropIndexStmt(_)
            | Node::GrantOrRevokeStmt(_)
            | Node::Privilege(_)
            | Node::ObjectUnit(_)
            | Node::GraphElementLabel(_)
            | Node::GraphPropertyDeclaration(_)
            | Node::WithPartitionColumns(_)
            | Node::Connection(_) => {}
        }
        IdSet::default()
    }

    /// Checks the output columns of a statement's query, and returns the query's columns.
    fn check_query_output(
        &mut self,
        query: Option<&Scan>,
        outputs: &[OutputColumn],
        is_value_table: bool,
    ) -> IdSet {
        let produced = IdSet::of(query.map_or_default(Scan::column_list));
        let columns = outputs.iter().map(|output| &output.column);
        self.check_produced("outputs", columns, &produced);
        report! { self,
            if is_value_table && query.is_some() && outputs.len() != 1 =>
                "a value table has {} output columns, not one", outputs.len();
        }
        produced
    }

    fn check_view(&mut self, base: &CreateViewBase) -> IdSet {
        let (outputs, definitions) = (&base.output_column_list, &base.column_definition_list);
        check_len! { self, "output_column_list": outputs, "column_definition_list": definitions }
        for (output, definition) in outputs.iter().zip(definitions) {
            self.check_column_type("output", &output.column, &definition.ty);
        }
        self.check_query_output(base.query.as_ref(), outputs, base.is_value_table)
            .with(definitions.iter().map(|definition| &definition.column))
    }

    fn check_table(&mut self, base: &CreateTableBase) -> IdSet {
        self.check_collation_name(&Type::String, &base.collation_name);
        let columns = base.column_definition_list.len();
        if let Some(key) = &base.primary_key {
            check_len! { self,
                "primary_key.column_offset_list": key.column_offset_list,
                "primary_key.column_name_list": key.column_name_list
            }
            self.check_offsets(&key.column_offset_list, columns);
        }
        for key in &base.foreign_key_list {
            let referencing = &key.referencing_column_offset_list;
            let referenced = &key.referenced_column_offset_list;
            check_len! { self,
                "foreign_key.referencing_column_offset_list": referencing,
                "foreign_key.referenced_column_offset_list": referenced
            }
            self.check_offsets(referencing, columns);
            self.check_offsets(referenced, key.referenced_table.columns.len());
        }
        let columns = base.column_definition_list.iter();
        IdSet::of(&base.pseudo_column_list).with(columns.map(|definition| &definition.column))
    }

    fn check_offsets(&mut self, offsets: &[usize], columns: usize) {
        for offset in offsets {
            report! { self,
                if *offset >= columns => "a key names column {offset} of {columns}";
            }
        }
    }

    fn check_annotations(&mut self, ty: &Type, annotations: &ColumnAnnotations) {
        self.check_collation_name(ty, &annotations.collation_name);
        let (parameters, children) = (&annotations.type_parameters, &annotations.child_list);
        let child_types: Vec<&Type> = match ty {
            Type::Array(element) => vec![element],
            Type::Struct(fields) => fields.iter().map(|field| &field.ty).collect(),
            _ => Vec::new(),
        };
        report! { self,
            if !parameters.is_compatible_with(ty) =>
                "type parameters {parameters:?} cannot annotate type {ty}";
            if children.len() > child_types.len() =>
                "child_list has {} entries, which type {ty} cannot describe", children.len();
        }
        for (ty, child) in child_types.into_iter().zip(children) {
            self.check_annotations(ty, child);
        }
    }

    fn check_insert(&mut self, i: &InsertStmt) {
        let columns = &i.insert_column_list;
        self.check_produced(
            "inserts into",
            columns,
            &IdSet::of(&i.table_scan.column_list),
        );
        match &i.source {
            InsertSource::Query {
                query,
                output_column_list,
            } => {
                let produced = IdSet::of(query.column_list());
                self.check_produced("inserts", output_column_list, &produced);
                check_len! { self,
                    "insert_column_list": columns,
                    "output_column_list": output_column_list
                }
            }
            InsertSource::Rows(rows) => {
                for row in rows {
                    check_len! { self,
                        "insert_column_list": columns,
                        "value_list": row.value_list
                    }
                }
            }
        }
    }

    fn check_merge(&mut self, m: &MergeStmt) {
        self.check_expr_type("merge_expr", &m.merge_expr, &Type::Bool);
        let target = IdSet::of(&m.table_scan.column_list);
        for when in &m.when_clause_list {
            if let Some(expr) = &when.match_expr {
                self.check_expr_type("match_expr", expr, &Type::Bool);
            }
            if let Some(row) = &when.insert_row {
                check_len! { self,
                    "insert_column_list": when.insert_column_list,
                    "insert_row.value_list": row.value_list
                }
            }
            self.check_produced("inserts into", &when.insert_column_list, &target);
            self.check_update_targets(&when.update_item_list, &target);
        }
    }

    fn check_update_targets(&mut self, items: &[UpdateItem], target_columns: &IdSet) {
        for UpdateItem { target, .. } in items {
            match field_path_root(target) {
                Some(column) => self.check_produced("sets", [column], target_columns),
                None => report! { self,
                    "SET target of type {} is not a chain of field accesses over a column \
                         reference", target.ty();
                },
            }
        }
    }
}

/// The column a chain of field accesses starts from.
fn field_path_root(mut expr: &Expr) -> Option<&ResolvedColumn> {
    while let Expr::GetStructField { expr: input, .. } | Expr::GetJsonField { expr: input, .. } =
        expr
    {
        expr = input;
    }
    match expr {
        Expr::ColumnRef { column, .. } => Some(column),
        _ => None,
    }
}
