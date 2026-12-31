//! Renders a resolved tree as upstream's `ResolvedNode::DebugString` does.
//!
//! `fields!` lists what a node prints, in upstream's order.

use std::fmt::Write;
use std::sync::Arc;

use bigquerysql::ast::{self, AlterObject, SchemaObjectKind};
use bigquerysql::encoding::literal::{to_bytes_literal, to_identifier_literal, to_string_literal};
use bigquerysql::encoding::{double, temporal};
use bigquerysql::resolved::{self as r, ArgumentCardinality, Function};
use bigquerysql::types::{Collation, CollationName, StructField, TypeParameters};
use bigquerysql::{Column, Error, ErrorKind, Span, Type, catalog as c};

pub fn upstream_debug_string(stmt: &r::Statement) -> String {
    printed(&stmt.node())
}

pub fn upstream_expression_debug_string(expression: &r::Expr) -> String {
    printed(&expression.node())
}

/// `error` as GoogleSQL's tools print it.
pub fn upstream_error(error: &Error) -> String {
    let unsupported = match error.kind() {
        ErrorKind::Unsupported => "unsupported: ",
        _ => "",
    };
    let position = error.position();
    let position = position.map_or_else(String::new, |position| format!(" [at {position}]"));
    format!("ERROR: {unsupported}{}{position}", error.message())
}

/// The fields that bigquerysql's tree lacks: no rule of BigQuery and no engine needs them.
const OMITTED_FIELDS: &[&str] = &[
    "column_access_list",
    "column_propagation_mode",
    "field_expr_is_positional",
    "float_literal_id",
    "has_using",
    "is_ordered",
    "preserve_in_literal_remover",
];

/// GoogleSQL's `tree` without its [`OMITTED_FIELDS`].
pub(crate) fn without_omitted_fields(tree: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut lines = tree.lines().peekable();
    while let Some(line) = lines.next() {
        let (indent, field) = line.split_once("+-").unwrap_or(("", line));
        let (name, _) = field.split_once('=').unwrap_or_default();
        if !OMITTED_FIELDS.contains(&name) {
            let mut line = line.to_owned();
            for name in OMITTED_FIELDS {
                while let Some(start) = line.find(&format!(", {name}=")) {
                    let end = line[start + 2..].find([',', ')']).expect("the field ends");
                    line.replace_range(start..start + 2 + end, "");
                }
            }
            kept.push(line);
            continue;
        }
        let sibling = format!("{indent}+-");
        if !lines.peek().is_some_and(|next| next.starts_with(&sibling)) {
            // The field before is the last one now.
            let nested = format!("{indent}| ");
            let nested = kept
                .iter_mut()
                .rev()
                .take_while(|line| line.starts_with(&nested));
            nested.for_each(|line| line.replace_range(indent.len()..=indent.len(), " "));
        }
    }
    kept.join("\n")
}

struct Node {
    name: String,
    fields: Vec<(&'static str, Content)>,
}

/// What a field prints. A field without nodes prints nothing, not even its name.
enum Content {
    Text(String),
    Nodes(Vec<Node>),
}

/// A resolved type that is a node of its own.
trait Tree {
    fn node(&self) -> Node;
}

/// A value that a field of a node can hold.
trait Value: Sized {
    fn content(self) -> Content;

    /// Whether upstream leaves out the field if it prints it only when set.
    fn is_default(&self) -> bool {
        false
    }
}

impl Node {
    fn new(name: impl Into<String>) -> Node {
        Node {
            name: name.into(),
            fields: Vec::new(),
        }
    }

    fn field(mut self, name: &'static str, value: impl Value) -> Node {
        let content = value.content();
        if !matches!(&content, Content::Nodes(nodes) if nodes.is_empty()) {
            self.fields.push((name, content));
        }
        self
    }

    fn field_if_set(self, name: &'static str, value: impl Value) -> Node {
        if value.is_default() {
            return self;
        }
        self.field(name, value)
    }

    fn has_child(&self) -> bool {
        self.fields
            .iter()
            .any(|(_, content)| matches!(content, Content::Nodes(_)))
    }
}

/// Adds fields to a node: `name` for the field of that name of `$of`, or for the variable of that
/// name, and `name = value` for any other. `name?` is a field that upstream prints only when set.
macro_rules! fields {
    (@add $node:expr, $of:tt) => { $node };
    (@add $node:expr, $of:tt $name:ident? = $value:expr $(, $($rest:tt)*)?) => {
        fields!(@add $node.field_if_set(stringify!($name), $value), $of $($($rest)*)?)
    };
    (@add $node:expr, $of:tt $name:ident = $value:expr $(, $($rest:tt)*)?) => {
        fields!(@add $node.field(stringify!($name), $value), $of $($($rest)*)?)
    };
    (@add $node:expr, $of:tt $name:ident? $(, $($rest:tt)*)?) => {
        fields!(@add $node, $of $name? = fields!(@value $of $name) $(, $($rest)*)?)
    };
    (@add $node:expr, $of:tt $name:ident $(, $($rest:tt)*)?) => {
        fields!(@add $node, $of $name = fields!(@value $of $name) $(, $($rest)*)?)
    };
    (@value [] $name:ident) => { $name };
    (@value [$of:tt] $name:ident) => { &$of.$name };
    ($node:expr $(, $of:tt)?; $($fields:tt)*) => {
        fields!(@add $node, [$($of)?] $($fields)*)
    };
}

/// A new node with the given `fields!`.
macro_rules! node {
    ($name:expr $(, $of:tt)?; $($fields:tt)*) => {
        fields!(Node::new($name) $(, $of)?; $($fields)*)
    };
}

fn printed(node: &Node) -> String {
    let mut out = String::new();
    write_node(node, "", "", &mut out);
    out
}

fn write_node(node: &Node, prefix1: &str, prefix2: &str, out: &mut String) {
    out.push_str(prefix2);
    out.push_str(&node.name);
    if node.fields.is_empty() {
        out.push('\n');
        return;
    }
    if !node.has_child() {
        let fields = joined(", ", &node.fields, |(name, content)| match content {
            Content::Text(text) if name.is_empty() => text.clone(),
            Content::Text(text) => format!("{name}={text}"),
            Content::Nodes(_) => unreachable!("the node has no child"),
        });
        let _ = writeln!(out, "({fields})");
        return;
    }

    out.push('\n');
    for (i, (name, content)) in node.fields.iter().enumerate() {
        let is_last_field = i + 1 == node.fields.len();
        let nodes = match content {
            Content::Text(text) => {
                let equals = if name.is_empty() { "" } else { "=" };
                let _ = writeln!(out, "{prefix1}+-{name}{equals}{text}");
                continue;
            }
            Content::Nodes(nodes) => nodes,
        };
        let name_indent = match (name.is_empty(), is_last_field) {
            (true, _) => "",
            (false, true) => "  ",
            (false, false) => "| ",
        };
        if !name.is_empty() {
            let _ = writeln!(out, "{prefix1}+-{name}=");
        }
        for (j, child) in nodes.iter().enumerate() {
            let more_follow = j + 1 < nodes.len() || (name.is_empty() && !is_last_field);
            let value_indent = if more_follow { "| " } else { "  " };
            write_node(
                child,
                &format!("{prefix1}{name_indent}{value_indent}"),
                &format!("{prefix1}{name_indent}+-"),
                out,
            );
        }
    }
}

fn joined<T>(
    separator: &str,
    items: impl IntoIterator<Item = T>,
    text: impl FnMut(T) -> String,
) -> String {
    items
        .into_iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(separator)
}

/// Text that a field prints as it is.
struct Text(String);

impl Value for Text {
    fn content(self) -> Content {
        Content::Text(self.0)
    }
}

fn text(value: &(impl ToString + ?Sized)) -> Text {
    Text(value.to_string())
}

/// The names in brackets, unquoted.
fn names(names: &[String]) -> Text {
    Text(format!("[{}]", names.join(", ")))
}

fn argument_names<'a>(arguments: impl Iterator<Item = &'a str>) -> Option<Text> {
    let arguments: Vec<String> = arguments.map(str::to_owned).collect();
    (!arguments.is_empty()).then(|| names(&arguments))
}

impl Value for Node {
    fn content(self) -> Content {
        Content::Nodes(vec![self])
    }
}

impl Value for Vec<Node> {
    fn content(self) -> Content {
        Content::Nodes(self)
    }
}

impl<T: Value> Value for Option<T> {
    fn content(self) -> Content {
        self.map_or(Content::Nodes(Vec::new()), T::content)
    }
}

impl<'a, T> Value for &'a Option<T>
where
    &'a T: Value,
{
    fn content(self) -> Content {
        self.as_ref().content()
    }
}

impl<T: Tree> Tree for Box<T> {
    fn node(&self) -> Node {
        (**self).node()
    }
}

impl<T: Tree> Value for &T {
    fn content(self) -> Content {
        self.node().content()
    }
}

impl<T: Tree> Value for &[T] {
    fn content(self) -> Content {
        Content::Nodes(self.iter().map(T::node).collect())
    }
}

impl<T: Tree> Value for &Vec<T> {
    fn content(self) -> Content {
        self.as_slice().content()
    }
}

/// Implements [`Value`] for types that print text, with the values that count as not set.
macro_rules! text_values {
    ($($ty:ty: |$value:ident| $text:expr $(, unset if $unset:expr)?;)*) => {$(
        impl Value for &$ty {
            fn content(self) -> Content {
                let $value = self;
                Content::Text($text.into())
            }

            $(fn is_default(&self) -> bool {
                let $value = *self;
                $unset
            })?
        }
    )*};
}

text_values! {
    bool: |set| if *set { "TRUE" } else { "FALSE" }, unset if !set;
    usize: |number| number.to_string();
    i64: |number| number.to_string();
    str: |string| to_string_literal(string), unset if string.is_empty();
    String: |string| to_string_literal(string), unset if string.is_empty();
    Arc<str>: |string| to_string_literal(string), unset if string.is_empty();
    Vec<String>: |path| joined(".", path, |name| to_identifier_literal(name)), unset if path.is_empty();
    Vec<usize>: |numbers| format!("[{}]", joined(", ", numbers, usize::to_string)),
        unset if numbers.is_empty();
    Span: |span| format!("{}-{}", span.start, span.end);
    Type: |ty| ty.debug_string();
    Collation: |collation| collation_debug_string(collation), unset if !collation.is_specified();
    r::ResolvedColumn: |column| column_full(column);
    [r::ResolvedColumn]: |columns| column_list_string(columns), unset if columns.is_empty();
    Vec<r::ResolvedColumn>: |columns| column_list_string(columns), unset if columns.is_empty();

    r::CreateMode: |mode| mode.label(), unset if *mode == r::CreateMode::CreateDefault;
    r::JoinType: |ty| ty.label(), unset if *ty == r::JoinType::Inner;
    r::ArgumentKind: |kind| kind.label(), unset if *kind == r::ArgumentKind::Scalar;
    ast::GeneratedMode: |mode| mode.label(), unset if *mode == ast::GeneratedMode::Always;
    ast::StoredMode: |mode| mode.label().unwrap_or_default(), unset if *mode == ast::StoredMode::NonStored;
    r::IndexType: |ty| format!("INDEX_{}", ty.label());
    r::NodeSource: |source| to_string_literal(source.label());

    ast::DeterminismLevel:
        |level| format!("DETERMINISM_{}", enum_name(level.label()).unwrap_or_default()),
        unset if level.label().is_none();
    r::AfterMatchSkipMode: |mode| match mode {
        r::AfterMatchSkipMode::EndOfMatch => "END_OF_MATCH",
        r::AfterMatchSkipMode::NextRow => "NEXT_ROW",
    };
    ast::RowPatternAnchor: |anchor| match anchor {
        ast::RowPatternAnchor::Start => "START",
        ast::RowPatternAnchor::End => "END",
    };
    ast::RowPatternOp: |op| match op {
        ast::RowPatternOp::Concat => "CONCAT",
        ast::RowPatternOp::Alternate => "ALTERNATE",
    };
}

/// GoogleSQL's name of the enum value whose SQL is `label`. No label is a value that is not set.
fn enum_name(label: impl Into<Option<&'static str>>) -> Option<String> {
    Some(label.into()?.replace(' ', "_"))
}

macro_rules! enum_values {
    ($($ty:ty,)*) => {
        text_values! {$(
            $ty: |value| enum_name(value.label()).unwrap_or_default(),
                unset if enum_name(value.label()).is_none();
        )*}
    };
}

enum_values! {
    ast::DropMode, ast::EdgeOrientation, ast::ForeignKeyAction, ast::ForeignKeyMatch,
    ast::GraphLabelOp, ast::GraphPathModeKind, ast::HavingModifierKind, ast::LoadInsertionMode,
    ast::MergeMatchType, ast::SampleUnit, ast::SqlSecurity, r::GraphPathSearchPrefix,
    r::NullOrderMode, r::RecursiveSetOperationType,
    r::SetOperationColumnMatchMode, r::SetOperationType, r::SubqueryType,
}

impl Value for &TypeParameters {
    fn content(self) -> Content {
        self.debug_string().map(Text).content()
    }
}

impl Value for &CollationName {
    fn content(self) -> Content {
        let name = match self {
            CollationName::Unspecified => return Content::Nodes(Vec::new()),
            CollationName::Empty => "",
            CollationName::UndCi => "und:ci",
            CollationName::Other(name) => name,
        };
        node!("Literal"; type = text("STRING"), value = name).content()
    }
}

/// The only action of an `ALTER TABLE` that GoogleSQL holds in a statement of its own.
fn set_options_of_a_table(alter: &r::AlterObjectStmt) -> Option<&Vec<r::ResolvedOption>> {
    match (alter.object, &alter.alter_action_list[..]) {
        (AlterObject::Table, [r::AlterAction::SetOptions { option_list }]) => Some(option_list),
        _ => None,
    }
}

/// GoogleSQL's name for the node of `statement`, which has more statements to drop and alter
/// objects.
fn statement_name(statement: &r::Statement) -> &'static str {
    match statement {
        r::Statement::CreateTable(create) if create.query().is_some() => "CreateTableAsSelectStmt",
        r::Statement::DropEntity(_) => "DropStmt",
        r::Statement::Drop(drop) => match drop.object_kind {
            SchemaObjectKind::Function => "DropFunctionStmt",
            SchemaObjectKind::TableFunction => "DropTableFunctionStmt",
            SchemaObjectKind::MaterializedView => "DropMaterializedViewStmt",
            SchemaObjectKind::SnapshotTable => "DropSnapshotTableStmt",
            _ => "DropStmt",
        },
        r::Statement::AlterObject(alter) => match alter.object {
            _ if set_options_of_a_table(alter).is_some() => "AlterTableSetOptionsStmt",
            AlterObject::Table => "AlterTableStmt",
            AlterObject::View => "AlterViewStmt",
            AlterObject::MaterializedView => "AlterMaterializedViewStmt",
            AlterObject::Schema => "AlterSchemaStmt",
            AlterObject::ExternalSchema => "AlterExternalSchemaStmt",
            AlterObject::Connection => "AlterConnectionStmt",
            AlterObject::Model => "AlterModelStmt",
        },
        r::Statement::Transaction(transaction) => match transaction.command {
            r::TransactionCommand::Begin => "BeginStmt",
            r::TransactionCommand::Commit => "CommitStmt",
            r::TransactionCommand::Rollback => "RollbackStmt",
        },
        _ => statement.node_name(),
    }
}

impl Tree for r::Statement {
    fn node(&self) -> Node {
        let name = statement_name(self);
        let node = Node::new(name);
        match self {
            r::Statement::Call(s) => {
                let arguments = s.argument_list.iter().map(|argument| argument.expr.node());
                fields!(node; argument_list = arguments.collect::<Vec<_>>())
            }
            r::Statement::Query(s) => query_fields(node, s),
            r::Statement::Insert(s) => fields!(
                node, s;
                table_scan,
                insert_column_list?,
                query = scan(s.query()),
                query_output_column_list? = &s.query().map_or_default(assigned_columns),
                row_list = match &s.source {
                    r::InsertSource::Query(_) => &[][..],
                    r::InsertSource::Rows(rows) => rows,
                },
            ),
            r::Statement::Delete(s) => fields!(node, s; table_scan, where_expr),
            r::Statement::Truncate(s) => fields!(node, s; table_scan),
            r::Statement::Update(s) => fields!(
                node, s;
                table_scan, where_expr, update_item_list, from_scan,
            ),
            r::Statement::Merge(s) => fields!(
                node, s;
                table_scan, from_scan, merge_expr, when_clause_list,
            ),
            r::Statement::CreateTable(s) => {
                let node = create_table_base(node, &s.base);
                let node = match &s.source {
                    Some(r::CreateTableSource::Clone(table)) => fields!(node; clone_from = table),
                    Some(r::CreateTableSource::Copy(table)) => fields!(node; copy_from = table),
                    _ => node,
                };
                let query = s.query();
                fields!(
                    node, s;
                    partition_by_list, cluster_by_list,
                    output_column_list = output_columns(query),
                    query = scan(query),
                )
            }
            r::Statement::CreateExternalTable(s) => {
                fields!(create_table_base(node, &s.base), s; with_partition_columns)
            }
            r::Statement::CreateModel(s) => fields!(
                create_header(node, &s.name_path, s.is_temp, s.create_mode), s;
                option_list,
                output_column_list = output_columns(s.query.as_ref()),
                query = scan(s.query.as_ref()),
                aliased_query_list,
                input_column_definition_list,
                output_column_definition_list,
                is_remote?,
                connection_list = s.connection.as_deref().map(connection_list),
            ),
            r::Statement::CreateView(s) => create_view_base(node, &s.base, Some(&s.body)),
            r::Statement::CreateMaterializedView(s) => fields!(
                create_view_base(node, &s.base, s.body()), s;
                partition_by_list, cluster_by_list,
                replica_source = match &s.source {
                    r::MaterializedViewSource::Query(_) => None,
                    r::MaterializedViewSource::ReplicaOf(source) => Some(source),
                },
            ),
            r::Statement::CreateFunction(s) => {
                let arguments = s.signature.arguments.iter();
                let result = s.signature.result.clone();
                let result = result.unwrap_or_else(|| Type::Struct(Vec::new().into()));
                fields!(
                    create_header(node, &s.name_path, s.is_temp, s.create_mode), s;
                    has_explicit_return_type?,
                    return_type = &result,
                    argument_name_list = argument_names(arguments.map(|a| &*a.name)),
                    signature = Text(scalar_signature_string(&s.signature)),
                    is_aggregate?,
                    language?,
                    code?,
                    aggregate_expression_list,
                    function_expression,
                    option_list,
                    sql_security?,
                    determinism_level?,
                    connection = s.connection.as_deref().map(connection_list),
                )
            }
            r::Statement::CreatePropertyGraph(s) => fields!(
                create_header(node, &s.name_path, s.is_temp, s.create_mode), s;
                node_table_list,
                edge_table_list,
                label_list,
                property_declaration_list,
                option_list,
                connection_list = s.connection.as_deref().map(connection_list),
            ),
            r::Statement::CreateTableFunction(s) => fields!(
                create_header(node, &s.name_path, false, s.create_mode), s;
                argument_name_list =
                    argument_names(s.signature.arguments.iter().filter_map(|a| a.name.as_deref())),
                signature = Text(tvf_signature_string(&s.signature)),
                has_explicit_return_schema?,
                option_list,
                language?,
                code?,
                query = scan(s.query.as_ref()),
                output_column_list = output_columns(s.query.as_ref()),
                is_value_table? = &matches!(s.signature.result.as_deref(), Some([c]) if c.name.is_empty()),
                sql_security?,
            ),
            r::Statement::CreateProcedure(s) => {
                let arguments = s.arguments.iter().map(|a| a.name.clone());
                let node = fields!(
                    create_header(node, &s.name_path, false, s.create_mode), s;
                    argument_name_list = Text(identifier_list(&arguments.collect::<Vec<_>>())),
                    signature = Text(procedure_signature_string(&s.arguments)),
                    option_list,
                );
                match &s.definition {
                    r::ProcedureDefinition::Sql(body) => node.field("procedure_body", body),
                    r::ProcedureDefinition::Spark(program) => fields!(
                        node, program;
                        connection_list = connection_list(&program.connection),
                        language,
                        code?,
                        external_security?,
                    ),
                }
            }
            r::Statement::CreateSnapshotTable(s) => {
                fields!(create_header(node, &s.name_path, false, s.create_mode), s; clone_from, option_list)
            }
            r::Statement::CreateSchema(s) => fields!(
                create_header(node, &s.name_path, false, s.create_mode), s;
                option_list, collation_name,
            ),
            r::Statement::CreateRowAccessPolicy(s) => fields!(
                node, s;
                create_mode?,
                name?,
                target_name_path,
                grantee_expr_list,
                table_scan,
                predicate,
                predicate_str,
            ),
            r::Statement::Grant(s) | r::Statement::Revoke(s) => {
                fields!(node, s; privilege_list, object_type_list, name_path, grantee_expr_list)
            }
            r::Statement::DropRowAccessPolicy(s) => {
                fields!(
                    node, s;
                    is_drop_all? = &s.name.is_none(),
                    is_if_exists?,
                    name?,
                    target_name_path,
                )
            }
            r::Statement::Drop(s) if s.object_kind == SchemaObjectKind::Function => {
                let argument =
                    |ty: &Type| Node::new(format!("ArgumentDef(type={})", ty.debug_string()));
                let arguments = |types: &Vec<Type>| {
                    let arguments: Vec<_> = types.iter().map(argument).collect();
                    node!("ArgumentList"; arg_list = arguments)
                };
                let signature = |types: &Vec<Type>| {
                    let types = joined(", ", types, Type::debug_string);
                    Node::new(format!(
                        "FunctionSignatureHolder(signature=({types}) -> <void>)"
                    ))
                };
                fields!(
                    node, s;
                    is_if_exists,
                    name_path,
                    arguments = s.argument_types.as_ref().map(arguments),
                    signature = s.argument_types.as_ref().map(signature),
                )
            }
            r::Statement::Drop(s) if name != "DropStmt" => {
                fields!(node, s; is_if_exists, name_path)
            }
            r::Statement::Drop(s) => {
                let object_type = &s.object_kind.name().to_owned();
                fields!(node, s; object_type = object_type, is_if_exists, name_path, drop_mode?)
            }
            r::Statement::DropEntity(s) => {
                fields!(node, s; object_type = &s.entity_type, is_if_exists, name_path)
            }
            r::Statement::AlterObject(s) => match set_options_of_a_table(s) {
                Some(options) => {
                    fields!(node, s; name_path, option_list = options, is_if_exists?)
                }
                None => fields!(node, s; name_path, alter_action_list, is_if_exists?, table_scan),
            },
            r::Statement::CreateEntity(s) => fields!(
                entity_body(
                    fields!(create_header(node, &s.name_path, false, s.create_mode), s; entity_type),
                    s.body.as_ref(),
                ), s;
                option_list,
                condition?,
            ),
            r::Statement::AlterEntity(s) => {
                fields!(node, s; name_path?, alter_action_list, entity_type, is_if_exists?)
            }
            r::Statement::CreateIndex(s) => fields!(
                create_header(node, &s.name_path, false, s.create_mode), s;
                table_name_path,
                table_scan,
                is_unique = &false,
                is_search? = &(s.index_type == r::IndexType::Search),
                is_vector? = &(s.index_type == r::IndexType::Vector),
                is_ai? = &(s.index_type == r::IndexType::Ai),
                index_all_columns?,
                index_auto_columns?,
                index_item_list,
                storing_expression_list,
                connection = s.connection.as_deref().map(connection_list),
                option_list,
            ),
            r::Statement::AlterIndex(s) => fields!(
                node, s;
                name_path, alter_action_list, is_if_exists?, table_name_path, index_type, table_scan,
            ),
            r::Statement::DropIndex(s) => {
                fields!(node, s; is_if_exists, name, table_name_path, index_type)
            }
            r::Statement::ExportData(s) => {
                let node = fields!(node, s; option_list);
                query_fields(node, &s.query)
            }
            r::Statement::ExportModel(s) => fields!(node, s; model_name_path, option_list),
            r::Statement::LoadData(s) => fields!(
                create_table_base(fields!(node, s; insertion_mode), &s.base), s;
                partition_filter = &s.partitions, partition_by_list, cluster_by_list,
                with_partition_columns, from_files_option_list,
            ),
            r::Statement::CreateConnection(s) => {
                fields!(create_header(node, &s.name_path, false, s.create_mode), s; option_list)
            }
            r::Statement::CreateExternalSchema(s) => fields!(
                create_header(node, &s.name_path, s.is_temp, s.create_mode), s;
                option_list, connection_list = s.connection.as_deref().map(connection_list),
            ),
            r::Statement::Undrop(s) => fields!(
                node, s;
                schema_object_kind = text("SCHEMA"),
                name_path,
                is_if_not_exists?,
                for_system_time_expr,
                option_list,
            ),
            r::Statement::Assert(s) => fields!(node, s; expression, description?),
            r::Statement::Transaction(_) => node,
        }
    }
}

fn create_header(node: Node, name_path: &Vec<String>, is_temp: bool, mode: r::CreateMode) -> Node {
    let create_scope = is_temp.then(|| text("CREATE_TEMP"));
    fields!(node; name_path, create_scope, create_mode? = &mode)
}

fn entity_body(node: Node, body: Option<&r::Value>) -> Node {
    match body {
        Some(r::Value::Json(json)) => fields!(node; entity_body_json = json),
        Some(r::Value::String(string)) => fields!(node; entity_body_text = string),
        _ => node,
    }
}

fn query_fields(node: Node, query: &r::QueryStmt) -> Node {
    fields!(node, query; output_column_list = &query.output_columns, is_value_table?, query)
}

/// The columns of a query whose names are those of the columns that they are assigned to.
fn assigned_columns(query: &r::QueryStmt) -> Vec<r::ResolvedColumn> {
    query
        .output_columns
        .iter()
        .map(|output| output.column.clone())
        .collect()
}

fn output_columns(query: Option<&r::QueryStmt>) -> Option<&Vec<r::OutputColumn>> {
    query.map(|query| &query.output_columns)
}

fn scan(query: Option<&r::QueryStmt>) -> Option<&r::Scan> {
    query.map(|query| &query.query)
}

fn create_view_base(node: Node, base: &r::CreateViewBase, body: Option<&r::ViewBody>) -> Node {
    let query = body.map(|body| &body.query);
    fields!(
        create_header(node, &base.name_path, base.is_temp, base.create_mode), base;
        option_list,
        output_column_list = output_columns(query),
        has_explicit_columns?,
        query = scan(query),
        sql = body.map(|body| &body.sql),
        sql_security?,
        is_value_table? = &query.is_some_and(|query| query.is_value_table),
        column_definition_list = body.map_or_default(|body| &body.column_definition_list[..]),
    )
}

fn create_table_base(node: Node, base: &r::CreateTableBase) -> Node {
    fields!(
        create_header(node, &base.name_path, base.is_temp, base.create_mode), base;
        option_list,
        column_definition_list,
        pseudo_column_list?,
        primary_key,
        foreign_key_list,
        like_table = base.like_table.as_ref().map(|like| text(&like.table.name)),
        collation_name,
        connection_list = base.connection.as_deref().map(connection_list),
    )
}

/// Implements [`Tree`] for structs by the name and the `fields!` of their node.
macro_rules! trees {
    ($($ty:ident($name:literal) |$of:ident| { $($fields:tt)* })*) => {$(
        impl Tree for r::$ty {
            fn node(&self) -> Node {
                let $of = self;
                node!($name, $of; $($fields)*)
            }
        }
    )*};
}

trees! {
    IndexItem("IndexItem") |item| { column_ref, descending = &false }
    CreateModelAliasedQuery("CreateModelAliasedQuery") |aliased| {
        alias, query = &aliased.query.query, output_column_list = &aliased.query.output_columns
    }
    WithPartitionColumns("WithPartitionColumns") |with| { column_definition_list }
    LoadedPartitions("AuxLoadDataPartitionFilter") |partitions| { filter, is_overwrite? }
    ColumnDefinition("ColumnDefinition") |definition| {
        name, type = &definition.ty, annotations, column, default_value,
        generated_column_info = definition.identity.as_ref().map(identity_node),
        generated_column_info = &definition.generated,
    }
    GeneratedColumn("GeneratedColumnInfo") |generated| {
        expression, stored_mode?, generated_mode?
    }
    ColumnDefaultValue("ColumnDefaultValue") |default| {
        expression = &default.checked_expression, sql
    }
    ColumnAnnotations("ColumnAnnotations") |annotations| {
        collation_name, not_null?, option_list, child_list, type_parameters
    }
    PrimaryKey("PrimaryKey") |key| {
        column_offset_list,
        unenforced = &true,
        column_name_list = (!key.column_name_list.is_empty())
            .then(|| Text(identifier_list(&key.column_name_list))),
    }
    ForeignKey("ForeignKey") |key| {
        constraint_name,
        referencing_column_offset_list,
        referenced_table = text(&key.referenced_table.name),
        referenced_column_offset_list,
        match_mode = &ast::ForeignKeyMatch::Simple,
        update_action = &ast::ForeignKeyAction::NoAction,
        delete_action = &ast::ForeignKeyAction::NoAction,
        enforced = &false,
        referencing_column_list?,
    }
    Privilege("Privilege") |privilege| {
        action_type,
        unit_list = (privilege.column_list.iter())
            .map(|column| node!("ObjectUnit"; name_path = &vec![column.clone()]))
            .collect::<Vec<_>>(),
    }
    GraphElementTable("GraphElementTable") |table| {
        alias,
        input_scan,
        key_list = column_refs(&table.key_list),
        source_node_reference,
        dest_node_reference,
        label_name_list =
            (!table.label_name_list.is_empty()).then(|| names(&table.label_name_list)),
        property_definition_list,
    }
    GraphPropertyDefinition("GraphPropertyDefinition") |definition| {
        expr,
        sql,
        property_declaration_name,
        options_list = &definition.option_list,
        is_measure?,
    }
    GraphElementLabel("GraphElementLabel") |label| {
        name,
        property_declaration_name_list = (!label.property_declaration_name_list.is_empty())
            .then(|| names(&label.property_declaration_name_list)),
        options_list = &label.option_list,
    }
    GraphPropertyDeclaration("GraphPropertyDeclaration") |declaration| {
        name, type = &declaration.ty
    }
    GraphNodeTableReference("GraphNodeTableReference") |reference| {
        node_table_identifier,
        edge_table_column_list = column_refs(&reference.edge_table_column_list),
        node_table_column_list = column_refs(&reference.node_table_column_list),
    }
    InsertRow("InsertRow") |row| { value_list }
    UpdateItem("UpdateItem") |item| { target, set_value }
    PivotColumn("PivotColumn") |column| { column, pivot_expr_index, pivot_value_index }
    UnpivotArg("UnpivotArg") |argument| { column_list }
    MatchRecognizeVariableDefinition("MatchRecognizeVariableDefinition") |definition| {
        name, predicate
    }
    MeasureGroup("MeasureGroup") |group| {
        pattern_variable_ref = group.pattern_variable_ref.as_ref().map(pattern_variable_ref),
        aggregate_list,
    }
    SetOperationItem("SetOperationItem") |item| { scan, output_column_list }
    WithEntry("WithEntry") |entry| { with_query_name = &entry.name, with_subquery = &entry.subquery }
    GraphPathPatternQuantifier("GraphPathPatternQuantifier") |quantifier| {
        lower_bound, upper_bound
    }
    GraphMakeArrayVariable("GraphMakeArrayVariable") |variable| { element, array }
    AnalyticFunctionGroup("AnalyticFunctionGroup") |group| {
        partition_by, order_by, analytic_function_list
    }
    WindowPartitioning("WindowPartitioning") |partitioning| {
        partition_by_list, hint_list, collation_list = key_collation_list(
            partitioning.partition_by_list.iter().map(|key| &key.column)
        )
    }
    WindowOrdering("WindowOrdering") |ordering| { order_by_item_list, hint_list }
    OrderByItem("OrderByItem") |item| { column_ref, is_descending?, null_order?, collation? }
    GroupingSetMultiColumn("GroupingSetMultiColumn") |columns| { column_list }
    AggregateHavingModifier("AggregateHavingModifier") |modifier| {
        kind, having_expr = &modifier.expr
    }
}

impl Tree for r::MergeWhen {
    fn node(&self) -> Node {
        let node = node!("MergeWhen", self; match_type, match_expr);
        match &self.action {
            r::MergeAction::Insert { column_list, row } => fields!(
                node; action_type = text("INSERT"), insert_column_list? = column_list, insert_row = row
            ),
            r::MergeAction::Update(items) => {
                fields!(node; action_type = text("UPDATE"), update_item_list = items)
            }
            r::MergeAction::Delete => fields!(node; action_type = text("DELETE")),
        }
    }
}

impl Tree for r::AlterAction {
    fn node(&self) -> Node {
        use r::{AlterAction as A, ColumnChange as C};
        match self {
            A::SetOptions { option_list } => node!("SetOptionsAction"; option_list),
            A::AddConstraint(a) => {
                let constraint = match &a.constraint {
                    r::Constraint::PrimaryKey(key) => key.node(),
                    r::Constraint::ForeignKey(key) => key.node(),
                };
                let table = a.table.as_ref().map(|table| text(&table.name));
                node!("AddConstraintAction", a; is_if_not_exists, constraint = constraint, table = table)
            }
            A::DropConstraint { is_if_exists, name } => {
                node!("DropConstraintAction"; is_if_exists, name)
            }
            A::DropPrimaryKey { is_if_exists } => node!("DropPrimaryKeyAction"; is_if_exists),
            A::AddColumn(a) => node!("AddColumnAction", a; is_if_not_exists, column_definition),
            A::DropColumn { is_if_exists, name } => node!("DropColumnAction"; is_if_exists, name),
            A::RenameColumn {
                is_if_exists,
                name,
                new_name,
            } => node!("RenameColumnAction"; is_if_exists?, name, new_name),
            A::RenameTo { new_path } => node!("RenameToAction"; new_path),
            A::Rebuild => Node::new("RebuildAction"),
            A::AddReplica {
                is_if_not_exists,
                name,
                option_list,
            } => node!(
                "AddSubEntityAction";
                entity_type = "REPLICA",
                name,
                options_list = option_list,
                is_if_not_exists?
            ),
            A::DropReplica { is_if_exists, name } => node!(
                "DropSubEntityAction";
                entity_type = "REPLICA",
                name,
                is_if_exists?
            ),
            A::SetCollate { collation_name } => node!("SetCollateClause"; collation_name),
            A::SetAs { body } => entity_body(Node::new("SetAsAction"), Some(body)),
            A::SetCondition { condition } => node!("SetConditionAction"; condition),
            A::AlterColumn(a) => match &a.change {
                C::SetOptions { option_list } => {
                    node!("AlterColumnOptionsAction", a; is_if_exists?, column, option_list = option_list)
                }
                C::DropNotNull => node!("AlterColumnDropNotNullAction", a; is_if_exists?, column),
                C::DropGenerated => {
                    node!("AlterColumnDropGeneratedAction", a; is_if_exists?, column)
                }
                C::SetGenerated { identity } => node!(
                    "AlterColumnSetGeneratedAction", a;
                    is_if_exists?, column, generated_column_info = identity_node(identity),
                ),
                C::DropDefault => node!("AlterColumnDropDefaultAction", a; is_if_exists?, column),
                C::SetDefault { default_value, .. } => node!(
                    "AlterColumnSetDefaultAction", a;
                    is_if_exists?, column, default_value = default_value,
                ),
                C::SetDataType { updated, .. } => node!(
                    "AlterColumnSetDataTypeAction", a;
                    is_if_exists?, column, updated_type = &updated.ty,
                    updated_type_parameters = &updated.type_parameter_tree().parameters,
                    updated_annotations = &updated.annotations,
                ),
            },
        }
    }
}

fn identity_node(identity: &r::IdentityColumn) -> Node {
    let sequence = node!(
        "IdentityColumnInfo", identity;
        start_with_value = &identity.start_with,
        increment_by_value = &identity.increment_by,
        max_value = &i64::MAX,
        min_value = &i64::MIN,
        cycling_enabled = &false,
    );
    node!(
        "GeneratedColumnInfo";
        generated_mode? = &identity.generated_mode,
        identity_column_info = sequence,
    )
}

/// The last name of the path `full_name`.
fn object_name(full_name: &str) -> Text {
    text(full_name.rsplit('.').next().unwrap_or_default())
}

fn connection_list(full_name: &str) -> Node {
    node!("ConnectionList"; connection = connection_node(full_name))
}

fn connection_node(full_name: &str) -> Node {
    node!("Connection"; connection = object_name(full_name))
}

impl Tree for r::ResolvedOption {
    fn node(&self) -> Node {
        let path = self.qualifier.iter().chain([&self.name]);
        let name = joined(".", path, |name| to_identifier_literal(name));
        match self.assignment_op {
            ast::AssignmentOp::Assign => assignment(&name, &self.value),
            op => Node::new(format!("{name}{}", op.label())).field("", &self.value),
        }
    }
}

impl Tree for r::ComputedColumn {
    fn node(&self) -> Node {
        assignment(&column_short(&self.column), &self.expr)
    }
}

fn assignment(name: &str, value: &r::Expr) -> Node {
    let mut value = value.node();
    if value.has_child() {
        return Node::new(format!("{name} :=")).field("", value);
    }
    value.name.insert_str(0, &format!("{name} := "));
    value
}

impl Tree for r::DmlValue {
    fn node(&self) -> Node {
        let value = match self {
            r::DmlValue::Value(value) => value.node(),
            r::DmlValue::Default(ty) => node!("DMLDefault"; type = ty),
        };
        node!("DMLValue"; value = value)
    }
}

impl Tree for r::OutputColumn {
    fn node(&self) -> Node {
        Node::new(format!(
            "{} AS {} [{}]",
            column_full(&self.column),
            to_identifier_literal(&self.name),
            self.column.ty.debug_string()
        ))
    }
}

impl Tree for r::Spine<r::Scan> {
    fn node(&self) -> Node {
        (**self).node()
    }
}

impl Tree for r::TableScan {
    fn node(&self) -> Node {
        node!(
            "TableScan", self;
            column_list?,
            hint_list,
            node_source,
            table = text(&self.table.name),
            for_system_time_expr,
            column_index_list?,
            alias,
        )
    }
}

impl Tree for r::Scan {
    fn node(&self) -> Node {
        let node = |name| {
            node!(
                name;
                column_list? = self.column_list(),
                hint_list = self.hint_list(),
                node_source = &self.node_source(),
            )
        };
        match self {
            r::Scan::SingleRow => node("SingleRowScan"),
            r::Scan::RelationArgument(s) => {
                fields!(node("RelationArgumentScan"), s; name, is_value_table?)
            }
            r::Scan::Table(s) => s.node(),
            r::Scan::Tvf(s) => {
                let tvf = match &s.tvf {
                    r::TableValuedFunctionIdentity::Catalog(function) => {
                        function.name_path.join(".")
                    }
                    builtin => builtin.builtin_name().unwrap_or_default().to_owned(),
                };
                fields!(
                    node("TVFScan"), s;
                    tvf = Text(tvf),
                    signature = Text(concrete_signature_string(s)),
                    argument_list,
                    column_index_list?,
                    alias,
                    function_call_signature = Text(call_signature_string(s)),
                )
            }
            r::Scan::Array(s) => fields!(
                node("ArrayScan"), s;
                input_scan = &s.input,
                array_expr_list = std::slice::from_ref(&s.array_expr),
                element_column_list = std::slice::from_ref(&s.element_column),
                array_offset_column = s.array_offset_column.as_ref().map(column_holder),
                join_expr,
                is_outer?,
            ),
            r::Scan::Sample(s) => fields!(
                node("SampleScan"), s;
                input_scan,
                method,
                size,
                unit,
                repeatable_argument,
                weight_column = s.weight_column.as_ref().map(column_holder),
            ),
            r::Scan::Filter(s) => {
                fields!(node("FilterScan"); input_scan = &s.input, filter_expr = &s.predicate)
            }
            r::Scan::Project(s) => {
                fields!(node("ProjectScan"); expr_list = &s.exprs, input_scan = &s.input)
            }
            r::Scan::Aggregate(s) => aggregate_base(node("AggregateScan"), &s.input, &s.base),
            r::Scan::PrivacyAggregate(s) => {
                let node = node(match s.mode {
                    r::PrivacyMode::DifferentialPrivacy => "DifferentialPrivacyAggregateScan",
                    r::PrivacyMode::AggregationThreshold => "AggregationThresholdAggregateScan",
                });
                fields!(aggregate_base(node, &s.input, &s.base), s; option_list)
            }
            r::Scan::Pivot(s) => {
                let located = |expr: &r::Expr, location: &Span| {
                    let mut node = expr.node();
                    node.fields
                        .insert(0, ("parse_location", location.content()));
                    node
                };
                let exprs = s.pivot_expr_list.iter();
                let exprs = exprs.map(|pivot| located(&pivot.expr, &pivot.parse_location));
                fields!(
                    node("PivotScan"), s;
                    input_scan = &s.input,
                    group_by_list,
                    pivot_expr_list = exprs.collect::<Vec<_>>(),
                    for_expr = located(&s.for_expr.expr, &s.for_expr.parse_location),
                    pivot_value_list,
                    pivot_column_list,
                )
            }
            r::Scan::Unpivot(s) => fields!(
                node("UnpivotScan"), s;
                input_scan = &s.input,
                value_column_list,
                label_column,
                label_list = s.unpivot_arg_list.iter().map(|arg| arg.label.node()).collect::<Vec<_>>(),
                unpivot_arg_list,
                projected_input_column_list,
                include_nulls,
            ),
            r::Scan::Analytic(s) => {
                fields!(node("AnalyticScan"), s; input_scan = &s.input, function_group_list)
            }
            r::Scan::MatchRecognize(s) => fields!(
                node("MatchRecognizeScan"), s;
                input_scan = &s.input,
                option_list,
                analytic_function_group_list = std::slice::from_ref(&s.analytic_function_group),
                pattern_variable_definition_list,
                pattern,
                after_match_skip_mode,
                measure_group_list,
                match_number_column,
                match_row_number_column,
                classifier_column,
            ),
            r::Scan::OrderBy(s) => {
                fields!(node("OrderByScan"); input_scan = &s.input, order_by_item_list = &s.items)
            }
            r::Scan::LimitOffset(s) => {
                fields!(node("LimitOffsetScan"), s; input_scan = &s.input, limit, offset)
            }
            r::Scan::Join(s) => fields!(
                node("JoinScan"), s;
                join_type?, left_scan = &s.left, right_scan = &s.right, join_expr,
            ),
            r::Scan::With(s) => {
                fields!(node("WithScan"), s; with_entry_list = &s.entries, query, recursive?)
            }
            r::Scan::WithRef(s) => fields!(node("WithRefScan"), s; with_query_name),
            r::Scan::SetOperation(s) => fields!(
                node("SetOperationScan"), s;
                op_type, input_item_list, column_match_mode?,
            ),
            r::Scan::Recursive(s) => {
                fields!(node("RecursiveScan"), s; op_type, non_recursive_term, recursive_term)
            }
            r::Scan::RecursiveRef(_) => node("RecursiveRefScan"),
            r::Scan::GraphRef(_) => node("GraphRefScan"),
            r::Scan::GraphPattern(s) => {
                fields!(node("GraphScan"), s; input_scan_list, filter_expr, input_scan, optional?)
            }
            r::Scan::GraphNode(s) => fields!(
                node("GraphNodeScan"), s;
                filter_expr,
                label_expr = graph_label_node(&s.label_expr, &s.column_list[0].ty),
                target_element_table_list =
                    names_of(s.target_element_table_list.iter().map(|table| &**table)),
            ),
            r::Scan::GraphEdge(s) => fields!(
                node("GraphEdgeScan"), s;
                filter_expr,
                label_expr = graph_label_node(&s.label_expr, &s.column_list[0].ty),
                target_element_table_list =
                    names_of(s.target_element_table_list.iter().map(|table| &table.element)),
                orientation,
                lhs_hint_list,
                rhs_hint_list,
                cost_expr,
            ),
            r::Scan::GraphPath(s) => fields!(
                node("GraphPathScan"), s;
                input_scan_list,
                filter_expr,
                path = s.path.as_ref().map(column_holder),
                head,
                tail,
                path_hint_list,
                quantifier,
                group_variable_list,
                path_mode = s.path_mode.map(|mode| node!("GraphPathMode"; path_mode = &mode)),
                search_prefix =
                    s.search_prefix.map(|prefix| node!("GraphPathSearchPrefix"; type = &prefix)),
                path_cost = s.cost_supertype.as_ref().map(|ty| node!("GraphPathCost"; cost_supertype = ty)),
            ),
            r::Scan::GraphLinear(s) => fields!(node("GraphLinearScan"), s; scan_list),
            r::Scan::GraphTable(s) => fields!(
                node("GraphTableScan"), s;
                property_graph = text(&s.property_graph.full_name()), input_scan, shape_expr_list,
            ),
            r::Scan::GraphCall(s) => {
                fields!(node("GraphCallScan"), s; optional, subquery, input_scan, parameter_list)
            }
        }
    }
}

fn names_of<'a>(tables: impl Iterator<Item = &'a c::GraphElementTable>) -> Text {
    Text(format!(
        "[{}]",
        joined(",", tables, c::GraphElementTable::full_name)
    ))
}

fn aggregate_base(node: Node, input: &r::Scan, base: &r::AggregateBase) -> Node {
    fields!(
        node, base;
        input_scan = input,
        group_by_list,
        collation_list = key_collation_list(base.group_by_list.iter().map(|key| &key.column)),
        aggregate_list,
        grouping_set_list,
        grouping_call_list,
    )
}

impl Tree for r::GroupingSet {
    fn node(&self) -> Node {
        match self {
            r::GroupingSet::Set(columns) => node!("GroupingSet"; group_by_column_list = columns),
            r::GroupingSet::Rollup(columns) => node!("Rollup"; rollup_column_list = columns),
            r::GroupingSet::Cube(columns) => node!("Cube"; cube_column_list = columns),
        }
    }
}

impl Tree for r::GroupingCall {
    fn node(&self) -> Node {
        // Upstream builds the reference as uncorrelated, even to a column of an outer query.
        let group_by_column = column_ref_node(&self.group_by_column, false);
        node!("GroupingCall", self; group_by_column = group_by_column, output_column)
    }
}

impl Tree for r::MatchRecognizePatternExpr {
    fn node(&self) -> Node {
        use r::MatchRecognizePatternExpr as P;
        match self {
            P::Empty => Node::new("MatchRecognizePatternEmpty"),
            P::Anchor(anchor) => node!("MatchRecognizePatternAnchor"; mode = anchor),
            P::VariableRef(name) => pattern_variable_ref(name),
            P::Operation {
                op_type,
                operand_list,
            } => node!("MatchRecognizePatternOperation"; op_type, operand_list),
            P::Quantification {
                operand,
                lower_bound,
                upper_bound,
                is_reluctant,
            } => node!(
                "MatchRecognizePatternQuantification";
                operand, lower_bound, upper_bound, is_reluctant,
            ),
        }
    }
}

fn pattern_variable_ref(name: &String) -> Node {
    node!("MatchRecognizePatternVariableRef"; name)
}

impl Tree for r::WindowFrame {
    fn node(&self) -> Node {
        let name = format!("WindowFrame(frame_unit={})", self.unit.label());
        node!(name; start_expr = &self.start, end_expr = &self.end)
    }
}

impl Tree for r::WindowFrameExpr {
    fn node(&self) -> Node {
        let boundary = self.boundary_type().label();
        let offset = match self {
            r::WindowFrameExpr::OffsetPreceding(offset)
            | r::WindowFrameExpr::OffsetFollowing(offset) => Some(offset),
            _ => None,
        };
        Node::new(format!("WindowFrameExpr(boundary_type={boundary})")).field("", offset)
    }
}

impl Tree for r::KeyColumnRef {
    fn node(&self) -> Node {
        column_ref_node(&self.column, self.is_correlated)
    }
}

fn column_ref_node(column: &r::ResolvedColumn, is_correlated: bool) -> Node {
    node!(
        "ColumnRef";
        type = &column.ty,
        type_annotation_map = type_annotation_map(&column.collation),
        column,
        is_correlated? = &is_correlated,
    )
}

fn column_refs(columns: &[r::ResolvedColumn]) -> Vec<Node> {
    (columns.iter().map(|column| column_ref_node(column, false))).collect()
}

fn column_holder(column: &r::ResolvedColumn) -> Node {
    node!("ColumnHolder"; column)
}

impl Tree for r::Expr {
    fn node(&self) -> Node {
        match self {
            r::Expr::Literal {
                value,
                ty,
                has_explicit_type,
                float_literal_id: _,
            } => {
                let value = Text(value_string(value, ty));
                node!("Literal"; type = ty, value = value, has_explicit_type?)
            }
            r::Expr::ColumnRef {
                column,
                is_correlated,
            } => column_ref_node(column, *is_correlated),
            r::Expr::CatalogColumnRef { name, ty } => {
                node!("CatalogColumnRef"; type = ty, name = &**name)
            }
            r::Expr::ArgumentRef {
                name,
                ty,
                argument_kind,
                parse_location,
            } => node!("ArgumentRef"; parse_location, type = ty, name, argument_kind?),
            r::Expr::FunctionCall {
                hint_list,
                function,
                alias: _,
                args,
                ty,
                error_mode,
                signature,
                collation_list,
            } => {
                let call = Call {
                    node_name: "FunctionCall",
                    hint_list,
                    function,
                    args,
                    ty,
                    error_mode: *error_mode,
                    signature,
                    collation: collation_list,
                };
                call.node()
            }
            r::Expr::AggregateFunctionCall(call) => {
                let node = Call {
                    node_name: "AggregateFunctionCall",
                    hint_list: &call.hint_list,
                    function: &call.function,
                    args: &call.args,
                    ty: &call.ty,
                    error_mode: call.error_mode,
                    signature: &call.signature,
                    collation: &call.collation_list,
                };
                let grouping = call.multi_level.as_deref();
                fields!(
                    node.node(), call;
                    distinct?,
                    null_handling_modifier = call.null_handling.label().map(text),
                    where_expr,
                    having_modifier,
                    order_by_item_list = &*call.order_by_item_list,
                    limit,
                    group_by_list = grouping.map(|grouping| &grouping.group_by_list),
                    group_by_hint_list = grouping.map(|grouping| &grouping.hint_list),
                    group_by_aggregate_list = grouping.map(|grouping| &grouping.aggregate_list),
                    having_expr = grouping.map(|grouping| &grouping.having_expr),
                )
            }
            r::Expr::ArrayAggregate(array) => node!(
                "ArrayAggregate", array;
                type_annotation_map = type_annotation_map(&array.aggregate.value_collation()),
                type = array.aggregate.ty(),
                array,
                element_column,
                pre_aggregate_computed_column_list,
                aggregate,
            ),
            r::Expr::AnalyticFunctionCall(call) => {
                let node = Call {
                    node_name: "AnalyticFunctionCall",
                    hint_list: &call.hint_list,
                    function: &call.function,
                    args: &call.args,
                    ty: &call.ty,
                    error_mode: call.error_mode,
                    signature: &call.signature,
                    collation: &call.collation_list,
                };
                fields!(
                    node.node(), call;
                    distinct?,
                    null_handling_modifier = call.null_handling.label().map(text),
                    where_expr,
                    window_frame,
                )
            }
            r::Expr::Parameter {
                binding,
                ty,
                declaration,
            } => {
                let node = node!("Parameter"; parse_location = &declaration.span(), type = ty);
                let node = match binding {
                    r::ParameterBinding::Name(name) => fields!(node; name),
                    r::ParameterBinding::Position(position) => {
                        fields!(node; position = text(&position))
                    }
                };
                fields!(node; is_untyped? = &declaration.is_untyped())
            }
            r::Expr::Constant { constant } => {
                let value = constant
                    .value
                    .as_ref()
                    .map(|value| Text(value_string(value, &constant.ty)));
                let node = Node::new("Constant").field("", text(&constant.name));
                fields!(node; type = &constant.ty, value = value)
            }
            r::Expr::SystemVariable { name, ty } => {
                let node = Node::new("SystemVariable").field("", Text((*name).to_owned()));
                fields!(node; type = ty)
            }
            r::Expr::Cast {
                collation,
                expr,
                ty,
                type_parameters: _,
                return_null_on_error,
                format,
            } => {
                let (from, to) = (expr.ty().debug_string(), ty.debug_string());
                let node = node!(
                    format!("Cast({from} -> {to})");
                    type_annotation_map = type_annotation_map(collation)
                );
                let modifiers = || Text(format!("collation:{}", collation_debug_string(collation)));
                fields!(
                    node.field("", expr);
                    return_null_on_error?,
                    format = format.as_ref().map(|format| &format.format),
                    time_zone = format.as_ref().map(|format| &format.time_zone),
                    type_modifiers = collation.is_specified().then(modifiers),
                )
            }
            r::Expr::MakeStruct { fields, ty } => {
                node!("MakeStruct"; type = ty, field_list = fields)
            }
            r::Expr::GetStructField {
                expr,
                field_idx,
                ty,
            } => node!("GetStructField"; type = ty, expr, field_idx),
            r::Expr::GetJsonField {
                expr,
                field_name,
                ty,
            } => node!("GetJsonField"; type = ty, expr, field_name),
            r::Expr::GraphGetElementProperty(get) => {
                let property = &get.property;
                let property = format!("{}({})", property.name, property.ty.debug_string());
                node!("GraphGetElementProperty", get; type = &get.property.ty, expr, property = Text(property))
            }
            r::Expr::WithExpr(with) => {
                node!("WithExpr", with; type = &with.ty, assignment_list, expr)
            }
            r::Expr::SubqueryExpr(s) => node!(
                "SubqueryExpr", s;
                type = &s.ty,
                subquery_type,
                parameter_list,
                in_expr,
                in_collation?,
                subquery,
                hint_list,
            ),
        }
    }
}

/// What the three kinds of function call have in common.
struct Call<'a> {
    node_name: &'static str,
    hint_list: &'a Vec<r::ResolvedOption>,
    function: &'a Function,
    args: &'a [r::Expr],
    ty: &'a Type,
    error_mode: r::ErrorMode,
    signature: &'a r::CallSignature,
    collation: &'a r::OperationCollation,
}

impl Call<'_> {
    fn node(&self) -> Node {
        let error_mode = match self.error_mode {
            r::ErrorMode::SafeErrorMode => "{SAFE_ERROR_MODE} ",
            r::ErrorMode::DefaultErrorMode => "",
        };
        let name = format!(
            "{}({error_mode}{}({}) -> {})",
            self.node_name,
            qualified_function_name(self.function),
            signature_string(&self.signature.arguments(self.args)),
            self.ty.debug_string()
        );
        let node = node!(name; type_annotation_map = type_annotation_map(self.collation.result()));
        fields!(
            node.field("", self.args), self;
            hint_list = self.hint_list,
            collation_list = collation_list(self.collation.operation().into_iter()),
        )
    }
}

fn graph_label_node(expr: &r::GraphLabelExpr, element_type: &Type) -> Node {
    let node = |name| node!(name; parse_location = &expr.parse_location());
    match expr {
        r::GraphLabelExpr::Wildcard { .. } => node("GraphWildCardLabel"),
        r::GraphLabelExpr::Label { label, .. } => {
            let Type::GraphElement(element) = element_type else {
                panic!("a graph label belongs to a graph element type");
            };
            let graph = element.graph_reference.join(".");
            fields!(node("GraphLabel"); label = Text(format!("{graph}.{}", label.name)))
        }
        r::GraphLabelExpr::Nary {
            op, operand_list, ..
        } => {
            let operands = operand_list
                .iter()
                .map(|operand| graph_label_node(operand, element_type));
            fields!(node("GraphLabelNaryExpr"); op, operand_list = operands.collect::<Vec<_>>())
        }
    }
}

impl Tree for r::TvfArgument {
    fn node(&self) -> Node {
        let node = Node::new("FunctionArgument");
        match self {
            r::TvfArgument::Omitted | r::TvfArgument::Model(_) => node,
            r::TvfArgument::Expr(expr) => fields!(node; expr),
            r::TvfArgument::Relation(relation) => {
                fields!(node, relation; scan, argument_column_list)
            }
        }
    }
}

fn identifier_list(names: &[String]) -> String {
    format!(
        "[{}]",
        joined(", ", names, |name| to_identifier_literal(name))
    )
}

fn column_full(c: &r::ResolvedColumn) -> String {
    let collation = annotation_map_string(&c.collation);
    format!("{}.{}#{}{collation}", c.table_name, c.name, c.id)
}

fn column_short(c: &r::ResolvedColumn) -> String {
    format!("{}#{}", c.name, c.id)
}

fn column_list_string(list: &[r::ResolvedColumn]) -> String {
    match list {
        [first, _, ..] if list.iter().all(|c| c.table_name == first.table_name) => {
            format!(
                "{}.[{}]",
                first.table_name,
                joined(", ", list, column_short)
            )
        }
        _ => format!("[{}]", joined(", ", list, column_full)),
    }
}

/// The collation of a type, as in `_` for none and `[und:ci,_]` for the fields of a struct.
pub(crate) fn collation_debug_string(collation: &Collation) -> String {
    match collation {
        Collation::Unspecified => "_".to_owned(),
        Collation::UndCi => "und:ci".to_owned(),
        Collation::Named(name) => name.to_string(),
        Collation::Children(children) => {
            format!("[{}]", joined(",", children.iter(), collation_debug_string))
        }
    }
}

/// The collation of a type as an annotation map, which nests in `<>`; empty for none.
fn annotation_map_string(collation: &Collation) -> String {
    fn nested(collation: &Collation) -> String {
        match collation {
            Collation::Children(children) => format!("<{}>", joined(",", children.iter(), nested)),
            Collation::Unspecified => "_".to_owned(),
            name => format!(r#"{{Collation:"{}"}}"#, collation_debug_string(name)),
        }
    }
    if collation.is_specified() {
        nested(collation)
    } else {
        String::new()
    }
}

fn type_annotation_map(collation: &Collation) -> Option<Text> {
    collation
        .is_specified()
        .then(|| Text(annotation_map_string(collation)))
}

fn collation_list<'a>(collations: impl ExactSizeIterator<Item = &'a Collation>) -> Option<Text> {
    (collations.len() > 0).then(|| {
        Text(format!(
            "[{}]",
            joined(",", collations, collation_debug_string)
        ))
    })
}

/// The collations of grouping or partitioning keys, or nothing when no key has one.
fn key_collation_list<'a>(
    keys: impl ExactSizeIterator<Item = &'a r::ResolvedColumn> + Clone,
) -> Option<Text> {
    let is_collated = (keys.clone()).any(|key| key.collation.is_specified());
    is_collated.then(|| collation_list(keys.map(|key| &key.collation)))?
}

fn signature_string(signature: &[r::SignatureArgument]) -> String {
    joined(", ", signature, |argument| {
        let occurrences = if argument.ty.is_some() {
            format!("({})", argument.occurrences)
        } else {
            String::new()
        };
        let cardinality = match argument.cardinality {
            ArgumentCardinality::Required => String::new(),
            ArgumentCardinality::Optional => format!("optional{occurrences} "),
            ArgumentCardinality::Repeated => format!("repeated{occurrences} "),
        };
        let ty = argument
            .ty
            .as_ref()
            .map_or_else(|| "ANY TYPE".to_owned(), Type::debug_string);
        let name = argument
            .name()
            .map_or(String::new(), |name| format!(" {name}"));
        format!("{cardinality}{ty}{name}")
    })
}

fn signature_type_string(ty: Option<&Type>) -> String {
    ty.map_or_else(|| "ANY TYPE".to_owned(), Type::debug_string)
}

fn scalar_signature_string(signature: &r::FunctionSignature) -> String {
    let arguments = joined(", ", &signature.arguments, |argument| {
        let ty = signature_type_string(argument.ty.as_ref());
        let option = if argument.is_not_aggregate {
            "{is_not_aggregate: true} "
        } else {
            ""
        };
        format!("{ty} {option}{}", argument.name)
    });
    format!(
        "({arguments}) -> {}",
        signature_type_string(signature.result.as_ref())
    )
}

fn procedure_signature_string(arguments: &[r::ProcedureSignatureArgument]) -> String {
    let arguments = joined(", ", arguments, |argument| {
        let ty = signature_type_string(argument.ty.as_ref());
        let mode = argument.mode.label();
        let mode = mode.map(|mode| format!("{{procedure_argument_mode: {mode}}} "));
        format!("{ty} {}{}", mode.unwrap_or_default(), argument.name)
    });
    format!("({arguments}) -> <void>")
}

fn relation_schema_string(columns: &[Column]) -> String {
    let columns = joined(", ", columns, |column| {
        let separator = if column.name.is_empty() { "" } else { " " };
        let ty = column.ty.debug_string();
        let collation = annotation_map_string(&column.collation);
        format!("{}{separator}{ty}{collation}", column.name)
    });
    format!("TABLE<{columns}>")
}

pub fn tvf_signature_string(signature: &c::TableValuedFunctionSignature) -> String {
    let arguments = joined(", ", &signature.arguments, |argument| {
        use c::TableValuedFunctionArgumentKind as Kind;
        let ty = match &argument.kind {
            Kind::Scalar(ty) => ty.debug_string(),
            Kind::AnyScalar => "ANY TYPE".to_owned(),
            Kind::AnyStruct => "ANY STRUCT".to_owned(),
            Kind::Model => "ANY MODEL".to_owned(),
            Kind::AnyRelation => "ANY TABLE".to_owned(),
            Kind::RelationWithSchema(columns) => relation_schema_string(columns),
        };
        let name = argument.name.as_ref();
        ty + &name.map_or(String::new(), |name| format!(" {name}"))
    });
    let result = signature.result.as_deref();
    let result = result.map_or_else(|| "ANY TABLE".to_owned(), relation_schema_string);
    format!("({arguments}) -> {result}")
}

/// The declared signature of a call, with the types of the arguments that take any.
fn call_signature_string(tvf: &r::TvfScan) -> String {
    let r::TableValuedFunctionIdentity::Catalog(function) = &tvf.tvf else {
        return String::new();
    };
    let mut signature = function.signature.clone();
    for (declared, argument) in signature.arguments.iter_mut().zip(&tvf.argument_list) {
        if let (c::TableValuedFunctionArgumentKind::AnyScalar, Some(expr)) =
            (&declared.kind, argument.as_expr())
        {
            declared.kind = c::TableValuedFunctionArgumentKind::Scalar(expr.ty().clone());
        }
    }
    tvf_signature_string(&signature)
}

fn concrete_signature_string(tvf: &r::TvfScan) -> String {
    let arguments = joined(", ", &tvf.argument_list, |argument| match argument {
        r::TvfArgument::Omitted => "OMITTED".to_owned(),
        r::TvfArgument::Model(_) => "ANY MODEL".to_owned(),
        r::TvfArgument::Expr(expr) => {
            let ty = expr.ty();
            let literal = match expr.as_literal() {
                Some(r::Value::Null) => "null ",
                Some(_) if ty.is_simple_type() => "literal ",
                Some(_) | None => "",
            };
            format!("{literal}{}", ty.debug_string())
        }
        r::TvfArgument::Relation(relation) => relation_schema_string(&relation.schema),
    });
    format!(
        "({arguments}) -> {}",
        relation_schema_string(&tvf.result_schema)
    )
}

fn qualified_function_name(function: &Function) -> String {
    match function {
        Function::Builtin(_) => format!("GoogleSQL:{function}"),
        // GoogleSQL's name for the group of a SQL function.
        Function::UserDefined(definition) => {
            let group = definition.group.unwrap_or("Lazy_resolution_function");
            format!("{group}:{function}")
        }
    }
}

pub fn value_string(value: &r::Value, ty: &Type) -> String {
    match value {
        r::Value::Int64(n) => n.to_string(),
        r::Value::Float64(f) => double::render(*f),
        r::Value::Decimal(image) => image.clone(),
        r::Value::Bool(b) => b.to_string(),
        r::Value::String(s) => to_string_literal(s),
        r::Value::Bytes(b) | r::Value::Geography(b) => to_bytes_literal(b),
        r::Value::Null => "NULL".to_string(),
        r::Value::Date(days) => temporal::render_date(*days),
        r::Value::Timestamp(micros) => temporal::render_timestamp(*micros, 0),
        r::Value::Time(micros) => temporal::render_time(*micros),
        r::Value::Datetime(micros) => temporal::render_datetime(*micros, ' '),
        r::Value::Json(image) => image.clone(),
        r::Value::Interval(interval) => interval.to_string(),
        r::Value::Range(range) => range.sql_text(0, 0),
        r::Value::DatePart(part) => part.name().to_string(),
        r::Value::Enum(number) => match ty {
            Type::Enum(enum_type) => enum_type
                .find_name(*number)
                .map_or_else(|| number.to_string(), str::to_string),
            _ => number.to_string(),
        },
        r::Value::Array(elements) => {
            let element_ty = match ty {
                Type::Array(element) => element,
                other => other,
            };
            let elements = joined(", ", elements, |element| value_string(element, element_ty));
            format!("[{elements}]")
        }
        r::Value::Struct(values) => {
            let fields: &[StructField] = match ty {
                Type::Struct(fields) => fields,
                _ => &[],
            };
            let values = joined(", ", values.iter().enumerate(), |(i, value)| {
                let field = fields.get(i);
                let value = value_string(value, field.map_or(ty, |field| &field.ty));
                match field.and_then(|field| field.name.as_deref()) {
                    Some(name) => format!("{name}:{value}"),
                    None => value,
                }
            });
            format!("{{{values}}}")
        }
    }
}

#[test]
fn a_tree_without_omitted_fields_is_drawn_as_if_it_never_had_them() {
    let tree = "SetOperationScan
+-is_ordered=TRUE
+-input_item_list=
| +-Literal(type=DOUBLE, value=1.5, float_literal_id=1)
+-column_propagation_mode=FULL";
    let expected = "SetOperationScan
+-input_item_list=
  +-Literal(type=DOUBLE, value=1.5)";
    assert_eq!(without_omitted_fields(tree), expected);
}
