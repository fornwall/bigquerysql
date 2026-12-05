use bigquerysql::encoding::literal::to_identifier_literal;
use bigquerysql::encoding::literal::{to_bytes_literal, to_string_literal};
use bigquerysql::encoding::{double, interval, temporal};
use bigquerysql::resolved as r;
use bigquerysql::{
    Column, Type,
    catalog::{
        TableValuedFunctionArgumentKind, TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    resolved::ArgumentCardinality,
    types::{Collation, CollationName, StructField},
};
use std::fmt::Write;

pub fn upstream_debug_string(stmt: &r::Statement) -> String {
    let mut out = String::new();
    let node = hint_list_first(statement_node(stmt), stmt.hint_list());
    write_node(&node, "", "", &mut out);
    out
}

pub fn upstream_expression_debug_string(expression: &r::Expr) -> String {
    let mut out = String::new();
    write_node(&expr_node(expression), "", "", &mut out);
    out
}

fn hint_list_first(node: Node, hints: &[r::ResolvedOption]) -> Node {
    if hints.is_empty() {
        return node;
    }
    node.prepend_children("hint_list", hints.iter().map(option_node).collect())
}

struct Node {
    name: String,
    fields: Vec<Field>,
}

struct Field {
    name: &'static str,
    value: String,
    nodes: Vec<Node>,
}

impl Node {
    fn new(name: impl Into<String>) -> Self {
        Node {
            name: name.into(),
            fields: Vec::new(),
        }
    }

    fn scalar(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.fields.push(Field {
            name,
            value: value.into(),
            nodes: Vec::new(),
        });
        self
    }

    fn prepend_children(mut self, name: &'static str, nodes: Vec<Node>) -> Self {
        self.fields.insert(
            0,
            Field {
                name,
                value: String::new(),
                nodes,
            },
        );
        self
    }

    fn prepend_scalar(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.fields.insert(
            0,
            Field {
                name,
                value: value.into(),
                nodes: Vec::new(),
            },
        );
        self
    }

    fn child(self, name: &'static str, node: Node) -> Self {
        self.children(name, vec![node])
    }

    fn option_list(self, name: &'static str, options: &[r::ResolvedOption]) -> Self {
        self.children(name, options.iter().map(option_node).collect())
    }

    fn opt_child(self, name: &'static str, node: Option<Node>) -> Self {
        self.children(name, node.into_iter().collect())
    }

    fn opt_expr(self, name: &'static str, expr: Option<&r::Expr>) -> Self {
        self.opt_child(name, expr.map(expr_node))
    }

    fn opt_scan(self, name: &'static str, scan: Option<&r::Scan>) -> Self {
        self.opt_child(name, scan.map(scan_node))
    }

    fn opt_scalar(self, name: &'static str, value: Option<impl Into<String>>) -> Self {
        match value {
            Some(value) => self.scalar(name, value),
            None => self,
        }
    }

    fn nonempty_columns(self, name: &'static str, list: &[r::ResolvedColumn]) -> Self {
        self.opt_scalar(name, (!list.is_empty()).then(|| column_list_string(list)))
    }

    fn nonempty_indexes(self, name: &'static str, list: &[usize]) -> Self {
        self.opt_scalar(name, (!list.is_empty()).then(|| int_list(list)))
    }

    fn nonempty_text(self, name: &'static str, value: &str) -> Self {
        self.opt_scalar(name, (!value.is_empty()).then(|| to_string_literal(value)))
    }

    fn flag(self, name: &'static str, set: bool) -> Self {
        if set { self.scalar(name, "TRUE") } else { self }
    }

    fn create_header(
        self,
        name_path: &[String],
        scope: r::CreateScope,
        mode: r::CreateMode,
    ) -> Self {
        let node = self.scalar("name_path", identifier_path(name_path));
        let node = match scope {
            r::CreateScope::CreateDefaultScope => node,
            scope => node.scalar("create_scope", scope.label()),
        };
        match mode {
            r::CreateMode::CreateDefault => node,
            mode => node.scalar("create_mode", mode.label()),
        }
    }

    fn children(mut self, name: &'static str, nodes: Vec<Node>) -> Self {
        if !nodes.is_empty() {
            self.fields.push(Field {
                name,
                value: String::new(),
                nodes,
            });
        }
        self
    }

    fn has_node_fields(&self) -> bool {
        self.fields.iter().any(|f| !f.nodes.is_empty())
    }
}

fn write_node(node: &Node, prefix1: &str, prefix2: &str, out: &mut String) {
    out.push_str(prefix2);
    out.push_str(&node.name);

    if node.fields.is_empty() {
        out.push('\n');
        return;
    }
    if !node.has_node_fields() {
        out.push('(');
        for (i, field) in node.fields.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            if !field.name.is_empty() {
                let _ = write!(out, "{}=", field.name);
            }
            out.push_str(&field.value);
        }
        out.push_str(")\n");
        return;
    }

    out.push('\n');
    for (i, field) in node.fields.iter().enumerate() {
        let is_last_field = i + 1 == node.fields.len();
        let field_indent = if is_last_field { "  " } else { "| " };
        let print_field_name = !field.name.is_empty();
        let print_one_line = field.nodes.is_empty();

        if print_field_name {
            let _ = write!(out, "{prefix1}+-{}=", field.name);
            if print_one_line {
                out.push_str(&field.value);
            }
            out.push('\n');
        } else if print_one_line {
            let _ = writeln!(out, "{prefix1}+-{}", field.value);
        }
        if print_one_line {
            continue;
        }

        for (j, child) in field.nodes.iter().enumerate() {
            let is_last_node = j + 1 == field.nodes.len();
            let name_indent = if print_field_name { field_indent } else { "" };
            let value_indent = if !is_last_node || (!print_field_name && !is_last_field) {
                "| "
            } else {
                "  "
            };
            write_node(
                child,
                &format!("{prefix1}{name_indent}{value_indent}"),
                &format!("{prefix1}{name_indent}+-"),
                out,
            );
        }
    }
}

fn statement_node(stmt: &r::Statement) -> Node {
    match stmt {
        r::Statement::Call(c) => Node::new("CallStmt").children(
            "argument_list",
            c.argument_list
                .iter()
                .map(|argument| expr_node(&argument.expr))
                .collect(),
        ),
        r::Statement::Query(q) => Node::new("QueryStmt")
            .children(
                "output_column_list",
                q.output_columns.iter().map(output_column_node).collect(),
            )
            .flag("is_value_table", q.is_value_table)
            .child("query", scan_node(&q.query)),
        r::Statement::Insert(i) => {
            let mut node =
                Node::new("InsertStmt").child("table_scan", table_scan_node(&i.table_scan));
            if i.insert_mode != r::InsertMode::OrError {
                node = node.scalar("insert_mode", i.insert_mode.label());
            }
            node = assert_rows_modified_field(node, i.assert_rows_modified.as_ref());
            node = node.nonempty_columns("insert_column_list", &i.insert_column_list);
            node = node.opt_scan("query", i.source.query());
            node = node.nonempty_columns("query_output_column_list", i.source.output_column_list());
            let node = node.children(
                "row_list",
                i.source.row_list().iter().map(insert_row_node).collect(),
            );
            access_list_field(node, &i.column_access_list)
        }
        r::Statement::Delete(d) => {
            let node = Node::new("DeleteStmt").child("table_scan", table_scan_node(&d.table_scan));
            let node = assert_rows_modified_field(node, d.assert_rows_modified.as_ref());
            access_list_field(node, &d.column_access_list)
                .child("where_expr", expr_node(&d.where_expr))
        }
        r::Statement::Truncate(t) => {
            Node::new("TruncateStmt").child("table_scan", table_scan_node(&t.table_scan))
        }
        r::Statement::Update(u) => {
            let node = Node::new("UpdateStmt").child("table_scan", table_scan_node(&u.table_scan));
            let node = access_list_field(node, &u.column_access_list);
            let node = assert_rows_modified_field(node, u.assert_rows_modified.as_ref())
                .child("where_expr", expr_node(&u.where_expr))
                .children(
                    "update_item_list",
                    u.update_item_list.iter().map(update_item_node).collect(),
                );
            node.opt_scan("from_scan", u.from_scan.as_ref())
        }
        r::Statement::Merge(m) => {
            let node = Node::new("MergeStmt").child("table_scan", table_scan_node(&m.table_scan));
            let node = access_list_field(node, &m.column_access_list)
                .child("from_scan", scan_node(&m.from_scan))
                .child("merge_expr", expr_node(&m.merge_expr));
            node.children(
                "when_clause_list",
                m.when_clause_list.iter().map(merge_when_node).collect(),
            )
        }
        r::Statement::CreateTable(c) => {
            let node = create_table_base_fields(Node::new("CreateTableStmt"), &c.base);
            let node = node.opt_scan("clone_from", c.clone_from.as_deref());
            let node = node.opt_scan("copy_from", c.copy_from.as_deref());
            let node = expr_list_field(node, "partition_by_list", &c.partition_by_list);
            expr_list_field(node, "cluster_by_list", &c.cluster_by_list)
        }
        r::Statement::CreateTableAsSelect(c) => {
            let node = create_table_base_fields(Node::new("CreateTableAsSelectStmt"), &c.base);
            let node = expr_list_field(node, "partition_by_list", &c.partition_by_list);
            let node = expr_list_field(node, "cluster_by_list", &c.cluster_by_list);
            node.children(
                "output_column_list",
                c.output_column_list
                    .iter()
                    .map(output_column_node)
                    .collect(),
            )
            .child("query", scan_node(&c.query))
        }
        r::Statement::CreateExternalTable(c) => {
            let node = create_table_base_fields(Node::new("CreateExternalTableStmt"), &c.base);
            node.opt_child(
                "with_partition_columns",
                c.with_partition_columns.as_ref().map(|with| {
                    Node::new("WithPartitionColumns").children(
                        "column_definition_list",
                        with.column_definition_list
                            .iter()
                            .map(column_definition_node)
                            .collect(),
                    )
                }),
            )
        }
        r::Statement::CreateModel(c) => create_model_node(c),
        r::Statement::CreateView(c) => {
            create_view_base_fields(Node::new("CreateViewStmt"), &c.base)
        }
        r::Statement::CreateMaterializedView(c) => {
            let node = create_view_base_fields(Node::new("CreateMaterializedViewStmt"), &c.base);
            let node = expr_list_field(node, "partition_by_list", &c.partition_by_list);
            let node = expr_list_field(node, "cluster_by_list", &c.cluster_by_list);
            node.opt_child(
                "replica_source",
                c.replica_source.as_ref().map(table_scan_node),
            )
        }
        r::Statement::CreateFunction(c) => {
            let mut node = Node::new("CreateFunctionStmt").create_header(
                &c.name_path,
                c.create_scope,
                c.create_mode,
            );
            node = node
                .flag("has_explicit_return_type", c.has_explicit_return_type)
                .scalar("return_type", c.return_type.debug_string());
            if !c.signature.arguments.is_empty() {
                node = node.scalar(
                    "argument_name_list",
                    name_list(c.signature.arguments.iter().map(|a| a.name.as_str())),
                );
            }
            node = node.scalar("signature", scalar_signature_string(&c.signature));
            node = node.flag("is_aggregate", c.is_aggregate);
            node = node
                .nonempty_text("language", &c.language)
                .nonempty_text("code", &c.code);
            node = node.children(
                "aggregate_expression_list",
                c.aggregate_expression_list
                    .iter()
                    .map(computed_column_node)
                    .collect(),
            );
            node = node.opt_expr("function_expression", c.function_expression.as_ref());
            let mut node = node.option_list("option_list", &c.option_list);
            if c.sql_security != r::SqlSecurity::Unspecified {
                node = node.scalar("sql_security", c.sql_security.label());
            }
            if c.determinism_level != r::DeterminismLevel::Unspecified {
                node = node.scalar("determinism_level", c.determinism_level.label());
            }
            node
        }
        r::Statement::CreatePropertyGraph(c) => Node::new("CreatePropertyGraphStmt")
            .create_header(&c.name_path, c.create_scope, c.create_mode)
            .children(
                "node_table_list",
                c.node_table_list.iter().map(element_table_node).collect(),
            )
            .children(
                "edge_table_list",
                c.edge_table_list.iter().map(element_table_node).collect(),
            )
            .children(
                "label_list",
                c.label_list
                    .iter()
                    .map(|label| {
                        Node::new("GraphElementLabel")
                            .scalar("name", to_string_literal(&label.name))
                            .opt_scalar(
                                "property_declaration_name_list",
                                (!label.property_declaration_name_list.is_empty()).then(|| {
                                    name_list(
                                        label
                                            .property_declaration_name_list
                                            .iter()
                                            .map(String::as_str),
                                    )
                                }),
                            )
                    })
                    .collect(),
            )
            .children(
                "property_declaration_list",
                c.property_declaration_list
                    .iter()
                    .map(|declaration| {
                        Node::new("GraphPropertyDeclaration")
                            .scalar("name", to_string_literal(&declaration.name))
                            .scalar("type", declaration.ty.debug_string())
                    })
                    .collect(),
            ),
        r::Statement::CreateTableFunction(c) => {
            let mut node = Node::new("CreateTableFunctionStmt").create_header(
                &c.name_path,
                c.create_scope,
                c.create_mode,
            );
            if !c.argument_name_list.is_empty() {
                node = node.scalar(
                    "argument_name_list",
                    name_list(c.argument_name_list.iter().map(String::as_str)),
                );
            }
            node = node.scalar("signature", catalog_signature_string(&c.signature));
            node = node.flag("has_explicit_return_schema", c.has_explicit_return_schema);
            let mut node = node.option_list("option_list", &c.option_list);
            node = node
                .nonempty_text("language", &c.language)
                .nonempty_text("code", &c.code);
            node = node.opt_scan("query", c.query.as_ref());
            let mut node = node.children(
                "output_column_list",
                c.output_column_list
                    .iter()
                    .map(output_column_node)
                    .collect(),
            );
            node = node.flag("is_value_table", c.is_value_table);
            if c.sql_security != r::SqlSecurity::Unspecified {
                node = node.scalar("sql_security", c.sql_security.label());
            }
            node
        }
        r::Statement::CreateProcedure(c) => {
            let mut node = Node::new("CreateProcedureStmt").create_header(
                &c.name_path,
                c.create_scope,
                c.create_mode,
            );
            node = node.scalar("argument_name_list", identifier_list(&c.argument_name_list));
            node = node.scalar("signature", procedure_signature_string(&c.signature));
            let mut node = node.option_list("option_list", &c.option_list);
            node = node
                .nonempty_text("procedure_body", &c.procedure_body)
                .nonempty_text("language", &c.language)
                .nonempty_text("code", &c.code);
            if c.external_security != r::SqlSecurity::Unspecified {
                node = node.scalar("external_security", c.external_security.label());
            }
            node
        }
        r::Statement::CreateSnapshotTable(c) => Node::new("CreateSnapshotTableStmt")
            .create_header(&c.name_path, c.create_scope, c.create_mode)
            .child("clone_from", scan_node(&c.clone_from))
            .option_list("option_list", &c.option_list),
        r::Statement::CreateSchema(c) => {
            let node = Node::new("CreateSchemaStmt").create_header(
                &c.name_path,
                c.create_scope,
                c.create_mode,
            );
            let node = node.option_list("option_list", &c.option_list);
            collation_name_field(node, "collation_name", &c.collation_name)
        }
        r::Statement::CreateRowAccessPolicy(c) => {
            let mut node = Node::new("CreateRowAccessPolicyStmt");
            if c.create_mode != r::CreateMode::CreateDefault {
                node = node.scalar("create_mode", c.create_mode.label());
            }
            node = node.nonempty_text("name", &c.name);
            node = node.scalar("target_name_path", identifier_path(&c.target_name_path));
            node.children(
                "grantee_expr_list",
                c.grantee_expr_list.iter().map(expr_node).collect(),
            )
            .child("table_scan", table_scan_node(&c.table_scan))
            .child("predicate", expr_node(&c.predicate))
            .scalar("predicate_str", to_string_literal(&c.predicate_str))
        }
        r::Statement::Grant(g) => dcl_node(
            "GrantStmt",
            &g.privilege_list,
            &g.object_type_list,
            &g.name_path,
            &g.grantee_expr_list,
        ),
        r::Statement::Revoke(r) => dcl_node(
            "RevokeStmt",
            &r.privilege_list,
            &r.object_type_list,
            &r.name_path,
            &r.grantee_expr_list,
        ),
        r::Statement::DropRowAccessPolicy(d) => {
            let mut node = Node::new("DropRowAccessPolicyStmt");
            node = node.flag("is_drop_all", d.is_drop_all);
            node = node.flag("is_if_exists", d.is_if_exists);
            node = node.nonempty_text("name", &d.name);
            node.scalar("target_name_path", identifier_path(&d.target_name_path))
        }
        r::Statement::Drop(d) => {
            let node = Node::new("DropStmt")
                .scalar("object_type", to_string_literal(&d.object_type))
                .scalar("is_if_exists", bool_label(d.is_if_exists))
                .scalar("name_path", identifier_path(&d.name_path));
            if d.drop_mode == r::DropMode::Unspecified {
                node
            } else {
                node.scalar("drop_mode", d.drop_mode.label())
            }
        }
        r::Statement::DropFunction(d) => {
            let node = Node::new("DropFunctionStmt")
                .scalar("is_if_exists", bool_label(d.is_if_exists))
                .scalar("name_path", identifier_path(&d.name_path));
            let Some(types) = &d.argument_types else {
                return node;
            };
            node.child(
                "arguments",
                Node::new("ArgumentList").children(
                    "arg_list",
                    types
                        .iter()
                        .map(|ty| Node::new(format!("ArgumentDef(type={})", ty.debug_string())))
                        .collect(),
                ),
            )
            .child(
                "signature",
                Node::new(format!(
                    "FunctionSignatureHolder(signature=({}) -> <void>)",
                    types
                        .iter()
                        .map(Type::debug_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            )
        }
        r::Statement::DropTableFunction(d) => Node::new("DropTableFunctionStmt")
            .scalar("is_if_exists", bool_label(d.is_if_exists))
            .scalar("name_path", identifier_path(&d.name_path)),
        r::Statement::DropMaterializedView(d) => Node::new("DropMaterializedViewStmt")
            .scalar("is_if_exists", bool_label(d.is_if_exists))
            .scalar("name_path", identifier_path(&d.name_path)),
        r::Statement::DropSnapshotTable(d) => Node::new("DropSnapshotTableStmt")
            .scalar("is_if_exists", bool_label(d.is_if_exists))
            .scalar("name_path", identifier_path(&d.name_path)),
        r::Statement::AlterObject(a) => {
            let node = Node::new(a.object.node_name())
                .scalar("name_path", identifier_path(&a.name_path))
                .children(
                    "alter_action_list",
                    a.alter_action_list.iter().map(alter_action_node).collect(),
                );
            node.flag("is_if_exists", a.is_if_exists)
        }
        r::Statement::CreateEntity(c) => {
            let node = Node::new("CreateEntityStmt").create_header(
                &c.name_path,
                c.create_scope,
                c.create_mode,
            );
            let node = node.scalar("entity_type", to_string_literal(&c.entity_type));
            let node = match (&c.entity_body_json, &c.entity_body_text) {
                (Some(json), _) => node.scalar("entity_body_json", to_string_literal(json)),
                (None, Some(text)) => node.scalar("entity_body_text", to_string_literal(text)),
                (None, None) => node,
            };
            node.option_list("option_list", &c.option_list)
        }
        r::Statement::AlterEntity(a) => {
            let node = Node::new("AlterEntityStmt");
            let node = if a.name_path.is_empty() {
                node
            } else {
                node.scalar("name_path", identifier_path(&a.name_path))
            };
            let node = node
                .children(
                    "alter_action_list",
                    a.alter_action_list.iter().map(alter_action_node).collect(),
                )
                .scalar("entity_type", to_string_literal(&a.entity_type));
            node.flag("is_if_exists", a.is_if_exists)
        }
        r::Statement::CreateIndex(c) => {
            let node = Node::new("CreateIndexStmt")
                .create_header(
                    &c.name_path,
                    r::CreateScope::CreateDefaultScope,
                    c.create_mode,
                )
                .scalar("table_name_path", identifier_path(&c.table_name_path))
                .child("table_scan", table_scan_node(&c.table_scan))
                .scalar("is_unique", bool_label(false));
            let node = match c.index_type {
                r::IndexType::Search => node.flag("is_search", true),
                r::IndexType::Vector => node.flag("is_vector", true),
            };
            let node = node
                .flag("index_all_columns", c.index_all_columns)
                .children(
                    "index_item_list",
                    c.index_item_list.iter().map(index_item_node).collect(),
                )
                .children(
                    "storing_expression_list",
                    c.storing_expression_list.iter().map(expr_node).collect(),
                );
            node.option_list("option_list", &c.option_list)
        }
        r::Statement::AlterIndex(a) => {
            let node = Node::new("AlterIndexStmt")
                .scalar("name_path", identifier_path(&a.name_path))
                .children(
                    "alter_action_list",
                    a.alter_action_list.iter().map(alter_action_node).collect(),
                );
            let node = node.flag("is_if_exists", a.is_if_exists);
            let node = node
                .scalar("table_name_path", identifier_path(&a.table_name_path))
                .scalar("index_type", index_type_label(a.index_type));
            node.opt_child("table_scan", a.table_scan.as_ref().map(table_scan_node))
        }
        r::Statement::DropIndex(d) => Node::new("DropIndexStmt")
            .scalar("is_if_exists", bool_label(d.is_if_exists))
            .scalar("name", to_string_literal(&d.name))
            .scalar("table_name_path", identifier_path(&d.table_name_path))
            .scalar("index_type", index_type_label(d.index_type)),
        r::Statement::ExportData(e) => {
            let node = Node::new("ExportDataStmt").option_list("option_list", &e.option_list);
            let node = node.children(
                "output_column_list",
                e.output_column_list
                    .iter()
                    .map(output_column_node)
                    .collect(),
            );
            let node = node.flag("is_value_table", e.is_value_table);
            node.child("query", scan_node(&e.query))
        }
        r::Statement::ExportModel(e) => {
            let node = Node::new("ExportModelStmt")
                .scalar("model_name_path", identifier_path(&e.model_name_path));
            node.option_list("option_list", &e.option_list)
        }
        r::Statement::LoadData(load) => {
            let node =
                Node::new("AuxLoadDataStmt").scalar("insertion_mode", load.insertion_mode.label());
            let node = create_table_base_fields(node, &load.base);
            let node = expr_list_field(node, "partition_by_list", &load.partition_by_list);
            let node = expr_list_field(node, "cluster_by_list", &load.cluster_by_list);
            node.option_list("from_files_option_list", &load.from_files_option_list)
        }
        r::Statement::CreateConnection(c) => {
            let node = Node::new("CreateConnectionStmt").create_header(
                &c.name_path,
                r::CreateScope::CreateDefaultScope,
                c.create_mode,
            );
            node.option_list("option_list", &c.option_list)
        }
        r::Statement::CreateExternalSchema(c) => {
            let node = Node::new("CreateExternalSchemaStmt").create_header(
                &c.name_path,
                c.create_scope,
                c.create_mode,
            );
            let node = node.option_list("option_list", &c.option_list);
            connection_field(node, c.connection.as_ref())
        }
        r::Statement::Undrop(u) => {
            let node = Node::new("UndropStmt")
                .scalar("schema_object_kind", u.schema_object_kind.clone())
                .scalar("name_path", identifier_path(&u.name_path))
                .flag("is_if_not_exists", u.is_if_not_exists)
                .opt_expr("for_system_time_expr", u.for_system_time_expr.as_ref());
            node.option_list("option_list", &u.option_list)
        }
        r::Statement::Assert(a) => {
            let node = Node::new("AssertStmt").child("expression", expr_node(&a.expression));
            if a.description.is_empty() {
                node
            } else {
                node.scalar("description", to_string_literal(&a.description))
            }
        }
        r::Statement::AlterTableSetOptions(a) => {
            let node = Node::new("AlterTableSetOptionsStmt")
                .scalar("name_path", identifier_path(&a.name_path));
            let node = node.option_list("option_list", &a.option_list);
            node.flag("is_if_exists", a.is_if_exists)
        }
        r::Statement::Begin(b) => {
            let node = Node::new("BeginStmt");
            let node = if b.read_write_mode == r::TransactionReadWriteMode::ModeUnspecified {
                node
            } else {
                node.scalar("read_write_mode", b.read_write_mode.label())
            };
            if b.isolation_level_list.is_empty() {
                node
            } else {
                node.scalar(
                    "isolation_level_list",
                    identifier_path(&b.isolation_level_list),
                )
            }
        }
        r::Statement::Commit(_) => Node::new("CommitStmt"),
        r::Statement::Rollback(_) => Node::new("RollbackStmt"),
    }
}

fn index_item_node(item: &r::IndexItem) -> Node {
    Node::new("IndexItem")
        .child("column_ref", expr_node(&item.column_ref))
        .scalar("descending", bool_label(false))
}

fn index_type_label(index_type: r::IndexType) -> &'static str {
    match index_type {
        r::IndexType::Search => "INDEX_SEARCH",
        r::IndexType::Vector => "INDEX_VECTOR",
    }
}

fn alter_action_node(action: &r::AlterAction) -> Node {
    match action {
        r::AlterAction::SetOptions { option_list } => {
            Node::new("SetOptionsAction").option_list("option_list", option_list)
        }
        r::AlterAction::AddConstraint(a) => {
            let node = Node::new("AddConstraintAction")
                .scalar("is_if_not_exists", bool_label(a.is_if_not_exists))
                .child(
                    "constraint",
                    match &a.constraint {
                        r::Constraint::PrimaryKey(pk) => primary_key_node(pk),
                        r::Constraint::ForeignKey(fk) => foreign_key_node(fk),
                    },
                );
            node.opt_scalar("table", a.table.as_ref().map(|t| t.name().to_string()))
        }
        r::AlterAction::DropConstraint { is_if_exists, name } => Node::new("DropConstraintAction")
            .scalar("is_if_exists", bool_label(*is_if_exists))
            .scalar("name", to_string_literal(name)),
        r::AlterAction::DropPrimaryKey { is_if_exists } => {
            Node::new("DropPrimaryKeyAction").scalar("is_if_exists", bool_label(*is_if_exists))
        }
        r::AlterAction::AddColumn(a) => Node::new("AddColumnAction")
            .scalar("is_if_not_exists", bool_label(a.is_if_not_exists))
            .child(
                "column_definition",
                column_definition_node(&a.column_definition),
            ),
        r::AlterAction::DropColumn { is_if_exists, name } => Node::new("DropColumnAction")
            .scalar("is_if_exists", bool_label(*is_if_exists))
            .scalar("name", to_string_literal(name)),
        r::AlterAction::RenameColumn {
            is_if_exists,
            name,
            new_name,
        } => Node::new("RenameColumnAction")
            .flag("is_if_exists", *is_if_exists)
            .scalar("name", to_string_literal(name))
            .scalar("new_name", to_string_literal(new_name)),
        r::AlterAction::RenameTo { new_path } => {
            Node::new("RenameToAction").scalar("new_path", identifier_path(new_path))
        }
        r::AlterAction::Rebuild => Node::new("RebuildAction"),
        r::AlterAction::SetCollate { collation_name } => collation_name_field(
            Node::new("SetCollateClause"),
            "collation_name",
            collation_name,
        ),
        r::AlterAction::AlterColumnOptions {
            is_if_exists,
            column,
            option_list,
        } => alter_column_node("AlterColumnOptionsAction", *is_if_exists, column)
            .option_list("option_list", option_list),
        r::AlterAction::AlterColumnDropNotNull {
            is_if_exists,
            column,
        } => alter_column_node("AlterColumnDropNotNullAction", *is_if_exists, column),
        r::AlterAction::AlterColumnDropGenerated {
            is_if_exists,
            column,
        } => alter_column_node("AlterColumnDropGeneratedAction", *is_if_exists, column),
        r::AlterAction::AlterColumnDropDefault {
            is_if_exists,
            column,
        } => alter_column_node("AlterColumnDropDefaultAction", *is_if_exists, column),
        r::AlterAction::AlterColumnSetDefault(a) => {
            alter_column_node("AlterColumnSetDefaultAction", a.is_if_exists, &a.column)
                .child("default_value", column_default_value_node(&a.default_value))
        }
        r::AlterAction::AlterColumnSetDataType(a) => {
            let node = alter_column_node("AlterColumnSetDataTypeAction", a.is_if_exists, &a.column)
                .scalar("updated_type", a.updated_type.debug_string());
            node.opt_scalar(
                "updated_type_parameters",
                a.updated_type_parameters.debug_string(),
            )
            .opt_child(
                "updated_annotations",
                a.updated_annotations.as_ref().map(column_annotations_node),
            )
        }
    }
}

fn alter_column_node(name: &'static str, is_if_exists: bool, column: &str) -> Node {
    Node::new(name)
        .flag("is_if_exists", is_if_exists)
        .scalar("column", to_string_literal(column))
}

fn bool_label(value: bool) -> &'static str {
    if value { "TRUE" } else { "FALSE" }
}

fn collation_name_field(node: Node, field: &'static str, name: &CollationName) -> Node {
    let value = match name {
        CollationName::Unwritten => return node,
        CollationName::Empty => "",
        CollationName::UndCi => "und:ci",
        CollationName::Other(spec) => spec,
    };
    node.child(
        field,
        Node::new("Literal")
            .scalar("type", "STRING")
            .scalar("value", to_string_literal(value)),
    )
}

fn scalar_collation_name(collation: &Collation) -> &str {
    match collation {
        Collation::Named(spec) => spec,
        Collation::UndCi => "und:ci",
        Collation::Unspecified | Collation::Children(_) => {
            unreachable!("only a scalar leaf carries a collation name")
        }
    }
}

fn collation_string(collation: &Collation) -> String {
    match collation {
        Collation::Unspecified => "_".to_string(),
        Collation::Named(_) | Collation::UndCi => {
            format!(r#"{{Collation:"{}"}}"#, scalar_collation_name(collation))
        }
        Collation::Children(children) => format!(
            "<{}>",
            children
                .iter()
                .map(collation_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn type_annotation_field(node: Node, collation: &Collation) -> Node {
    if collation.is_specified() {
        node.scalar("type_annotation_map", collation_string(collation))
    } else {
        node
    }
}

pub(crate) fn collation_debug_string(collation: &Collation) -> String {
    match collation {
        Collation::Unspecified => "_".to_string(),
        Collation::Named(_) | Collation::UndCi => scalar_collation_name(collation).to_string(),
        Collation::Children(children) => format!(
            "[{}]",
            children
                .iter()
                .map(collation_debug_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn collation_field(node: Node, field: &'static str, collation: &Collation) -> Node {
    if collation.is_specified() {
        node.scalar(field, collation_debug_string(collation))
    } else {
        node
    }
}

fn collation_list_field<'a>(
    node: Node,
    collations: impl ExactSizeIterator<Item = &'a Collation>,
) -> Node {
    if collations.len() == 0 {
        return node;
    }
    node.scalar(
        "collation_list",
        format!(
            "[{}]",
            collations
                .map(collation_debug_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
}

fn create_model_node(c: &r::CreateModelStmt) -> Node {
    let node =
        Node::new("CreateModelStmt").create_header(&c.name_path, c.create_scope, c.create_mode);
    let node = node.option_list("option_list", &c.option_list).children(
        "output_column_list",
        c.output_column_list
            .iter()
            .map(output_column_node)
            .collect(),
    );
    let node = node.opt_scan("query", c.query.as_ref());
    let node = node
        .children(
            "aliased_query_list",
            c.aliased_query_list
                .iter()
                .map(create_model_aliased_query_node)
                .collect(),
        )
        .children(
            "input_column_definition_list",
            c.input_column_definition_list
                .iter()
                .map(column_definition_node)
                .collect(),
        )
        .children(
            "output_column_definition_list",
            c.output_column_definition_list
                .iter()
                .map(column_definition_node)
                .collect(),
        );
    let node = node.flag("is_remote", c.is_remote);
    connection_field(node, c.connection.as_ref())
}

fn create_model_aliased_query_node(q: &r::CreateModelAliasedQuery) -> Node {
    Node::new("CreateModelAliasedQuery")
        .scalar("alias", to_string_literal(&q.alias))
        .child("query", scan_node(&q.query))
        .children(
            "output_column_list",
            q.output_column_list
                .iter()
                .map(output_column_node)
                .collect(),
        )
}

fn connection_field(node: Node, connection: Option<&r::Connection>) -> Node {
    node.opt_child(
        "connection_list",
        connection.map(|c| connection_list_node(c.connection.name())),
    )
}

fn connection_list_node(name: impl Into<String>) -> Node {
    Node::new("ConnectionList").child(
        "connection",
        Node::new("Connection").scalar("connection", name),
    )
}

fn create_view_base_fields(node: Node, base: &r::CreateViewBase) -> Node {
    let node = node.create_header(&base.name_path, base.create_scope, base.create_mode);
    let mut node = node.option_list("option_list", &base.option_list).children(
        "output_column_list",
        base.output_column_list
            .iter()
            .map(output_column_node)
            .collect(),
    );
    node = node.flag("has_explicit_columns", base.has_explicit_columns);
    if let Some(query) = &base.query {
        node = node
            .child("query", scan_node(query))
            .scalar("sql", to_string_literal(&base.sql));
    }
    if base.sql_security != r::SqlSecurity::Unspecified {
        node = node.scalar("sql_security", base.sql_security.label());
    }
    node = node.flag("is_value_table", base.is_value_table);
    node = node.flag("recursive", base.recursive);
    node.children(
        "column_definition_list",
        base.column_definition_list
            .iter()
            .map(column_definition_node)
            .collect(),
    )
}

fn create_table_base_fields(node: Node, base: &r::CreateTableBase) -> Node {
    let node = node.create_header(&base.name_path, base.create_scope, base.create_mode);
    let node = node.option_list("option_list", &base.option_list).children(
        "column_definition_list",
        base.column_definition_list
            .iter()
            .map(column_definition_node)
            .collect(),
    );
    let node = node.nonempty_columns("pseudo_column_list", &base.pseudo_column_list);
    let node = node.opt_child(
        "primary_key",
        base.primary_key.as_ref().map(primary_key_node),
    );
    let mut node = node.children(
        "foreign_key_list",
        base.foreign_key_list.iter().map(foreign_key_node).collect(),
    );
    node = node.flag("is_value_table", base.is_value_table);
    let node = node.opt_scalar(
        "like_table",
        base.like_table
            .as_ref()
            .map(|like| like.table.name().to_string()),
    );
    let node = collation_name_field(node, "collation_name", &base.collation_name);
    connection_field(node, base.connection.as_ref())
}

fn column_definition_node(cd: &r::ColumnDefinition) -> Node {
    let node = Node::new("ColumnDefinition")
        .scalar("name", to_string_literal(&cd.name))
        .scalar("type", cd.ty.debug_string());
    let node = node.opt_child(
        "annotations",
        cd.annotations.as_ref().map(column_annotations_node),
    );
    let node = node.scalar("column", column_full(&cd.column));
    node.opt_child(
        "default_value",
        cd.default_value.as_ref().map(column_default_value_node),
    )
}

fn column_default_value_node(default_value: &r::ColumnDefaultValue) -> Node {
    Node::new("ColumnDefaultValue")
        .child("expression", expr_node(&default_value.expression))
        .scalar("sql", to_string_literal(&default_value.sql))
}

fn column_annotations_node(a: &r::ColumnAnnotations) -> Node {
    let node = collation_name_field(
        Node::new("ColumnAnnotations"),
        "collation_name",
        &a.collation_name,
    );
    let node = node.flag("not_null", a.not_null);
    let node = node.option_list("option_list", &a.option_list);
    let node = node.children(
        "child_list",
        a.child_list.iter().map(column_annotations_node).collect(),
    );
    node.opt_scalar("type_parameters", a.type_parameters.debug_string())
}

fn primary_key_node(pk: &r::PrimaryKey) -> Node {
    let node =
        Node::new("PrimaryKey").scalar("column_offset_list", int_list(&pk.column_offset_list));
    let mut node = node.option_list("option_list", &pk.option_list);
    node = node.flag("unenforced", pk.unenforced);
    node = node.nonempty_text("constraint_name", &pk.constraint_name);
    if pk.column_name_list.is_empty() {
        node
    } else {
        node.scalar("column_name_list", identifier_list(&pk.column_name_list))
    }
}

fn foreign_key_node(fk: &r::ForeignKey) -> Node {
    let node = Node::new("ForeignKey")
        .scalar("constraint_name", to_string_literal(&fk.constraint_name))
        .scalar(
            "referencing_column_offset_list",
            int_list(&fk.referencing_column_offset_list),
        )
        .scalar("referenced_table", fk.referenced_table.name().to_string())
        .scalar(
            "referenced_column_offset_list",
            int_list(&fk.referenced_column_offset_list),
        )
        .scalar("match_mode", fk.match_mode.label())
        .scalar("update_action", fk.update_action.label())
        .scalar("delete_action", fk.delete_action.label())
        .scalar("enforced", bool_label(fk.enforced));
    let node = node.option_list("option_list", &fk.option_list);
    if fk.referencing_column_list.is_empty() {
        node
    } else {
        node.scalar(
            "referencing_column_list",
            identifier_path(&fk.referencing_column_list),
        )
    }
}

fn option_node(option: &r::ResolvedOption) -> Node {
    let name = match &option.qualifier {
        None => to_identifier_literal(&option.name),
        Some(qualifier) => format!(
            "{}.{}",
            to_identifier_literal(qualifier),
            to_identifier_literal(&option.name)
        ),
    };
    let value = expr_node(&option.value);
    match option.assignment_op.compound_label() {
        None => named_value_node(name, value),
        Some(op) => Node::new(format!("{name}{op}")).child("", value),
    }
}

fn expr_list_field(node: Node, name: &'static str, exprs: &[r::Expr]) -> Node {
    node.children(name, exprs.iter().map(expr_node).collect())
}

fn dcl_node(
    node_name: &'static str,
    privilege_list: &[r::Privilege],
    object_type_list: &[String],
    name_path: &[String],
    grantee_expr_list: &[r::Expr],
) -> Node {
    Node::new(node_name)
        .children(
            "privilege_list",
            privilege_list.iter().map(privilege_node).collect(),
        )
        .scalar("object_type_list", identifier_path(object_type_list))
        .scalar("name_path", identifier_path(name_path))
        .children(
            "grantee_expr_list",
            grantee_expr_list.iter().map(expr_node).collect(),
        )
}

fn privilege_node(privilege: &r::Privilege) -> Node {
    Node::new("Privilege")
        .scalar("action_type", to_string_literal(&privilege.action_type))
        .children(
            "unit_list",
            privilege
                .unit_list
                .iter()
                .map(|unit| {
                    Node::new("ObjectUnit").scalar("name_path", identifier_path(&unit.name_path))
                })
                .collect(),
        )
}

fn identifier_path(names: &[String]) -> String {
    names
        .iter()
        .map(|n| to_identifier_literal(n))
        .collect::<Vec<_>>()
        .join(".")
}

fn identifier_list(names: &[String]) -> String {
    format!(
        "[{}]",
        names
            .iter()
            .map(|n| to_identifier_literal(n))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn element_table_node(table: &r::GraphElementTable) -> Node {
    let node = Node::new("GraphElementTable")
        .scalar("alias", to_string_literal(&table.alias))
        .child("input_scan", table_scan_node(&table.input_scan))
        .children("key_list", table.key_list.iter().map(expr_node).collect());
    let node = node
        .opt_child(
            "source_node_reference",
            table
                .source_node_reference
                .as_ref()
                .map(node_reference_node),
        )
        .opt_child(
            "dest_node_reference",
            table.dest_node_reference.as_ref().map(node_reference_node),
        );
    node.opt_scalar(
        "label_name_list",
        (!table.label_name_list.is_empty())
            .then(|| name_list(table.label_name_list.iter().map(String::as_str))),
    )
    .children(
        "property_definition_list",
        table
            .property_definition_list
            .iter()
            .map(|definition| {
                let node = Node::new("GraphPropertyDefinition")
                    .child("expr", expr_node(&definition.expr))
                    .scalar("sql", to_string_literal(&definition.sql))
                    .scalar(
                        "property_declaration_name",
                        to_string_literal(&definition.property_declaration_name),
                    );
                node.option_list("options_list", &definition.option_list)
                    .flag("is_measure", definition.is_measure)
            })
            .collect(),
    )
}

fn node_reference_node(reference: &r::GraphNodeTableReference) -> Node {
    Node::new("GraphNodeTableReference")
        .scalar(
            "node_table_identifier",
            to_string_literal(&reference.node_table_identifier),
        )
        .children(
            "edge_table_column_list",
            reference
                .edge_table_column_list
                .iter()
                .map(expr_node)
                .collect(),
        )
        .children(
            "node_table_column_list",
            reference
                .node_table_column_list
                .iter()
                .map(expr_node)
                .collect(),
        )
}

fn table_scan_node(t: &r::TableScan) -> Node {
    scan_node(&r::Scan::Table(Box::new(t.clone())))
}

fn access_list_field(node: Node, list: &[r::ObjectAccess]) -> Node {
    if list.is_empty() {
        return node;
    }
    node.scalar(
        "column_access_list",
        list.iter().map(|a| a.label()).collect::<Vec<_>>().join(","),
    )
}

fn assert_rows_modified_field(node: Node, clause: Option<&r::AssertRowsModified>) -> Node {
    node.opt_child(
        "assert_rows_modified",
        clause.map(|a| Node::new("AssertRowsModified").child("rows", expr_node(&a.rows))),
    )
}

fn name_list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    format!("[{}]", names.collect::<Vec<_>>().join(", "))
}

fn insert_row_node(row: &r::InsertRow) -> Node {
    Node::new("InsertRow").children(
        "value_list",
        row.value_list.iter().map(dml_value_node).collect(),
    )
}

fn dml_value_node(value: &r::DmlValue) -> Node {
    let inner = match value {
        r::DmlValue::Value(e) => expr_node(e),
        r::DmlValue::Default(ty) => Node::new("DMLDefault").scalar("type", ty.debug_string()),
    };
    Node::new("DMLValue").child("value", inner)
}

fn update_item_node(item: &r::UpdateItem) -> Node {
    Node::new("UpdateItem")
        .child("target", expr_node(&item.target))
        .child("set_value", dml_value_node(&item.set_value))
}

fn merge_when_node(when: &r::MergeWhen) -> Node {
    let mut node = Node::new("MergeWhen").scalar("match_type", when.match_type.label());
    node = node.opt_expr("match_expr", when.match_expr.as_ref());
    node = node.scalar("action_type", when.action_type.label());
    node = node.nonempty_columns("insert_column_list", &when.insert_column_list);
    node = node.opt_child("insert_row", when.insert_row.as_ref().map(insert_row_node));
    node.children(
        "update_item_list",
        when.update_item_list.iter().map(update_item_node).collect(),
    )
}

fn output_column_node(oc: &r::OutputColumn) -> Node {
    Node::new(format!(
        "{} AS {} [{}]",
        column_full(&oc.column),
        to_identifier_literal(&oc.name),
        oc.column.ty.debug_string()
    ))
}

fn scan_node(scan: &r::Scan) -> Node {
    let mut node = Node::new(scan_kind(scan));
    node = node.nonempty_columns("column_list", scan.column_list());
    node = node.option_list("hint_list", scan.hint_list());
    node = node.flag("is_ordered", scan.is_ordered());
    if let Some(source) = scan.node_source() {
        node = node.scalar("node_source", to_string_literal(source.label()));
    }

    match scan {
        r::Scan::SingleRow => node,
        r::Scan::RelationArgument(argument) => {
            node = node.scalar("name", to_string_literal(&argument.name));
            node = node.flag("is_value_table", argument.is_value_table);
            node
        }
        r::Scan::Table(t) => {
            node = node.scalar("table", t.table.name().to_string());
            node = node.opt_expr("for_system_time_expr", t.for_system_time_expr.as_deref());
            node = node.nonempty_indexes("column_index_list", &t.column_index_list);
            node.opt_scalar("alias", t.alias.as_deref().map(to_string_literal))
        }
        r::Scan::Tvf(tvf) => {
            let catalog = match &tvf.tvf {
                r::TableValuedFunctionIdentity::Builtin(builtin) => builtin.name().to_owned(),
                r::TableValuedFunctionIdentity::GraphExpand(_) => "GRAPH_EXPAND".to_owned(),
                r::TableValuedFunctionIdentity::Catalog(function) => function.name_path().join("."),
            };
            node = node
                .scalar("tvf", catalog)
                .scalar("signature", concrete_signature_string(tvf))
                .children(
                    "argument_list",
                    tvf.argument_list
                        .iter()
                        .enumerate()
                        .map(|(index, argument)| {
                            if matches!(argument, r::TvfArgument::Omitted)
                                && tvf
                                    .function_call_signature
                                    .arguments
                                    .get(index)
                                    .is_some_and(|argument| argument.kind.is_relation())
                            {
                                Node::new("FunctionArgument")
                                    .child("scan", Node::new("UnsetArgumentScan"))
                            } else {
                                tvf_argument_node(argument)
                            }
                        })
                        .collect(),
                );
            node = node.nonempty_indexes("column_index_list", &tvf.column_index_list);
            if let Some(alias) = &tvf.alias {
                node = node.scalar("alias", to_string_literal(alias));
            }
            node.scalar(
                "function_call_signature",
                resolved_tvf_signature_string(tvf),
            )
        }
        r::Scan::Array(a) => {
            node = node.opt_scan("input_scan", a.input.as_deref());
            node = node
                .children(
                    "array_expr_list",
                    a.array_expr_list.iter().map(expr_node).collect(),
                )
                .scalar(
                    "element_column_list",
                    column_list_string(&a.element_column_list),
                );
            node = node.opt_child(
                "array_offset_column",
                a.array_offset_column.as_ref().map(column_holder),
            );
            node = node.opt_expr("join_expr", a.join_expr.as_ref());
            node = node.flag("is_outer", a.is_outer);
            node
        }
        r::Scan::Sample(sample) => {
            node = node
                .child("input_scan", scan_node(&sample.input_scan))
                .scalar("method", to_string_literal(&sample.method))
                .child("size", expr_node(&sample.size))
                .scalar(
                    "unit",
                    match sample.unit {
                        r::SampleUnit::Rows => "ROWS",
                        r::SampleUnit::Percent => "PERCENT",
                    },
                );
            node = node.opt_expr("repeatable_argument", sample.repeatable_argument.as_ref());
            node = node.opt_child(
                "weight_column",
                sample.weight_column.as_ref().map(column_holder),
            );
            node.children(
                "partition_by_list",
                sample.partition_by_list.iter().map(expr_node).collect(),
            )
        }
        r::Scan::Filter(f) => node
            .child("input_scan", scan_node(&f.input))
            .child("filter_expr", expr_node(&f.predicate)),
        r::Scan::Project(p) => node
            .children(
                "expr_list",
                p.exprs.iter().map(computed_column_node).collect(),
            )
            .child("input_scan", scan_node(&p.input)),
        r::Scan::Aggregate(a) => aggregate_base_node(node, &a.input, &a.base),
        r::Scan::DifferentialPrivacyAggregate(a) => {
            let node = aggregate_base_node(node, &a.input, &a.base);
            node.option_list("option_list", &a.option_list)
        }
        r::Scan::AggregationThresholdAggregate(a) => {
            let node = aggregate_base_node(node, &a.input, &a.base);
            node.option_list("option_list", &a.option_list)
        }
        r::Scan::Pivot(p) => node
            .child("input_scan", scan_node(&p.input))
            .children(
                "group_by_list",
                p.group_by_list.iter().map(computed_column_node).collect(),
            )
            .children(
                "pivot_expr_list",
                p.pivot_expr_list
                    .iter()
                    .map(|expr| {
                        expr_node(&expr.expr).prepend_scalar(
                            "parse_location",
                            format!("{}-{}", expr.parse_location.start, expr.parse_location.end),
                        )
                    })
                    .collect(),
            )
            .child(
                "for_expr",
                expr_node(&p.for_expr.expr).prepend_scalar(
                    "parse_location",
                    format!(
                        "{}-{}",
                        p.for_expr.parse_location.start, p.for_expr.parse_location.end
                    ),
                ),
            )
            .children(
                "pivot_value_list",
                p.pivot_value_list
                    .iter()
                    .map(|value| {
                        let node = expr_node(&value.expr);
                        node.flag(
                            "preserve_in_literal_remover",
                            value.preserve_in_literal_remover,
                        )
                    })
                    .collect(),
            )
            .children(
                "pivot_column_list",
                p.pivot_column_list
                    .iter()
                    .map(|column| {
                        Node::new("PivotColumn")
                            .scalar("column", column_full(&column.column))
                            .scalar("pivot_expr_index", column.pivot_expr_index.to_string())
                            .scalar("pivot_value_index", column.pivot_value_index.to_string())
                    })
                    .collect(),
            ),
        r::Scan::Unpivot(u) => node
            .child("input_scan", scan_node(&u.input))
            .scalar(
                "value_column_list",
                column_list_string(&u.value_column_list),
            )
            .scalar("label_column", column_full(&u.label_column))
            .children("label_list", u.label_list.iter().map(expr_node).collect())
            .children(
                "unpivot_arg_list",
                u.unpivot_arg_list
                    .iter()
                    .map(|arg| {
                        Node::new("UnpivotArg").children(
                            "column_list",
                            arg.column_list.iter().map(expr_node).collect(),
                        )
                    })
                    .collect(),
            )
            .children(
                "projected_input_column_list",
                u.projected_input_column_list
                    .iter()
                    .map(computed_column_node)
                    .collect(),
            )
            .scalar("include_nulls", bool_label(u.include_nulls)),
        r::Scan::Analytic(a) => node.child("input_scan", scan_node(&a.input)).children(
            "function_group_list",
            a.function_group_list
                .iter()
                .map(analytic_group_node)
                .collect(),
        ),
        r::Scan::MatchRecognize(m) => {
            node = node
                .child("input_scan", scan_node(&m.input))
                .option_list("option_list", &m.option_list)
                .children(
                    "analytic_function_group_list",
                    m.analytic_function_group_list
                        .iter()
                        .map(analytic_group_node)
                        .collect(),
                )
                .children(
                    "pattern_variable_definition_list",
                    m.pattern_variable_definition_list
                        .iter()
                        .map(|d| {
                            Node::new("MatchRecognizeVariableDefinition")
                                .scalar("name", to_string_literal(&d.name))
                                .child("predicate", expr_node(&d.predicate))
                        })
                        .collect(),
                )
                .child("pattern", match_pattern_node(&m.pattern));
            node = node.scalar(
                "after_match_skip_mode",
                match m.after_match_skip_mode {
                    r::AfterMatchSkipMode::EndOfMatch => "END_OF_MATCH",
                    r::AfterMatchSkipMode::NextRow => "NEXT_ROW",
                },
            );
            node = node.children(
                "measure_group_list",
                m.measure_group_list
                    .iter()
                    .map(|group| {
                        let mut group_node = Node::new("MeasureGroup");
                        if let Some(variable) = &group.pattern_variable_ref {
                            group_node = group_node.child(
                                "pattern_variable_ref",
                                Node::new("MatchRecognizePatternVariableRef")
                                    .scalar("name", to_string_literal(variable)),
                            );
                        }
                        group_node.children(
                            "aggregate_list",
                            group
                                .aggregate_list
                                .iter()
                                .map(computed_column_node)
                                .collect(),
                        )
                    })
                    .collect(),
            );
            for (field, column) in [
                ("match_number_column", &m.match_number_column),
                ("match_row_number_column", &m.match_row_number_column),
                ("classifier_column", &m.classifier_column),
            ] {
                node = node.scalar(field, column_full(column));
            }
            node
        }
        r::Scan::OrderBy(o) => node.child("input_scan", scan_node(&o.input)).children(
            "order_by_item_list",
            o.items.iter().map(order_by_item_node).collect(),
        ),
        r::Scan::LimitOffset(l) => {
            node = node
                .child("input_scan", scan_node(&l.input))
                .child("limit", expr_node(&l.limit));
            node.opt_expr("offset", l.offset.as_ref())
        }
        r::Scan::Join(j) => {
            if j.join_type != r::JoinType::Inner {
                node = node.scalar("join_type", j.join_type.label());
            }
            node = node
                .child("left_scan", scan_node(&j.left))
                .child("right_scan", scan_node(&j.right));
            node = node.opt_expr("join_expr", j.join_expr.as_ref());
            node.flag("has_using", j.has_using)
        }
        r::Scan::With(w) => {
            node = node
                .children(
                    "with_entry_list",
                    w.entries.iter().map(with_entry_node).collect(),
                )
                .child("query", scan_node(&w.query));
            node.flag("recursive", w.recursive)
        }
        r::Scan::WithRef(w) => {
            node.scalar("with_query_name", to_string_literal(&w.with_query_name))
        }
        r::Scan::SetOperation(so) => {
            node = node.scalar("op_type", so.op_type.label()).children(
                "input_item_list",
                so.input_item_list
                    .iter()
                    .map(set_operation_item_node)
                    .collect(),
            );
            if so.column_match_mode != r::SetOperationColumnMatchMode::ByPosition {
                node = node.scalar(
                    "column_match_mode",
                    match so.column_match_mode {
                        r::SetOperationColumnMatchMode::ByPosition => unreachable!(),
                        r::SetOperationColumnMatchMode::Corresponding => "CORRESPONDING",
                        r::SetOperationColumnMatchMode::CorrespondingBy => "CORRESPONDING_BY",
                    },
                );
            }
            if so.column_propagation_mode != r::SetOperationColumnPropagationMode::Strict {
                node = node.scalar(
                    "column_propagation_mode",
                    match so.column_propagation_mode {
                        r::SetOperationColumnPropagationMode::Strict => unreachable!(),
                        r::SetOperationColumnPropagationMode::Inner => "INNER",
                        r::SetOperationColumnPropagationMode::Left => "LEFT",
                        r::SetOperationColumnPropagationMode::Full => "FULL",
                    },
                );
            }
            node
        }
        r::Scan::Recursive(recursive) => node
            .scalar("op_type", recursive.op_type.label())
            .child(
                "non_recursive_term",
                set_operation_item_node(&recursive.non_recursive_term),
            )
            .child(
                "recursive_term",
                set_operation_item_node(&recursive.recursive_term),
            ),
        r::Scan::RecursiveRef(_) => node,
        r::Scan::GraphRef(_) => node,
        r::Scan::GraphPattern(pattern) => {
            node = node.children(
                "input_scan_list",
                pattern.input_scan_list.iter().map(scan_node).collect(),
            );
            node = node.opt_child("filter_expr", pattern.filter_expr.as_ref().map(expr_node));
            node = node.opt_child(
                "input_scan",
                pattern.input_scan.as_ref().map(|input| scan_node(input)),
            );
            node = node.flag("optional", pattern.optional);
            node
        }
        r::Scan::GraphNode(element) => {
            node = node.opt_child("filter_expr", element.filter_expr.as_ref().map(expr_node));
            node.child(
                "label_expr",
                graph_label_node(&element.label_expr, &element.column_list[0].ty),
            )
            .scalar(
                "target_element_table_list",
                format!(
                    "[{}]",
                    element
                        .target_element_table_list
                        .iter()
                        .map(|table| table.element().full_name())
                        .collect::<Vec<_>>()
                        .join(",")
                ),
            )
        }
        r::Scan::GraphEdge(element) => {
            node = node.opt_child("filter_expr", element.filter_expr.as_ref().map(expr_node));
            node = node
                .child(
                    "label_expr",
                    graph_label_node(&element.label_expr, &element.column_list[0].ty),
                )
                .scalar(
                    "target_element_table_list",
                    format!(
                        "[{}]",
                        element
                            .target_element_table_list
                            .iter()
                            .map(|table| table.element().full_name())
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                )
                .scalar(
                    "orientation",
                    match element.orientation {
                        r::GraphEdgeOrientation::Any => "ANY",
                        r::GraphEdgeOrientation::Left => "LEFT",
                        r::GraphEdgeOrientation::Right => "RIGHT",
                    },
                )
                .option_list("lhs_hint_list", &element.lhs_hint_list)
                .option_list("rhs_hint_list", &element.rhs_hint_list);
            node = node.opt_child("cost_expr", element.cost_expr.as_ref().map(expr_node));
            node
        }
        r::Scan::GraphPath(path) => {
            node = node.children(
                "input_scan_list",
                path.input_scan_list.iter().map(scan_node).collect(),
            );
            node = node.opt_expr("filter_expr", path.filter_expr.as_ref());
            node = node.opt_child("path", path.path.as_ref().map(column_holder));
            node = node
                .scalar("head", column_full(&path.head))
                .scalar("tail", column_full(&path.tail))
                .option_list("path_hint_list", &path.path_hint_list);
            if let Some(quantifier) = &path.quantifier {
                let mut quantifier_node = Node::new("GraphPathPatternQuantifier")
                    .child("lower_bound", expr_node(&quantifier.lower_bound));
                if let Some(upper) = &quantifier.upper_bound {
                    quantifier_node = quantifier_node.child("upper_bound", expr_node(upper));
                }
                node = node.child("quantifier", quantifier_node);
            }
            node = node.children(
                "group_variable_list",
                path.group_variable_list
                    .iter()
                    .map(|variable| {
                        Node::new("GraphMakeArrayVariable")
                            .scalar("element", column_full(&variable.element))
                            .scalar("array", column_full(&variable.array))
                    })
                    .collect(),
            );
            if let Some(mode) = path.path_mode {
                node = node.child(
                    "path_mode",
                    Node::new("GraphPathMode").scalar(
                        "path_mode",
                        match mode {
                            r::GraphPathMode::Walk => "WALK",
                            r::GraphPathMode::Trail => "TRAIL",
                            r::GraphPathMode::Simple => "SIMPLE",
                            r::GraphPathMode::Acyclic => "ACYCLIC",
                        },
                    ),
                );
            }
            if let Some(search) = &path.search_prefix {
                let mut search_node = Node::new("GraphPathSearchPrefix").scalar(
                    "type",
                    match search.prefix_type {
                        r::GraphPathSearchPrefixType::Any => "ANY",
                        r::GraphPathSearchPrefixType::Shortest => "SHORTEST",
                        r::GraphPathSearchPrefixType::Cheapest => "CHEAPEST",
                    },
                );
                if let Some(count) = &search.path_count {
                    search_node = search_node.child("path_count", expr_node(count));
                }
                node = node.child("search_prefix", search_node);
            }
            if let Some(cost) = &path.path_cost {
                node = node.child(
                    "path_cost",
                    Node::new("GraphPathCost")
                        .scalar("cost_supertype", cost.cost_supertype.debug_string()),
                );
            }
            node
        }
        r::Scan::GraphLinear(linear) => node.children(
            "scan_list",
            linear.scan_list.iter().map(scan_node).collect(),
        ),
        r::Scan::GraphTable(table) => node
            .scalar("property_graph", table.property_graph.full_name())
            .child("input_scan", scan_node(&table.input_scan))
            .children(
                "shape_expr_list",
                table
                    .shape_expr_list
                    .iter()
                    .map(computed_column_node)
                    .collect(),
            ),
        r::Scan::GraphCall(call) => node
            .scalar("optional", bool_label(call.optional))
            .child("subquery", scan_node(&call.subquery))
            .child("input_scan", scan_node(&call.input_scan))
            .children(
                "parameter_list",
                call.parameter_list
                    .iter()
                    .map(key_column_ref_node)
                    .collect(),
            ),
    }
}

fn key_column_ref_node(key: &r::KeyColumnRef) -> Node {
    column_ref_node(&key.column, key.is_correlated)
}

fn set_operation_item_node(item: &r::SetOperationItem) -> Node {
    Node::new("SetOperationItem")
        .child("scan", scan_node(&item.scan))
        .scalar(
            "output_column_list",
            column_list_string(&item.output_column_list),
        )
}

fn with_entry_node(entry: &r::WithEntry) -> Node {
    Node::new("WithEntry")
        .scalar("with_query_name", to_string_literal(&entry.name))
        .child("with_subquery", scan_node(&entry.subquery))
}

fn aggregate_base_node(node: Node, input: &r::Scan, base: &r::AggregateBase) -> Node {
    let node = node.child("input_scan", scan_node(input)).children(
        "group_by_list",
        base.group_by_list
            .iter()
            .map(computed_column_node)
            .collect(),
    );
    collation_list_field(node, base.key_collations())
        .children(
            "aggregate_list",
            base.aggregate_list
                .iter()
                .map(computed_column_node)
                .collect(),
        )
        .children(
            "grouping_set_list",
            base.grouping_set_list
                .iter()
                .map(grouping_set_node)
                .collect(),
        )
        .children(
            "grouping_call_list",
            base.grouping_call_list
                .iter()
                .map(grouping_call_node)
                .collect(),
        )
}

fn scan_kind(scan: &r::Scan) -> &'static str {
    match scan {
        r::Scan::SingleRow => "SingleRowScan",
        r::Scan::Table(_) => "TableScan",
        r::Scan::RelationArgument(_) => "RelationArgumentScan",
        r::Scan::Tvf(_) => "TVFScan",
        r::Scan::Array(_) => "ArrayScan",
        r::Scan::Sample(_) => "SampleScan",
        r::Scan::Filter(_) => "FilterScan",
        r::Scan::Project(_) => "ProjectScan",
        r::Scan::Aggregate(_) => "AggregateScan",
        r::Scan::DifferentialPrivacyAggregate(_) => "DifferentialPrivacyAggregateScan",
        r::Scan::AggregationThresholdAggregate(_) => "AggregationThresholdAggregateScan",
        r::Scan::Pivot(_) => "PivotScan",
        r::Scan::Unpivot(_) => "UnpivotScan",
        r::Scan::Analytic(_) => "AnalyticScan",
        r::Scan::MatchRecognize(_) => "MatchRecognizeScan",
        r::Scan::OrderBy(_) => "OrderByScan",
        r::Scan::LimitOffset(_) => "LimitOffsetScan",
        r::Scan::Join(_) => "JoinScan",
        r::Scan::With(_) => "WithScan",
        r::Scan::WithRef(_) => "WithRefScan",
        r::Scan::SetOperation(_) => "SetOperationScan",
        r::Scan::Recursive(_) => "RecursiveScan",
        r::Scan::RecursiveRef(_) => "RecursiveRefScan",
        r::Scan::GraphRef(_) => "GraphRefScan",
        r::Scan::GraphPattern(_) => "GraphScan",
        r::Scan::GraphNode(_) => "GraphNodeScan",
        r::Scan::GraphEdge(_) => "GraphEdgeScan",
        r::Scan::GraphPath(_) => "GraphPathScan",
        r::Scan::GraphLinear(_) => "GraphLinearScan",
        r::Scan::GraphTable(_) => "GraphTableScan",
        r::Scan::GraphCall(_) => "GraphCallScan",
    }
}

fn match_pattern_node(pattern: &r::MatchRecognizePatternExpr) -> Node {
    match pattern {
        r::MatchRecognizePatternExpr::Empty => Node::new("MatchRecognizePatternEmpty"),
        r::MatchRecognizePatternExpr::Anchor(anchor) => Node::new("MatchRecognizePatternAnchor")
            .scalar(
                "mode",
                match anchor {
                    r::MatchRecognizePatternAnchor::Start => "START",
                    r::MatchRecognizePatternAnchor::End => "END",
                },
            ),
        r::MatchRecognizePatternExpr::VariableRef(name) => {
            Node::new("MatchRecognizePatternVariableRef").scalar("name", to_string_literal(name))
        }
        r::MatchRecognizePatternExpr::Operation {
            op_type,
            operand_list,
        } => Node::new("MatchRecognizePatternOperation")
            .scalar(
                "op_type",
                match op_type {
                    r::MatchRecognizePatternOperationType::Concat => "CONCAT",
                    r::MatchRecognizePatternOperationType::Alternate => "ALTERNATE",
                },
            )
            .children(
                "operand_list",
                operand_list.iter().map(match_pattern_node).collect(),
            ),
        r::MatchRecognizePatternExpr::Quantification {
            operand,
            lower_bound,
            upper_bound,
            is_reluctant,
        } => {
            let mut node = Node::new("MatchRecognizePatternQuantification")
                .child("operand", match_pattern_node(operand))
                .child("lower_bound", expr_node(lower_bound));
            node = node.opt_expr("upper_bound", upper_bound.as_deref());
            node.scalar("is_reluctant", bool_label(*is_reluctant))
        }
    }
}

fn computed_column_node(cc: &r::ComputedColumn) -> Node {
    named_value_node(column_short(&cc.column), expr_node(&cc.expr))
}

fn named_value_node(name: String, expr: Node) -> Node {
    if expr.has_node_fields() {
        Node::new(format!("{name} :=")).child("", expr)
    } else {
        Node {
            name: format!("{name} := {}", expr.name),
            fields: expr.fields,
        }
    }
}

fn analytic_group_node(group: &r::AnalyticFunctionGroup) -> Node {
    let mut node = Node::new("AnalyticFunctionGroup");
    if let Some(p) = &group.partition_by {
        node = node.child(
            "partition_by",
            collation_list_field(
                Node::new("WindowPartitioning")
                    .children(
                        "partition_by_list",
                        p.partition_by_list
                            .iter()
                            .map(key_column_ref_node)
                            .collect(),
                    )
                    .option_list("hint_list", &p.hint_list),
                p.key_collations(),
            ),
        );
    }
    if let Some(o) = &group.order_by {
        node = node.child(
            "order_by",
            Node::new("WindowOrdering")
                .children(
                    "order_by_item_list",
                    o.order_by_item_list
                        .iter()
                        .map(order_by_item_node)
                        .collect(),
                )
                .option_list("hint_list", &o.hint_list),
        );
    }
    node.children(
        "analytic_function_list",
        group
            .analytic_function_list
            .iter()
            .map(computed_column_node)
            .collect(),
    )
}

fn window_frame_node(frame: &r::WindowFrame) -> Node {
    Node::new(format!("WindowFrame(frame_unit={})", frame.unit.label()))
        .child("start_expr", window_frame_expr_node(&frame.start))
        .child("end_expr", window_frame_expr_node(&frame.end))
}

fn window_frame_expr_node(boundary: &r::WindowFrameExpr) -> Node {
    let node = Node::new(format!(
        "WindowFrameExpr(boundary_type={})",
        boundary.boundary_type().label()
    ));
    node.opt_child("", boundary.offset().map(expr_node))
}

fn order_by_item_node(item: &r::OrderByItem) -> Node {
    let mut node =
        Node::new("OrderByItem").child("column_ref", key_column_ref_node(&item.column_ref));
    node = node.flag("is_descending", item.is_descending);
    node = match item.null_order {
        r::NullOrderMode::Unspecified => node,
        r::NullOrderMode::NullsFirst => node.scalar("null_order", "NULLS_FIRST"),
        r::NullOrderMode::NullsLast => node.scalar("null_order", "NULLS_LAST"),
    };
    collation_field(node, "collation", &item.collation)
}

fn grouping_set_multi_column_node(item: &r::GroupingSetMultiColumn) -> Node {
    Node::new("GroupingSetMultiColumn").children(
        "column_list",
        item.column_list.iter().map(expr_node).collect(),
    )
}

const UPSTREAM_BUILDS_A_GROUPING_ARGUMENT_UNCORRELATED: bool = false;

fn grouping_call_node(call: &r::GroupingCall) -> Node {
    Node::new("GroupingCall")
        .child(
            "group_by_column",
            column_ref_node(
                &call.group_by_column,
                UPSTREAM_BUILDS_A_GROUPING_ARGUMENT_UNCORRELATED,
            ),
        )
        .scalar("output_column", column_full(&call.output_column))
}

fn grouping_set_node(set: &r::GroupingSet) -> Node {
    match set {
        r::GroupingSet::Set(columns) => Node::new("GroupingSet").children(
            "group_by_column_list",
            columns.iter().map(expr_node).collect(),
        ),
        r::GroupingSet::Rollup(items) => Node::new("Rollup").children(
            "rollup_column_list",
            items.iter().map(grouping_set_multi_column_node).collect(),
        ),
        r::GroupingSet::Cube(items) => Node::new("Cube").children(
            "cube_column_list",
            items.iter().map(grouping_set_multi_column_node).collect(),
        ),
    }
}

fn expr_node(expr: &r::Expr) -> Node {
    match expr {
        r::Expr::Literal {
            value,
            ty,
            has_explicit_type,
            float_literal_id: _,
        } => {
            let node = Node::new("Literal")
                .scalar("type", ty.debug_string())
                .scalar("value", value_string(value, ty));
            node.flag("has_explicit_type", *has_explicit_type)
        }
        r::Expr::ColumnRef {
            column,
            is_correlated,
        } => column_ref_node(column, *is_correlated),
        r::Expr::CatalogColumnRef { name, ty } => Node::new("CatalogColumnRef")
            .scalar("type", ty.debug_string())
            .scalar("name", to_string_literal(name)),
        r::Expr::ArgumentRef {
            name,
            ty,
            argument_kind,
            parse_location,
        } => {
            let node = Node::new("ArgumentRef");
            let node = match parse_location {
                Some(span) => node.scalar("parse_location", format!("{}-{}", span.start, span.end)),
                None => node,
            };
            let node = node
                .scalar("type", ty.debug_string())
                .scalar("name", to_string_literal(name));
            match argument_kind {
                r::ArgumentKind::Scalar => node,
                kind => node.scalar("argument_kind", kind.label()),
            }
        }
        r::Expr::FunctionCall {
            hint_list,
            function,
            written_alias: _,
            args,
            ty,
            error_mode,
            signature,
            collation_list,
        } => {
            let node = type_annotation_field(
                Node::new(format!(
                    "FunctionCall({}{}({}) -> {})",
                    error_mode_prefix(*error_mode),
                    qualified_function_name(function),
                    signature_string(&signature.arguments(args)),
                    ty.debug_string()
                )),
                collation_list.result(),
            )
            .children("", scalar_function_arguments(function, args))
            .option_list("hint_list", hint_list);
            collation_list_field(node, collation_list.operation().into_iter())
        }
        r::Expr::AggregateFunctionCall(call) => {
            let r::AggregateCall {
                hint_list,
                function,
                written_alias: _,
                args,
                distinct,
                null_handling,
                where_expr,
                having_modifier,
                multi_level,
                order_by_item_list,
                limit,
                ty,
                error_mode,
                signature,
                collation_list,
            } = &**call;
            let mut node = type_annotation_field(
                Node::new(format!(
                    "AggregateFunctionCall({}{}({}) -> {})",
                    error_mode_prefix(*error_mode),
                    qualified_function_name(function),
                    signature_string(&signature.arguments(args)),
                    ty.debug_string()
                )),
                collation_list.result(),
            )
            .children("", args.iter().map(expr_node).collect())
            .option_list("hint_list", hint_list);
            node = collation_list_field(node, collation_list.operation().into_iter());
            node = node.flag("distinct", *distinct);
            if let Some(label) = null_handling.label() {
                node = node.scalar("null_handling_modifier", label);
            }
            node = node.opt_expr("where_expr", where_expr.as_deref());
            if let Some(having) = having_modifier {
                let kind = match having.kind {
                    r::AggregateHavingModifierKind::Max => "MAX",
                    r::AggregateHavingModifierKind::Min => "MIN",
                };
                node = node.child(
                    "having_modifier",
                    Node::new("AggregateHavingModifier")
                        .scalar("kind", kind)
                        .child("having_expr", expr_node(&having.expr)),
                );
            }
            node = node.children(
                "order_by_item_list",
                order_by_item_list.iter().map(order_by_item_node).collect(),
            );
            node = node.opt_expr("limit", limit.as_deref());
            if let Some(grouping) = multi_level {
                node = node.children(
                    "group_by_list",
                    grouping
                        .group_by_list
                        .iter()
                        .map(computed_column_node)
                        .collect(),
                );
                node = node.option_list("group_by_hint_list", &grouping.hint_list);
                node = node.children(
                    "group_by_aggregate_list",
                    grouping
                        .aggregate_list
                        .iter()
                        .map(computed_column_node)
                        .collect(),
                );
                node = node.opt_expr("having_expr", grouping.having_expr.as_deref());
            }
            node
        }
        r::Expr::ArrayAggregate(array) => type_annotation_field(
            Node::new("ArrayAggregate"),
            &array.aggregate.value_collation(),
        )
        .scalar("type", array.aggregate.ty().debug_string())
        .child("array", expr_node(&array.array))
        .scalar("element_column", column_full(&array.element_column))
        .children(
            "pre_aggregate_computed_column_list",
            array
                .pre_aggregate_computed_column_list
                .iter()
                .map(computed_column_node)
                .collect(),
        )
        .child("aggregate", expr_node(&array.aggregate)),
        r::Expr::AnalyticFunctionCall(call) => {
            let r::AnalyticCall {
                hint_list,
                function,
                written_alias: _,
                args,
                distinct,
                null_handling,
                where_expr,
                window_frame,
                ty,
                error_mode,
                signature,
                collation_list,
            } = &**call;
            let mut node = type_annotation_field(
                Node::new(format!(
                    "AnalyticFunctionCall({}{}({}) -> {})",
                    error_mode_prefix(*error_mode),
                    qualified_function_name(function),
                    signature_string(&signature.arguments(args)),
                    ty.debug_string()
                )),
                collation_list.result(),
            )
            .children("", args.iter().map(expr_node).collect())
            .option_list("hint_list", hint_list);
            node = collation_list_field(node, collation_list.operation().into_iter());
            node = node.flag("distinct", *distinct);
            if let Some(label) = null_handling.label() {
                node = node.scalar("null_handling_modifier", label);
            }
            node = node.opt_expr("where_expr", where_expr.as_deref());
            node.opt_child(
                "window_frame",
                window_frame.as_ref().map(|f| window_frame_node(f)),
            )
        }
        r::Expr::Parameter {
            binding,
            ty,
            declaration,
        } => {
            let node = Node::new("Parameter");
            let node = node.opt_scalar(
                "parse_location",
                declaration.span().map(|s| format!("{}-{}", s.start, s.end)),
            );
            let node = node.scalar("type", ty.debug_string());
            let node = match binding {
                r::ParameterBinding::Name(name) => node.scalar("name", to_string_literal(name)),
                r::ParameterBinding::Position(position) => {
                    node.scalar("position", position.to_string())
                }
            };
            node.flag("is_untyped", declaration.is_untyped())
        }
        r::Expr::Constant { constant, ty } => {
            let node = Node::new("Constant")
                .scalar("", constant.full_name())
                .scalar("type", ty.debug_string());
            node.opt_scalar("value", constant.value().map(|v| value_string(v, ty)))
        }
        r::Expr::SystemVariable { name_path, ty } => Node::new("SystemVariable")
            .scalar("", name_path.join("."))
            .scalar("type", ty.debug_string()),
        r::Expr::Cast {
            collation,
            expr,
            ty,
            return_null_on_error,
            format,
        } => {
            let node = Node::new(format!(
                "Cast({} -> {})",
                expr.ty().debug_string(),
                ty.debug_string()
            ));
            let node = type_annotation_field(node, collation).children("", vec![expr_node(expr)]);
            let node = node.flag("return_null_on_error", *return_null_on_error);
            let node = node.opt_child("format", format.as_ref().map(|f| expr_node(&f.format)));
            let node = node.opt_child(
                "time_zone",
                format
                    .as_ref()
                    .and_then(|f| f.time_zone.as_ref())
                    .map(expr_node),
            );
            if collation.is_specified() {
                node.scalar(
                    "type_modifiers",
                    format!("collation:{}", collation_debug_string(collation)),
                )
            } else {
                node
            }
        }
        r::Expr::MakeStruct { fields, ty } => Node::new("MakeStruct")
            .scalar("type", ty.debug_string())
            .children("field_list", fields.iter().map(expr_node).collect()),
        r::Expr::MakeProto { fields, ty } => Node::new("MakeProto")
            .scalar("type", ty.debug_string())
            .children(
                "field_list",
                fields
                    .iter()
                    .map(|field| {
                        Node::new("MakeProtoField")
                            .scalar("field_descriptor", field.field.name())
                            .child("expr", expr_node(&field.expr))
                    })
                    .collect(),
            ),
        r::Expr::GetStructField {
            expr,
            field_idx,
            ty,
            field_expr_is_positional,
        } => {
            let node = Node::new("GetStructField")
                .scalar("type", ty.debug_string())
                .child("expr", expr_node(expr))
                .scalar("field_idx", field_idx.to_string());
            node.flag("field_expr_is_positional", *field_expr_is_positional)
        }
        r::Expr::GetProtoField {
            expr,
            field,
            get_has_bit,
            ty,
        } => {
            let node = Node::new("GetProtoField")
                .scalar("type", ty.debug_string())
                .child("expr", expr_node(expr))
                .scalar("field_descriptor", field.name());
            node.flag("get_has_bit", *get_has_bit)
        }
        r::Expr::GetJsonField {
            expr,
            field_name,
            ty,
        } => Node::new("GetJsonField")
            .scalar("type", ty.debug_string())
            .child("expr", expr_node(expr))
            .scalar("field_name", to_string_literal(field_name)),
        r::Expr::GraphGetElementProperty(property) => Node::new("GraphGetElementProperty")
            .scalar("type", property.ty.debug_string())
            .child("expr", expr_node(&property.expr))
            .scalar("property", property_declaration_string(&property.property)),
        r::Expr::WithExpr(with_expr) => Node::new("WithExpr")
            .scalar("type", with_expr.ty.debug_string())
            .children(
                "assignment_list",
                with_expr
                    .assignment_list
                    .iter()
                    .map(computed_column_node)
                    .collect(),
            )
            .child("expr", expr_node(&with_expr.expr)),
        r::Expr::SubqueryExpr(s) => {
            let node = Node::new("SubqueryExpr")
                .scalar("type", s.ty.debug_string())
                .scalar("subquery_type", s.subquery_type.label())
                .children(
                    "parameter_list",
                    s.parameter_list.iter().map(key_column_ref_node).collect(),
                );
            let node = node.opt_expr("in_expr", s.in_expr.as_deref());
            collation_field(node, "in_collation", &s.in_collation)
                .child("subquery", scan_node(&s.subquery))
                .option_list("hint_list", &s.hint_list)
        }
    }
}

fn graph_label_node(expr: &r::GraphLabelExpr, element_type: &Type) -> Node {
    let node = match expr {
        r::GraphLabelExpr::Wildcard { .. } => Node::new("GraphWildCardLabel"),
        r::GraphLabelExpr::Label(label) => {
            let mut node = Node::new("GraphLabel");
            if let Some(catalog_label) = &label.label {
                let Type::GraphElement(element) = element_type else {
                    panic!("a graph label belongs to a graph element type");
                };
                node = node.scalar(
                    "label",
                    format!(
                        "{}.{}",
                        element.graph_reference().join("."),
                        catalog_label.name()
                    ),
                );
            }
            node = node.opt_expr("label_name", label.label_name.as_ref());
            node
        }
        r::GraphLabelExpr::Nary {
            op, operand_list, ..
        } => Node::new("GraphLabelNaryExpr")
            .scalar(
                "op",
                match op {
                    r::GraphLabelLogicalOp::Not => "NOT",
                    r::GraphLabelLogicalOp::And => "AND",
                    r::GraphLabelLogicalOp::Or => "OR",
                },
            )
            .children(
                "operand_list",
                operand_list
                    .iter()
                    .map(|operand| graph_label_node(operand, element_type))
                    .collect(),
            ),
    };
    match expr.parse_location() {
        Some(span) => node.prepend_scalar("parse_location", format!("{}-{}", span.start, span.end)),
        None => node,
    }
}

fn column_ref_node(column: &r::ResolvedColumn, is_correlated: bool) -> Node {
    let node = type_annotation_field(
        Node::new("ColumnRef").scalar("type", column.ty.debug_string()),
        &column.collation,
    )
    .scalar("column", column_full(column));
    node.flag("is_correlated", is_correlated)
}

fn column_holder(column: &r::ResolvedColumn) -> Node {
    Node::new("ColumnHolder").scalar("column", column_full(column))
}

fn annotation_map_string(collation: &Collation) -> String {
    if collation.is_specified() {
        collation_string(collation)
    } else {
        String::new()
    }
}

fn column_full(c: &r::ResolvedColumn) -> String {
    format!(
        "{}.{}#{}{}",
        c.table_name,
        c.name,
        c.id,
        annotation_map_string(&c.collation)
    )
}

fn column_short(c: &r::ResolvedColumn) -> String {
    format!("{}#{}", c.name, c.id)
}

fn column_list_string(list: &[r::ResolvedColumn]) -> String {
    if list.is_empty() {
        return "[]".to_string();
    }
    let common = &list[0].table_name;
    let factor = list.len() > 1 && list.iter().all(|c| &c.table_name == common);
    let render = if factor { column_short } else { column_full };
    let body = list.iter().map(render).collect::<Vec<_>>().join(", ");
    if factor {
        format!("{common}.[{body}]")
    } else {
        format!("[{body}]")
    }
}

fn int_list(values: &[usize]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn signature_string(signature: &[r::SignatureArgument]) -> String {
    signature
        .iter()
        .map(|argument| {
            let word = match argument.cardinality {
                ArgumentCardinality::Required => "",
                ArgumentCardinality::Optional => "optional",
                ArgumentCardinality::Repeated => "repeated",
            };
            let occurrences = match (word, argument.has_a_concrete_type()) {
                ("", _) => String::new(),
                (_, true) => format!("({})", argument.occurrences),
                (_, false) => String::new(),
            };
            let spelled = match &argument.ty {
                Some(ty) => ty.debug_string(),
                None => "ANY TYPE".to_string(),
            };
            let separator = if word.is_empty() { "" } else { " " };
            let named = match argument.name() {
                Some(name) => format!(" {name}"),
                None => String::new(),
            };
            format!("{word}{occurrences}{separator}{spelled}{named}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn tvf_argument_node(argument: &r::TvfArgument) -> Node {
    let node = Node::new("FunctionArgument");
    match argument {
        r::TvfArgument::Omitted => node,
        r::TvfArgument::Expr(expr) => node.child("expr", expr_node(expr)),
        r::TvfArgument::Relation(relation) => node.child("scan", scan_node(&relation.scan)).scalar(
            "argument_column_list",
            column_list_string(&relation.argument_column_list),
        ),
        r::TvfArgument::Model(model) => node.child(
            "model",
            Node::new("Model").scalar("model", model.name().to_string()),
        ),
        r::TvfArgument::Connection(connection) => node.child(
            "connection_list",
            connection_list_node(connection.name().to_string()),
        ),
        r::TvfArgument::Descriptor(descriptor) => {
            let inner = Node::new("Descriptor")
                .nonempty_columns("descriptor_column_list", &descriptor.descriptor_column_list);
            node.child(
                "descriptor_arg",
                inner.scalar(
                    "descriptor_column_name_list",
                    format!("[{}]", descriptor.descriptor_column_name_list.join(", ")),
                ),
            )
        }
    }
}

fn scalar_signature_type_string(ty: &r::ScalarFunctionSignatureType) -> String {
    match ty {
        r::ScalarFunctionSignatureType::Concrete(ty) => ty.debug_string(),
        r::ScalarFunctionSignatureType::AnyType => "ANY TYPE".to_owned(),
    }
}

fn scalar_signature_string(signature: &r::ScalarFunctionSignature) -> String {
    let arguments = signature
        .arguments
        .iter()
        .map(|argument| {
            let not_aggregate = if argument.is_not_aggregate {
                "{is_not_aggregate: true} "
            } else {
                ""
            };
            format!(
                "{} {not_aggregate}{}",
                scalar_signature_type_string(&argument.ty),
                argument.name
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "({arguments}) -> {}",
        scalar_signature_type_string(&signature.result)
    )
}

fn procedure_signature_string(signature: &r::ProcedureSignature) -> String {
    let arguments = signature
        .arguments
        .iter()
        .map(|argument| {
            let ty = match &argument.kind {
                r::ProcedureArgumentKind::Scalar(ty) => ty.debug_string(),
                r::ProcedureArgumentKind::AnyType => "ANY TYPE".to_owned(),
                r::ProcedureArgumentKind::AnyTable => "ANY TABLE".to_owned(),
                r::ProcedureArgumentKind::Relation(columns) => relation_schema_string(columns),
            };
            let mode = match argument.mode.label() {
                Some(mode) => format!("{{procedure_argument_mode: {mode}}} "),
                None => String::new(),
            };
            format!("{ty} {mode}{}", argument.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("({arguments}) -> <void>")
}

fn relation_schema_string(columns: &[Column]) -> String {
    format!(
        "TABLE<{}>",
        columns
            .iter()
            .map(|column| {
                let named = if column.name().is_empty() {
                    String::new()
                } else {
                    format!("{} ", column.name())
                };
                format!(
                    "{named}{}{}",
                    column.ty().debug_string(),
                    annotation_map_string(column.collation())
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    )
}

#[derive(Clone, Copy, PartialEq)]
enum SignatureSite {
    Catalog,
    Call,
}

pub fn catalog_signature_string(signature: &TableValuedFunctionSignature) -> String {
    tvf_signature_string(signature, SignatureSite::Catalog)
}

pub fn call_signature_string(signature: &TableValuedFunctionSignature) -> String {
    tvf_signature_string(signature, SignatureSite::Call)
}

fn resolved_tvf_signature_string(tvf: &r::TvfScan) -> String {
    let signature = &tvf.function_call_signature;
    if !matches!(tvf.tvf, r::TableValuedFunctionIdentity::Catalog(_)) {
        return call_signature_string(signature);
    }
    let arguments = signature
        .arguments
        .iter()
        .enumerate()
        .map(|(index, argument)| {
            let actual = tvf.argument_list.get(index);
            let mut declared = argument.clone();
            if matches!(declared.kind, TableValuedFunctionArgumentKind::AnyScalar)
                && let Some(r::TvfArgument::Expr(expr)) = actual
            {
                declared.kind = TableValuedFunctionArgumentKind::Scalar(expr.ty().clone());
            }
            let text = tvf_argument_type_string(&declared, SignatureSite::Call);
            if !argument.optional {
                return text;
            }
            let occurrence = if actual.is_some() {
                "(1)"
            } else if matches!(argument.kind, TableValuedFunctionArgumentKind::AnyScalar) {
                ""
            } else {
                "(0)"
            };
            format!("optional{occurrence} {text}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("({arguments}) -> {}", tvf_result_string(&signature.result))
}

fn tvf_signature_string(signature: &TableValuedFunctionSignature, site: SignatureSite) -> String {
    let arguments = signature
        .arguments
        .iter()
        .map(|argument| tvf_argument_type_string(argument, site))
        .collect::<Vec<_>>()
        .join(", ");
    format!("({arguments}) -> {}", tvf_result_string(&signature.result))
}

fn tvf_argument_type_string(
    argument: &bigquerysql::catalog::TableValuedFunctionArgument,
    site: SignatureSite,
) -> String {
    let text = match &argument.kind {
        TableValuedFunctionArgumentKind::Scalar(ty) => ty.debug_string(),
        TableValuedFunctionArgumentKind::AnyScalar => "ANY TYPE".to_owned(),
        TableValuedFunctionArgumentKind::AnyRelation => "ANY TABLE".to_owned(),
        TableValuedFunctionArgumentKind::RelationWithSchema { columns, .. } => {
            relation_schema_string(columns)
        }
        TableValuedFunctionArgumentKind::AnyModel => "ANY MODEL".to_owned(),
        TableValuedFunctionArgumentKind::AnyConnection => "ANY CONNECTION".to_owned(),
        TableValuedFunctionArgumentKind::AnyDescriptor { .. } => match site {
            SignatureSite::Catalog => "ANY DESCRIPTOR".to_owned(),
            SignatureSite::Call => "INT64".to_owned(),
        },
    };
    match &argument.name {
        Some(name) => format!("{text} {name}"),
        None => text,
    }
}

fn tvf_result_string(result: &TableValuedFunctionResult) -> String {
    match result {
        TableValuedFunctionResult::AnyRelation => "ANY TABLE".to_owned(),
        TableValuedFunctionResult::RelationWithSchema(columns) => relation_schema_string(columns),
    }
}

fn concrete_signature_string(tvf: &r::TvfScan) -> String {
    let signature = &tvf.signature;
    let arguments = signature
        .arguments
        .iter()
        .enumerate()
        .map(|(index, argument)| match argument {
            r::ConcreteTvfArgument::Omitted => {
                if tvf
                    .function_call_signature
                    .arguments
                    .get(index)
                    .is_some_and(|argument| argument.kind.is_relation())
                {
                    "TABLE<>".to_owned()
                } else {
                    "OMITTED".to_owned()
                }
            }
            r::ConcreteTvfArgument::Scalar { ty, literal_value } => {
                format!(
                    "{}{}",
                    scalar_argument_value_prefix(ty, literal_value.as_ref()),
                    ty.debug_string()
                )
            }
            r::ConcreteTvfArgument::Relation(columns) => relation_schema_string(columns),
            r::ConcreteTvfArgument::Model => "ANY MODEL".to_owned(),
            r::ConcreteTvfArgument::Connection => "ANY CONNECTION".to_owned(),
            r::ConcreteTvfArgument::Descriptor => "ANY DESCRIPTOR".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "({arguments}) -> {}",
        relation_schema_string(&signature.result_schema)
    )
}

fn scalar_argument_value_prefix(ty: &Type, literal_value: Option<&r::Value>) -> &'static str {
    match literal_value {
        None => "",
        Some(r::Value::Null) => "null ",
        Some(_) if type_is_simple(ty) => "literal ",
        Some(_) => "",
    }
}

fn type_is_simple(ty: &Type) -> bool {
    match ty {
        Type::Int32
        | Type::Int64
        | Type::Uint32
        | Type::Uint64
        | Type::Bool
        | Type::Float32
        | Type::Float64
        | Type::String
        | Type::Bytes
        | Type::Date
        | Type::Timestamp
        | Type::Time
        | Type::Datetime
        | Type::Geography
        | Type::Numeric
        | Type::BigNumeric
        | Type::Json
        | Type::Interval
        | Type::Uuid => true,
        Type::DatePart
        | Type::NormalizeMode
        | Type::Enum(_)
        | Type::Array(_)
        | Type::Struct(_)
        | Type::Proto(_)
        | Type::Range(_)
        | Type::GraphElement(_)
        | Type::GraphPath(_)
        | Type::Measure(_) => false,
    }
}

fn property_declaration_string(
    declaration: &bigquerysql::catalog::InstalledGraphPropertyDeclaration,
) -> String {
    format!(
        "{}({})",
        declaration.name(),
        declaration.ty().debug_string()
    )
}

fn scalar_function_arguments(
    function: &bigquerysql::resolved::Function,
    args: &[r::Expr],
) -> Vec<Node> {
    let collate = matches!(
        function,
        bigquerysql::resolved::Function::Builtin(bigquerysql::resolved::BuiltinFunction::Collate)
    );
    args.iter()
        .enumerate()
        .map(|(index, arg)| {
            let node = expr_node(arg);
            if collate && index == 1 && matches!(arg, r::Expr::Literal { .. }) {
                node.flag("preserve_in_literal_remover", true)
            } else {
                node
            }
        })
        .collect()
}

fn qualified_function_name(function: &bigquerysql::resolved::Function) -> String {
    match function {
        bigquerysql::resolved::Function::Builtin(_) => format!("GoogleSQL:{function}"),
        bigquerysql::resolved::Function::UserDefined(catalogued) => {
            let sample = catalogued
                .as_any()
                .downcast_ref::<crate::reference::catalog::SampleFunction>()
                .unwrap_or_else(|| {
                    panic!(
                        "no upstream function group is recorded for catalog function `{}`",
                        catalogued.name_path().join("."),
                    )
                });
            format!("{}:{function}", sample.group())
        }
    }
}

fn error_mode_prefix(mode: r::ErrorMode) -> &'static str {
    match mode {
        r::ErrorMode::SafeErrorMode => "{SAFE_ERROR_MODE} ",
        r::ErrorMode::DefaultErrorMode => "",
    }
}

fn time_string(nanos_of_day: u64) -> String {
    let (secs, nanos) = (nanos_of_day / 1_000_000_000, nanos_of_day % 1_000_000_000);
    let mut out = format!(
        "{:02}:{:02}:{:02}.{:09}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60,
        nanos
    );
    while out.ends_with("000") {
        out.truncate(out.len() - 3);
    }
    match out.strip_suffix('.') {
        Some(trimmed) => trimmed.to_string(),
        None => out,
    }
}

pub fn value_string(value: &r::Value, ty: &Type) -> String {
    match value {
        r::Value::Int64(n) => n.to_string(),
        r::Value::Float64(f) => double::render(*f),
        r::Value::Decimal(image) => image.clone(),
        r::Value::Bool(b) => b.to_string(),
        r::Value::String(s) => to_string_literal(s),
        r::Value::Bytes(b) => to_bytes_literal(b),
        r::Value::Null => "NULL".to_string(),
        r::Value::Date(days) => temporal::render_date(*days),
        r::Value::Timestamp(picos) => temporal::render_timestamp(*picos, 0),
        r::Value::Time(nanos) => time_string(*nanos),
        r::Value::Datetime { days, nanos } => {
            format!("{} {}", temporal::render_date(*days), time_string(*nanos))
        }
        r::Value::Json(image) => image.clone(),
        r::Value::Interval {
            months,
            days,
            nanos,
        } => interval::render(*months, *days, *nanos),
        r::Value::Range(range) => range.sql_text(0, 0),
        r::Value::Geography(value) => value.clone().to_text(),
        r::Value::DatePart(part) => part.name().to_string(),
        r::Value::NormalizeMode(mode) => mode.to_sql().to_string(),
        r::Value::Enum(number) => match ty {
            Type::Enum(enum_type) => enum_type
                .find_name(*number)
                .map_or_else(|| number.to_string(), str::to_string),
            _ => number.to_string(),
        },
        r::Value::Array(elements) => {
            let element_ty = match ty {
                Type::Array(inner) => inner.as_ref(),
                other => other,
            };
            format!(
                "[{}]",
                elements
                    .iter()
                    .map(|e| value_string(e, element_ty))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        r::Value::Struct(values) => {
            let fields: &[StructField] = match ty {
                Type::Struct(fields) => fields,
                _ => &[],
            };
            format!(
                "{{{}}}",
                values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let field = fields.get(i);
                        let field_ty = field.map_or(ty, |f| &f.ty);
                        match field.and_then(|f| f.name.as_deref()) {
                            Some(name) => format!("{name}:{}", value_string(v, field_ty)),
                            None => value_string(v, field_ty),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }
}
