use super::*;
use crate::catalog::{
    Column, TableValuedFunctionArgumentKind, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::encoding::literal::to_string_literal;

impl Statement {
    pub(super) fn dump(&self, d: &mut Dumper) {
        d.hints("hints", self.hint_list());
        d.node(|d| {
            write!(d, "{}", self.node_name());
            self.dump_fields(d);
        });
    }

    fn dump_fields(&self, d: &mut Dumper) {
        match self {
            Statement::Query(s) => {
                d.output_columns(&s.output_columns);
                d.flag("is_value_table", s.is_value_table);
                s.query.dump(d);
            }
            Statement::Insert(s) => {
                let mode = s.insert_mode;
                d.optional(
                    "insert_mode",
                    (mode != InsertMode::OrError).then(|| mode.label()),
                );
                line!(d, "insert_column_list: {}", columns(&s.insert_column_list));
                d.modified_rows(&s.column_access_list, &s.assert_rows_modified);
                d.tables("table_scan", [&s.table_scan]);
                match &s.source {
                    InsertSource::Rows(row_list) => {
                        for row in row_list {
                            d.node(|d| {
                                write!(d, "InsertRow");
                                d.dml_values("value", &row.value_list);
                            });
                        }
                    }
                    InsertSource::Query {
                        query,
                        output_column_list,
                    } => {
                        let output = columns(output_column_list);
                        line!(d, "query_output_column_list: {output}");
                        d.scans("query", [query]);
                    }
                }
            }
            Statement::Delete(s) => {
                d.modified_rows(&s.column_access_list, &s.assert_rows_modified);
                d.expr("where_expr", &s.where_expr);
                d.tables("table_scan", [&s.table_scan]);
            }
            Statement::Update(s) => {
                d.modified_rows(&s.column_access_list, &s.assert_rows_modified);
                d.expr("where_expr", &s.where_expr);
                d.update_items(&s.update_item_list);
                d.tables("table_scan", [&s.table_scan]);
                d.scans("from_scan", &s.from_scan);
            }
            Statement::Merge(s) => {
                d.modified_rows(&s.column_access_list, &None);
                d.expr("merge_expr", &s.merge_expr);
                d.tables("table_scan", [&s.table_scan]);
                d.scans("from_scan", [&s.from_scan]);
                for when in &s.when_clause_list {
                    d.node(|d| when.dump(d));
                }
            }
            Statement::Truncate(s) => d.tables("table_scan", [&s.table_scan]),
            Statement::CreateTable(s) => {
                s.base.dump(d);
                d.scans("clone_from", s.clone_from.as_deref());
                d.scans("copy_from", s.copy_from.as_deref());
                d.expr_block("partition_by_list", &s.partition_by_list);
                d.expr_block("cluster_by_list", &s.cluster_by_list);
            }
            Statement::CreateTableAsSelect(s) => {
                s.base.dump(d);
                d.expr_block("partition_by_list", &s.partition_by_list);
                d.expr_block("cluster_by_list", &s.cluster_by_list);
                d.output_columns(&s.output_column_list);
                d.scans("query", [&s.query]);
            }
            Statement::CreateExternalTable(s) => {
                s.base.dump(d);
                if let Some(partition_columns) = &s.with_partition_columns {
                    d.node(|d| {
                        write!(d, "with_partition_columns:");
                        d.column_definitions(&partition_columns.column_definition_list);
                    });
                }
            }
            Statement::CreateModel(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
                d.flag("is_remote", s.is_remote);
                d.connection(&s.connection);
                for (label, list) in [
                    (
                        "input_column_definition_list",
                        &s.input_column_definition_list,
                    ),
                    (
                        "output_column_definition_list",
                        &s.output_column_definition_list,
                    ),
                ] {
                    d.block(label, list, |d, definition| {
                        d.column_definitions(std::slice::from_ref(definition));
                    });
                }
                d.output_columns(&s.output_column_list);
                d.scans("query", &s.query);
                for aliased in &s.aliased_query_list {
                    d.node(|d| {
                        write!(d, "aliased_query {}:", aliased.alias);
                        d.output_columns(&aliased.output_column_list);
                        d.scans("query", [&aliased.query]);
                    });
                }
            }
            Statement::CreateView(s) => s.base.dump(d),
            Statement::CreateMaterializedView(s) => {
                s.base.dump(d);
                d.expr_block("partition_by_list", &s.partition_by_list);
                d.expr_block("cluster_by_list", &s.cluster_by_list);
                d.tables("replica_source", &s.replica_source);
            }
            Statement::CreateFunction(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
                line!(d, "signature: {}", function_signature(&s.signature));
                d.flag("is_aggregate", s.is_aggregate);
                line!(d, "language: {}", s.language);
                line!(d, "code: {}", s.code);
                d.flag("has_explicit_return_type", s.has_explicit_return_type);
                d.security("sql_security", s.sql_security);
                let determinism = s.determinism_level;
                let is_declared = determinism != DeterminismLevel::Unspecified;
                d.optional(
                    "determinism_level",
                    is_declared.then(|| determinism.label()),
                );
                d.computed_columns("aggregate: ", &s.aggregate_expression_list);
                d.exprs("function_expression", &s.function_expression);
            }
            Statement::CreateTableFunction(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
                line!(
                    d,
                    "argument_name_list: [{}]",
                    s.argument_name_list.join(", ")
                );
                line!(d, "signature: {}", table_function_signature(&s.signature));
                line!(d, "language: {}", s.language);
                line!(d, "code: {}", s.code);
                d.flag("has_explicit_return_schema", s.has_explicit_return_schema);
                d.flag("is_value_table", s.is_value_table);
                d.security("sql_security", s.sql_security);
                d.output_columns(&s.output_column_list);
                d.scans("query", &s.query);
            }
            Statement::CreateProcedure(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
                line!(
                    d,
                    "argument_name_list: [{}]",
                    s.argument_name_list.join(", ")
                );
                line!(d, "signature: {}", procedure_signature(&s.signature));
                if !s.procedure_body.is_empty() {
                    line!(
                        d,
                        "procedure_body: {}",
                        to_string_literal(&s.procedure_body)
                    );
                }
                for (label, text) in [("language", &s.language), ("code", &s.code)] {
                    d.optional(label, (!text.is_empty()).then_some(text));
                }
                d.security("external_security", s.external_security);
            }
            Statement::CreateSnapshotTable(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
                d.scans("clone_from", [&s.clone_from]);
            }
            Statement::CreateSchema(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
            }
            Statement::CreatePropertyGraph(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &[]);
                d.block("node_table_list", &s.node_table_list, |d, table| {
                    d.node(|d| table.dump(d));
                });
                d.block("edge_table_list", &s.edge_table_list, |d, table| {
                    d.node(|d| table.dump(d));
                });
                d.block("label_list", &s.label_list, |d, label| {
                    line!(
                        d,
                        "GraphElementLabel(name=\"{}\", property_declaration_name_list=[{}])",
                        label.name,
                        label.property_declaration_name_list.join(", ")
                    );
                });
                let declarations = &s.property_declaration_list;
                d.block(
                    "property_declaration_list",
                    declarations,
                    |d, declaration| {
                        line!(
                            d,
                            "GraphPropertyDeclaration(name=\"{}\", type={})",
                            declaration.name,
                            declaration.ty
                        );
                    },
                );
            }
            Statement::CreateRowAccessPolicy(s) => {
                d.suffix(" ", &s.name);
                write!(d, " ON {}", s.target_name_path.join("."));
                if s.create_mode != CreateMode::CreateDefault {
                    write!(d, " {}", s.create_mode.label());
                }
                d.exprs("grantee", &s.grantee_expr_list);
                d.tables("table_scan", [&s.table_scan]);
                d.expr("predicate", &s.predicate);
                line!(d, "predicate_str: {}", s.predicate_str);
            }
            Statement::DropRowAccessPolicy(s) => {
                let policy = if s.is_drop_all { "ALL" } else { &s.name };
                let target = s.target_name_path.join(".");
                write!(d, " {policy} ON {target}{}", if_exists(s.is_if_exists));
            }
            Statement::Grant(GrantStmt {
                hint_list: _,
                privilege_list,
                object_type_list,
                name_path,
                grantee_expr_list,
            })
            | Statement::Revoke(RevokeStmt {
                hint_list: _,
                privilege_list,
                object_type_list,
                name_path,
                grantee_expr_list,
            }) => {
                d.suffix(" ON ", &object_type_list.join(" "));
                write!(d, " {}", name_path.join("."));
                if privilege_list.is_empty() {
                    line!(d, "privilege_list: ALL");
                }
                for privilege in privilege_list {
                    line!(d, "Privilege {}", privilege.action_type);
                    if !privilege.unit_list.is_empty() {
                        let units = joined(&privilege.unit_list, ", ", |f, unit| {
                            f.write_str(&unit.name_path.join("."))
                        });
                        write!(d, "({units})");
                    }
                }
                d.exprs("grantee", grantee_expr_list);
            }
            Statement::Drop(s) => {
                write!(d, " {}", s.object_type);
                d.object(&s.name_path, s.is_if_exists);
                if s.drop_mode != DropMode::Unspecified {
                    write!(d, " {}", s.drop_mode.label());
                }
            }
            Statement::DropFunction(s) => {
                write!(d, " {}", s.name_path.join("."));
                if let Some(types) = &s.argument_types {
                    write!(d, "({})", joined(types, ", ", |f, ty| write!(f, "{ty}")));
                }
                write!(d, "{}", if_exists(s.is_if_exists));
            }
            Statement::DropTableFunction(s) => d.object(&s.name_path, s.is_if_exists),
            Statement::DropMaterializedView(s) => d.object(&s.name_path, s.is_if_exists),
            Statement::DropSnapshotTable(s) => d.object(&s.name_path, s.is_if_exists),
            Statement::CreateEntity(s) => {
                d.created(&s.name_path, s.create_scope, s.create_mode, &[]);
                line!(d, "entity_type: {}", s.entity_type);
                d.optional("entity_body_json", s.entity_body_json.as_ref());
                let body_text = s.entity_body_text.as_deref().map(to_string_literal);
                d.optional("entity_body_text", body_text);
                d.options("option_list", &s.option_list);
            }
            Statement::AlterEntity(s) => {
                if !s.name_path.is_empty() {
                    d.object(&s.name_path, s.is_if_exists);
                }
                line!(d, "entity_type: {}", s.entity_type);
                d.alter_actions(&s.alter_action_list);
            }
            Statement::AlterObject(s) => {
                d.object(&s.name_path, s.is_if_exists);
                d.alter_actions(&s.alter_action_list);
            }
            Statement::AlterTableSetOptions(s) => {
                d.object(&s.name_path, s.is_if_exists);
                d.options("option_list", &s.option_list);
            }
            Statement::CreateIndex(s) => {
                write!(
                    d,
                    " {} ON {} {}{}",
                    s.name_path.join("."),
                    s.table_name_path.join("."),
                    s.index_type.label(),
                    text_if(s.index_all_columns, " ALL COLUMNS")
                );
                if s.create_mode != CreateMode::CreateDefault {
                    write!(d, " {}", s.create_mode.label());
                }
                d.tables("table_scan", [&s.table_scan]);
                d.block("index_item_list", &s.index_item_list, |d, item| {
                    d.expr("IndexItem", &item.column_ref);
                });
                d.expr_block("storing_expression_list", &s.storing_expression_list);
                d.options("option_list", &s.option_list);
            }
            Statement::AlterIndex(s) => {
                write!(d, " {}", s.name_path.join("."));
                d.suffix(" ON ", &s.table_name_path.join("."));
                write!(d, " {}{}", s.index_type.label(), if_exists(s.is_if_exists));
                d.tables("table_scan", &s.table_scan);
                d.alter_actions(&s.alter_action_list);
            }
            Statement::DropIndex(s) => {
                write!(d, " {}", s.name);
                d.suffix(" ON ", &s.table_name_path.join("."));
                write!(d, " {}{}", s.index_type.label(), if_exists(s.is_if_exists));
            }
            Statement::ExportData(s) => {
                write!(d, "{}", text_if(s.is_value_table, " value_table"));
                d.options("option_list", &s.option_list);
                d.output_columns(&s.output_column_list);
                d.scans("query", [&s.query]);
            }
            Statement::ExportModel(s) => {
                write!(d, " {}", s.model_name_path.join("."));
                d.options("option_list", &s.option_list);
            }
            Statement::LoadData(s) => {
                write!(d, " {}", s.insertion_mode.label());
                s.base.dump(d);
                d.expr_block("partition_by_list", &s.partition_by_list);
                d.expr_block("cluster_by_list", &s.cluster_by_list);
                d.options("from_files_option_list", &s.from_files_option_list);
            }
            Statement::CreateConnection(s) => {
                let scope = CreateScope::CreateDefaultScope;
                d.created(&s.name_path, scope, s.create_mode, &s.option_list);
            }
            Statement::CreateExternalSchema(s) => {
                d.connection(&s.connection);
                d.created(&s.name_path, s.create_scope, s.create_mode, &s.option_list);
            }
            Statement::Undrop(s) => {
                write!(d, " {}", s.schema_object_kind);
                line!(d, "name_path: {}", s.name_path.join("."));
                d.flag("is_if_not_exists", s.is_if_not_exists);
                d.exprs("for_system_time_expr", &s.for_system_time_expr);
                d.options("option_list", &s.option_list);
            }
            Statement::Assert(s) => {
                d.expr("expression", &s.expression);
                let description = &s.description;
                d.optional(
                    "description",
                    (!description.is_empty()).then_some(description),
                );
            }
            Statement::Call(s) => {
                line!(d, "procedure: {}", s.procedure_name_path.join("."));
                d.exprs(
                    "argument",
                    s.argument_list.iter().map(|argument| &argument.expr),
                );
            }
            Statement::Begin(_) | Statement::Commit(_) | Statement::Rollback(_) => {}
        }
    }
}

fn if_exists(is_if_exists: bool) -> &'static str {
    text_if(is_if_exists, " IF EXISTS")
}

impl Dumper<'_> {
    fn suffix(&mut self, prefix: &str, text: &str) {
        if !text.is_empty() {
            write!(self, "{prefix}{text}");
        }
    }

    /// The name of the object a statement alters or drops.
    fn object(&mut self, name_path: &[String], is_if_exists: bool) {
        write!(self, " {}{}", name_path.join("."), if_exists(is_if_exists));
    }

    /// What every `CREATE` states about the new object.
    fn created(
        &mut self,
        name_path: &[String],
        scope: CreateScope,
        mode: CreateMode,
        options: &[ResolvedOption],
    ) {
        line!(self, "name_path: {}", name_path.join("."));
        let has_scope = scope != CreateScope::CreateDefaultScope;
        self.optional("create_scope", has_scope.then(|| scope.label()));
        let has_mode = mode != CreateMode::CreateDefault;
        self.optional("create_mode", has_mode.then(|| mode.label()));
        self.options("option_list", options);
    }

    fn security(&mut self, name: &str, security: SqlSecurity) {
        let is_specified = security != SqlSecurity::Unspecified;
        self.optional(name, is_specified.then(|| security.label()));
    }

    fn connection(&mut self, connection: &Option<Connection>) {
        let name = connection.as_ref().map(|c| c.connection.full_name());
        self.optional("connection", name);
    }

    fn tables<'t>(&mut self, label: &str, tables: impl IntoIterator<Item = &'t TableScan>) {
        for table in tables {
            self.node(|d| {
                write!(d, "{label}:");
                d.node(|d| table.dump(d));
            });
        }
    }

    fn output_columns(&mut self, output_columns: &[OutputColumn]) {
        self.block("output_columns", output_columns, |d, output| {
            let c = &output.column;
            line!(d, "{} := {} [{}]", output.name, column(c), c.ty);
        });
    }

    fn modified_rows(&mut self, access: &[ObjectAccess], expected: &Option<AssertRowsModified>) {
        let space = text_if(!access.is_empty(), " ");
        let labels = joined(access, ", ", |f, access| f.write_str(access.label()));
        line!(self, "column_access_list:{space}{labels}");
        let rows = expected.as_ref().map(|expected| &expected.rows);
        self.exprs("assert_rows_modified", rows);
    }

    fn dml_values<'v>(&mut self, label: &str, values: impl IntoIterator<Item = &'v DmlValue>) {
        for value in values {
            match value {
                DmlValue::Value(expr) => self.expr(label, expr),
                DmlValue::Default(ty) => line!(self, "{label}: DMLDefault [{ty}]"),
            }
        }
    }

    fn update_items(&mut self, items: &[UpdateItem]) {
        for item in items {
            self.node(|d| {
                write!(d, "UpdateItem");
                d.expr("target", &item.target);
                d.dml_values("set_value", [&item.set_value]);
            });
        }
    }

    fn column_definitions(&mut self, definitions: &[ColumnDefinition]) {
        for definition in definitions {
            self.node(|d| {
                write!(
                    d,
                    "ColumnDefinition {} [{}] := {}",
                    definition.name,
                    definition.ty,
                    column(&definition.column)
                );
                if let Some(annotations) = &definition.annotations {
                    annotations.dump(d);
                }
                if let Some(default_value) = &definition.default_value {
                    default_value.dump(d);
                }
            });
        }
    }

    fn alter_actions(&mut self, actions: &[AlterAction]) {
        for action in actions {
            self.node(|d| action.dump(d));
        }
    }
}

impl MergeWhen {
    fn dump(&self, d: &mut Dumper) {
        write!(
            d,
            "MergeWhen {} {}",
            self.match_type.label(),
            self.action_type.label()
        );
        d.exprs("match_expr", &self.match_expr);
        if self.action_type == MergeActionType::Insert {
            let inserted = columns(&self.insert_column_list);
            line!(d, "insert_column_list: {inserted}");
            d.dml_values(
                "value",
                self.insert_row.iter().flat_map(|row| &row.value_list),
            );
        }
        d.update_items(&self.update_item_list);
    }
}

impl CreateTableBase {
    fn dump(&self, d: &mut Dumper) {
        d.created(
            &self.name_path,
            self.create_scope,
            self.create_mode,
            &self.option_list,
        );
        d.column_definitions(&self.column_definition_list);
        if !self.pseudo_column_list.is_empty() {
            line!(
                d,
                "pseudo_column_list: {}",
                columns(&self.pseudo_column_list)
            );
        }
        if let Some(primary_key) = &self.primary_key {
            d.node(|d| primary_key.dump(d));
        }
        for foreign_key in &self.foreign_key_list {
            d.node(|d| foreign_key.dump(d));
        }
        d.optional(
            "like_table",
            self.like_table.as_ref().map(|like| like.table.name()),
        );
        d.connection(&self.connection);
    }
}

impl CreateViewBase {
    fn dump(&self, d: &mut Dumper) {
        d.created(
            &self.name_path,
            self.create_scope,
            self.create_mode,
            &self.option_list,
        );
        d.output_columns(&self.output_column_list);
        d.flag("recursive", self.recursive);
        d.flag("has_explicit_columns", self.has_explicit_columns);
        d.security("sql_security", self.sql_security);
        d.column_definitions(&self.column_definition_list);
        if let Some(query) = &self.query {
            line!(d, "sql: {}", self.sql);
            d.scans("query", [query]);
        }
    }
}

impl PrimaryKey {
    fn dump(&self, d: &mut Dumper) {
        write!(d, "primary_key: [{}]", self.column_name_list.join(", "));
        write!(d, "{}", text_if(self.unenforced, " NOT ENFORCED"));
        d.suffix(" CONSTRAINT ", &self.constraint_name);
        d.options("option_list", &self.option_list);
    }
}

impl ForeignKey {
    fn dump(&self, d: &mut Dumper) {
        write!(
            d,
            "foreign_key: [{}] REFERENCES {} {:?} MATCH {} ON UPDATE {} ON DELETE {} {}ENFORCED",
            self.referencing_column_list.join(", "),
            self.referenced_table.name(),
            self.referenced_column_offset_list,
            self.match_mode.label(),
            self.update_action.label(),
            self.delete_action.label(),
            text_if(!self.enforced, "NOT "),
        );
        d.suffix(" CONSTRAINT ", &self.constraint_name);
        d.options("option_list", &self.option_list);
    }
}

impl ColumnAnnotations {
    fn dump(&self, d: &mut Dumper) {
        d.flag("not_null", self.not_null);
        d.optional("type_parameters", self.type_parameters.debug_string());
        d.options("option_list", &self.option_list);
        for (i, child) in self.child_list.iter().enumerate() {
            d.node(|d| {
                write!(d, "child {i}:");
                child.dump(d);
            });
        }
    }
}

impl ColumnDefaultValue {
    fn dump(&self, d: &mut Dumper) {
        d.expr("default", &self.expression);
        line!(d, "default_sql: {}", self.sql);
    }
}

impl GraphElementTable {
    fn dump(&self, d: &mut Dumper) {
        write!(d, "GraphElementTable");
        line!(d, "alias: {}", self.alias);
        d.tables("input_scan", [&self.input_scan]);
        d.expr_block("key_list", &self.key_list);
        for (label, reference) in [
            ("source_node_reference", &self.source_node_reference),
            ("dest_node_reference", &self.dest_node_reference),
        ] {
            let Some(reference) = reference else { continue };
            d.node(|d| {
                write!(d, "{label}:");
                line!(
                    d,
                    "node_table_identifier: {}",
                    reference.node_table_identifier
                );
                d.expr_block("edge_table_column_list", &reference.edge_table_column_list);
                d.expr_block("node_table_column_list", &reference.node_table_column_list);
            });
        }
        line!(d, "label_name_list: [{}]", self.label_name_list.join(", "));
        let definitions = &self.property_definition_list;
        d.block("property_definition_list", definitions, |d, definition| {
            d.node(|d| {
                write!(d, "GraphPropertyDefinition");
                d.flag("is_measure: true", definition.is_measure);
                d.expr("expr", &definition.expr);
                line!(d, "sql: {}", definition.sql);
                let name = &definition.property_declaration_name;
                line!(d, "property_declaration_name: {name}");
                d.options("option_list", &definition.option_list);
            });
        });
    }
}

impl AlterAction {
    fn dump(&self, d: &mut Dumper) {
        match self {
            AlterAction::SetOptions { option_list } => {
                write!(d, "SetOptionsAction");
                d.options("option_list", option_list);
            }
            AlterAction::AddConstraint(action) => {
                let if_not_exists = text_if(action.is_if_not_exists, " IF NOT EXISTS");
                write!(d, "AddConstraintAction{if_not_exists}");
                d.node(|d| match &action.constraint {
                    Constraint::PrimaryKey(primary_key) => primary_key.dump(d),
                    Constraint::ForeignKey(foreign_key) => foreign_key.dump(d),
                });
            }
            AlterAction::DropConstraint { is_if_exists, name } => {
                write!(d, "DropConstraintAction {name}{}", if_exists(*is_if_exists));
            }
            AlterAction::DropPrimaryKey { is_if_exists } => {
                write!(d, "DropPrimaryKeyAction{}", if_exists(*is_if_exists));
            }
            AlterAction::AddColumn(action) => {
                let if_not_exists = text_if(action.is_if_not_exists, " IF NOT EXISTS");
                write!(d, "AddColumnAction{if_not_exists}");
                d.column_definitions(std::slice::from_ref(&action.column_definition));
            }
            AlterAction::DropColumn { is_if_exists, name } => {
                write!(d, "DropColumnAction {name}{}", if_exists(*is_if_exists));
            }
            AlterAction::RenameColumn {
                is_if_exists,
                name,
                new_name,
            } => {
                let if_exists = if_exists(*is_if_exists);
                write!(d, "RenameColumnAction {name} TO {new_name}{if_exists}");
            }
            AlterAction::RenameTo { new_path } => {
                write!(d, "RenameToAction {}", new_path.join("."));
            }
            AlterAction::Rebuild => write!(d, "RebuildAction"),
            AlterAction::SetCollate { collation_name } => {
                let collation = collation_name.spec().unwrap_or_default();
                write!(d, "SetCollateClause {collation}");
            }
            AlterAction::AlterColumnOptions {
                is_if_exists,
                column,
                option_list,
            } => {
                let if_exists = if_exists(*is_if_exists);
                write!(d, "AlterColumnOptionsAction {column}{if_exists}");
                d.options("option_list", option_list);
            }
            AlterAction::AlterColumnDropNotNull {
                is_if_exists,
                column,
            } => {
                let if_exists = if_exists(*is_if_exists);
                write!(d, "AlterColumnDropNotNullAction {column}{if_exists}");
            }
            AlterAction::AlterColumnDropDefault {
                is_if_exists,
                column,
            } => {
                let if_exists = if_exists(*is_if_exists);
                write!(d, "AlterColumnDropDefaultAction {column}{if_exists}");
            }
            AlterAction::AlterColumnDropGenerated {
                is_if_exists,
                column,
            } => {
                let if_exists = if_exists(*is_if_exists);
                write!(d, "AlterColumnDropGeneratedAction {column}{if_exists}");
            }
            AlterAction::AlterColumnSetDataType(action) => {
                write!(
                    d,
                    "AlterColumnSetDataTypeAction {} [{}]{}",
                    action.column,
                    action.updated_type,
                    if_exists(action.is_if_exists)
                );
                if let Some(annotations) = &action.updated_annotations {
                    annotations.dump(d);
                }
            }
            AlterAction::AlterColumnSetDefault(action) => {
                let if_exists = if_exists(action.is_if_exists);
                write!(
                    d,
                    "AlterColumnSetDefaultAction {}{if_exists}",
                    action.column
                );
                action.default_value.dump(d);
            }
        }
    }
}

fn function_signature(signature: &ScalarFunctionSignature) -> impl fmt::Display {
    fn argument_type(ty: &ScalarFunctionSignatureType) -> &dyn fmt::Display {
        match ty {
            ScalarFunctionSignatureType::Concrete(ty) => ty,
            ScalarFunctionSignatureType::AnyType => &"ANY TYPE",
        }
    }
    fmt::from_fn(|f| {
        let arguments = joined(&signature.arguments, ", ", |f, argument| {
            let not_aggregate = text_if(argument.is_not_aggregate, "{is_not_aggregate: true} ");
            let ty = argument_type(&argument.ty);
            write!(f, "{ty} {not_aggregate}{}", argument.name)
        });
        write!(f, "({arguments}) -> {}", argument_type(&signature.result))
    })
}

fn table_function_signature(signature: &TableValuedFunctionSignature) -> impl fmt::Display {
    fmt::from_fn(|f| {
        let arguments = joined(&signature.arguments, ", ", |f, argument| {
            match &argument.kind {
                TableValuedFunctionArgumentKind::Scalar(ty) => write!(f, "{ty}")?,
                TableValuedFunctionArgumentKind::AnyScalar => f.write_str("ANY TYPE")?,
                TableValuedFunctionArgumentKind::AnyRelation => f.write_str("ANY TABLE")?,
                TableValuedFunctionArgumentKind::RelationWithSchema { columns, .. } => {
                    write!(f, "{}", relation(columns))?;
                }
                TableValuedFunctionArgumentKind::AnyModel => f.write_str("ANY MODEL")?,
                TableValuedFunctionArgumentKind::AnyConnection => f.write_str("ANY CONNECTION")?,
                TableValuedFunctionArgumentKind::AnyDescriptor { .. } => {
                    f.write_str("ANY DESCRIPTOR")?;
                }
            }
            match &argument.name {
                Some(name) => write!(f, " {name}"),
                None => Ok(()),
            }
        });
        write!(f, "({arguments}) -> ")?;
        match &signature.result {
            TableValuedFunctionResult::AnyRelation => f.write_str("ANY TABLE"),
            TableValuedFunctionResult::RelationWithSchema(columns) => {
                write!(f, "{}", relation(columns))
            }
        }
    })
}

fn procedure_signature(signature: &ProcedureSignature) -> impl fmt::Display {
    fmt::from_fn(|f| {
        let arguments = joined(&signature.arguments, ", ", |f, argument| {
            match &argument.kind {
                ProcedureArgumentKind::Scalar(ty) => write!(f, "{ty} ")?,
                ProcedureArgumentKind::AnyType => f.write_str("ANY TYPE ")?,
                ProcedureArgumentKind::AnyTable => f.write_str("ANY TABLE ")?,
                ProcedureArgumentKind::Relation(columns) => write!(f, "{} ", relation(columns))?,
            }
            if let Some(mode) = argument.mode.label() {
                write!(f, "{{procedure_argument_mode: {mode}}} ")?;
            }
            f.write_str(&argument.name)
        });
        write!(f, "({arguments}) -> <void>")
    })
}

fn relation(columns: &[Column]) -> impl fmt::Display {
    let columns = joined(columns, ", ", |f, column| {
        let space = text_if(!column.name().is_empty(), " ");
        write!(f, "{}{space}{}", column.name(), column.ty())
    });
    fmt::from_fn(move |f| write!(f, "TABLE<{columns}>"))
}
