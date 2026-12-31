//! The paths by which a statement names tables and other objects, and the errors BigQuery
//! reports for a name that no object can have, before it looks any object up.

use super::clauses::{clause_error, missing_connection};
use super::path::{
    SESSION_DATASET, SESSION_NOT_ALLOWED, SessionPath, is_empty_path, is_session_path,
    is_temporary_table_path, path_pieces, path_segments, session_path,
};
use super::statement_type::granted_object;
use super::unicode::valid_table_id_char;
use crate::ascii::{AsciiCase as _, has_identifier_spelling, is_identifier_byte};
use crate::ast::visit::Node;
use crate::ast::{
    AlterObject, CreateScope, Identifier, IndexType, PathExpression, SchemaObjectKind, Statement,
    StatementKind, TableClauseSource, TablePathBase, ViewKind, ViewSource,
};
use crate::error::{AnalysisKind, Error};

/// The kind of object that an [`ObjectPath`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    /// A table, a view, or another object that a query reads as a table.
    Table,
    /// A model.
    Model,
    /// A function, a table function or a procedure.
    Routine,
    /// A property graph.
    PropertyGraph,
    /// A dataset, which SQL calls a schema.
    Dataset,
}

impl ObjectKind {
    fn noun(self) -> &'static str {
        match self {
            ObjectKind::Table => "table",
            ObjectKind::Model => "model",
            ObjectKind::Routine => "routine",
            ObjectKind::PropertyGraph => "property_graph",
            ObjectKind::Dataset => "dataset",
        }
    }
}

/// What a statement does with the object that an [`ObjectPath`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRole {
    /// Reads it, calls it, or grants a role on it if it is a dataset.
    Read,
    /// Changes rows of the table, or creates a row access policy on it.
    Written,
    /// Creates it.
    Created,
    /// Creates it as a temporary object.
    CreatedTemporary,
    /// Alters it, drops it, loads data into it, grants a role on it, or changes an index on it.
    Changed,
    /// Drops row access policies of the table.
    PoliciesDropped,
}

/// A path that names an object, where a statement writes it.
#[derive(Debug, Clone, Copy)]
pub struct ObjectPath<'a> {
    /// The path, whose identifiers may each hold several names, as in `` `project.dataset.t` ``.
    pub path: &'a PathExpression,
    /// The kind of object it names.
    pub kind: ObjectKind,
    /// What the statement does with the object.
    pub role: PathRole,
}

/// The paths that `node` itself writes, not those in its children: the object a statement works
/// on, and each table that a clause or a `FROM` item names. Statements that BigQuery does not
/// support name none.
pub fn object_paths(node: Node<'_>) -> impl Iterator<Item = ObjectPath<'_>> {
    let copied = match node {
        Node::Statement(statement) => match &statement.kind {
            StatementKind::CreateTable(create) => create.like_path.as_ref(),
            StatementKind::CreateView(create) => match &create.source {
                ViewSource::ReplicaOf(path) => Some(path),
                ViewSource::Query(_) => None,
            },
            _ => None,
        },
        _ => None,
    };
    let copied = copied.map(|path| (path, ObjectKind::Table, PathRole::Read));
    let paths = [named_object(node), copied].into_iter().flatten();
    paths.map(|(path, kind, role)| ObjectPath { path, kind, role })
}

/// Whether `statement` names a table or a model in `_SESSION` that it does not create. The dry run of
/// a script neither analyzes such a statement nor ends at it.
pub fn reads_session_table(statement: &Statement) -> bool {
    session_paths(statement).any(|(kind, path)| {
        matches!(kind, ObjectKind::Table | ObjectKind::Model)
            && matches!(path, SessionPath::Table(_))
    })
}

/// The paths in `_SESSION` of what `statement` names and does not create, without those in the body
/// of a procedure.
fn session_paths(statement: &Statement) -> impl Iterator<Item = (ObjectKind, SessionPath<'_>)> {
    let mut nodes = Node::Statement(statement).descendants();
    std::iter::from_fn(move || {
        let node = nodes.next()?;
        if let Node::Statement(statement) = node
            && let StatementKind::CreateProcedure(_) = statement.kind
        {
            nodes.skip_children();
        }
        Some(object_paths(node).filter_map(|named| {
            let is_created = matches!(named.role, PathRole::Created | PathRole::CreatedTemporary);
            let path = session_path(&path_segments(&named.path.name_strs()));
            path.filter(|_| !is_created).map(|path| (named.kind, path))
        }))
    })
    .flatten()
}

/// The object that `statement` creates, changes, drops, grants a role on or writes rows to.
pub fn target_path(statement: &Statement) -> Option<ObjectPath<'_>> {
    object_paths(Node::Statement(statement.unhinted())).find(|named| named.role != PathRole::Read)
}

fn named_object(node: Node<'_>) -> Option<(&PathExpression, ObjectKind, PathRole)> {
    use ObjectKind::{Dataset, Model, PropertyGraph, Routine, Table};
    use PathRole::{Changed, Created, CreatedTemporary, PoliciesDropped, Read, Written};
    let created = |scope| match scope {
        CreateScope::Temporary => CreatedTemporary,
        _ => Created,
    };
    let statement = match node {
        Node::Statement(statement) => statement,
        Node::TablePathExpression(table) => match &table.base {
            TablePathBase::Path(path) => return Some((path, Table, Read)),
            _ => return None,
        },
        Node::TableClause(table) => match &table.source {
            TableClauseSource::Path(path) => return Some((path, Table, Read)),
            _ => return None,
        },
        Node::TableDataSource(source) => return Some((&source.path, Table, Read)),
        Node::ForeignKeyReference(reference) => return Some((&reference.path, Table, Read)),
        Node::GraphElementTable(element) => return Some((&element.name, Table, Read)),
        _ => return None,
    };
    if let Some(target) = statement.dml_target_path() {
        return Some((target, Table, Written));
    }
    Some(match &statement.kind {
        StatementKind::CreateTable(s) => (&s.name, Table, created(s.scope)),
        StatementKind::CreateExternalTable(s) if s.scope == CreateScope::Default => {
            (&s.name, Table, Created)
        }
        StatementKind::CreateSnapshotTable(s) => (&s.name, Table, Created),
        StatementKind::CreateView(s) if s.kind != ViewKind::Approx => (&s.name, Table, Created),
        StatementKind::CreateModel(s) => (&s.name, Model, created(s.scope)),
        StatementKind::CreatePropertyGraph(s) => (&s.name, PropertyGraph, Created),
        StatementKind::CreateProcedure(s) if s.scope == CreateScope::Default => {
            (&s.name, Routine, Created)
        }
        StatementKind::CreateFunction(s) if s.scope == CreateScope::Default => {
            (&s.declaration.name, Routine, Created)
        }
        StatementKind::CreateTableFunction(s) if s.scope == CreateScope::Default => {
            (&s.declaration.name, Routine, Created)
        }
        StatementKind::CreateSchema(s) => (&s.name, Dataset, Created),
        StatementKind::CreateExternalSchema(s) => (&s.name, Dataset, Created),
        StatementKind::CreateIndex(s) if s.index_type != IndexType::Default => {
            (&s.target, Table, Changed)
        }
        StatementKind::CreateRowAccessPolicy(s) => (&s.target, Table, Written),
        StatementKind::Drop(s) => match &s.target {
            Some(indexed) => (indexed, Table, Changed),
            None => (&s.name, dropped_kind(s.object_kind)?, Changed),
        },
        StatementKind::DropRowAccessPolicy(s) => (&s.target, Table, PoliciesDropped),
        StatementKind::DropAllRowAccessPolicies(s) => (&s.target, Table, PoliciesDropped),
        StatementKind::Undrop(s) => (&s.name, Dataset, Changed),
        StatementKind::Alter(s) => {
            let kind = match s.object {
                AlterObject::Table | AlterObject::View | AlterObject::MaterializedView => Table,
                AlterObject::Model => Model,
                AlterObject::Schema | AlterObject::ExternalSchema => Dataset,
                AlterObject::Connection => return None,
            };
            (&s.name, kind, Changed)
        }
        StatementKind::AlterIndex(s) => (s.table_name.as_ref()?, Table, Changed),
        StatementKind::GrantOrRevoke(s) => granted(&s.object_type, &s.target)?,
        StatementKind::LoadData(s) if s.is_temp => (&s.name, Table, CreatedTemporary),
        StatementKind::LoadData(s) => (&s.name, Table, Changed),
        StatementKind::Call(s) => (&s.name, Routine, Read),
        StatementKind::ExportModel(s) => (&s.name, Model, Read),
        StatementKind::ExportMetadata(s) => (&s.name, Table, Read),
        _ => return None,
    })
}

fn dropped_kind(kind: SchemaObjectKind) -> Option<ObjectKind> {
    use SchemaObjectKind as S;
    Some(match kind {
        S::Table | S::SnapshotTable | S::ExternalTable | S::View | S::MaterializedView => {
            ObjectKind::Table
        }
        S::Model => ObjectKind::Model,
        S::Procedure | S::Function | S::TableFunction => ObjectKind::Routine,
        S::PropertyGraph => ObjectKind::PropertyGraph,
        S::Schema | S::ExternalSchema => ObjectKind::Dataset,
        _ => return None,
    })
}

fn granted<'a>(
    object_type: &[Identifier],
    target: &'a PathExpression,
) -> Option<(&'a PathExpression, ObjectKind, PathRole)> {
    match granted_object(object_type)? {
        "TABLE" | "VIEW" => Some((target, ObjectKind::Table, PathRole::Changed)),
        "SCHEMA" => Some((target, ObjectKind::Dataset, PathRole::Read)),
        _ => None,
    }
}

/// The error BigQuery reports for the names in `node` before it looks up the objects they name:
/// for the object that a statement works on, or else for the first of the paths that it reads,
/// ordered as written: of its tables, then of its routines and models, then of its graphs.
///
/// `None` if BigQuery finds no fault with the names, or finds one with the statement before it
/// checks them. `None` too for a name that BigQuery checks only once it has analyzed the
/// statement, as it does for a procedure, which analysis reports.
pub fn name_error(node: Node<'_>, in_script_or_session: bool) -> Option<Error> {
    if let Node::Statement(statement) = node {
        let is_project_qualified = |(_, path)| path == SessionPath::ProjectQualified;
        if in_script_or_session && session_paths(statement).any(is_project_qualified) {
            let kind = AnalysisKind::InvalidValue;
            return Some(Error::analysis(kind, SESSION_NOT_ALLOWED));
        }
        if let Some(error) = target_error(statement, in_script_or_session) {
            return Some(error);
        }
        let lacks_connection = matches!(&statement.unhinted().kind,
            StatementKind::CreateTable(create) if missing_connection(create).is_some());
        if precedes_names(statement, in_script_or_session) || lacks_connection {
            return None;
        }
    }
    let mut refused = Vec::new();
    let mut add = |path: &'_ PathExpression, kind, order| {
        let names = path.name_strs();
        if let Some(message) = qualifier_error_in(in_script_or_session, kind, &names) {
            refused.push((order, names.join("."), std::ptr::from_ref(path), message));
        }
    };
    for node in node.descendants() {
        for named in object_paths(node).filter(|named| named.role == PathRole::Read) {
            // Whether BigQuery finds a procedure or a dataset on which it grants a role does not
            // depend on its name.
            if !matches!(named.kind, ObjectKind::Routine | ObjectKind::Dataset) {
                add(
                    named.path,
                    named.kind,
                    u8::from(named.kind != ObjectKind::Table),
                );
            }
        }
        match node {
            Node::FunctionCall(call) if is_checked_call(&call.name) => {
                add(&call.name, ObjectKind::Routine, 1);
            }
            Node::Tvf(call) if is_checked_call(&call.name) => {
                add(&call.name, ObjectKind::Routine, 1);
            }
            Node::ModelClause(model) => add(&model.path, ObjectKind::Model, 1),
            Node::GraphTableQuery(query) => {
                query
                    .graph
                    .iter()
                    .for_each(|path| add(path, ObjectKind::PropertyGraph, 2));
            }
            _ => {}
        }
    }
    if refused.is_empty() || node.first_unsupported_table().is_some() {
        return None;
    }
    let local = node.local_table_paths();
    refused.retain(|(_, _, path, _)| !local.iter().any(|local| std::ptr::eq(*local, *path)));
    let (.., message) = refused.into_iter().min()?;
    Some(Error::analysis(AnalysisKind::InvalidValue, message))
}

/// Whether BigQuery reads the name of a called function as that of a stored routine at all.
fn is_checked_call(name: &PathExpression) -> bool {
    path_pieces(name).count() <= 3 && !name.names[0].as_str().eq_ignore_case("SAFE")
}

/// The error that [`name_error`] gives for the object that `statement` works on, which BigQuery
/// checks first.
pub fn target_error(statement: &Statement, in_script_or_session: bool) -> Option<Error> {
    let ObjectPath { path, kind, role } = target_path(statement)?;
    if precedes_names(statement, in_script_or_session) {
        return None;
    }
    if role == PathRole::CreatedTemporary && !in_script_or_session {
        return Some(invalid!(
            "Use of CREATE TEMPORARY {} requires a script or session",
            kind.noun().to_upper()
        ));
    }
    // The dataset of a table or a model is looked up, or refused by analysis if that creates it.
    if matches!(kind, ObjectKind::Routine | ObjectKind::PropertyGraph) && is_session_path(path) {
        return Some(Error::analysis(
            AnalysisKind::InvalidValue,
            SESSION_NOT_ALLOWED,
        ));
    }
    let names = path.name_strs();
    let checks_name = matches!(kind, ObjectKind::Table | ObjectKind::Model);
    let message = match role {
        PathRole::CreatedTemporary => table_id_error(path_segments(&names).last()?),
        _ => qualifier_error_in(in_script_or_session, kind, &names).or_else(|| match role {
            PathRole::Created | PathRole::Changed | PathRole::PoliciesDropped if checks_name => {
                changed_table_error(kind, &names, role)
            }
            _ => None,
        }),
    }?;
    Some(Error::analysis(AnalysisKind::InvalidValue, message))
}

/// Whether BigQuery reports what is wrong with `statement` itself before any name in it.
fn precedes_names(statement: &Statement, in_script_or_session: bool) -> bool {
    let created = |path, scope| {
        is_empty_path(path)
            || match scope {
                CreateScope::Temporary => !is_temporary_table_path(path),
                _ => is_session_path(path),
            }
    };
    match &statement.unhinted().kind {
        StatementKind::CreateProcedure(_) => true,
        StatementKind::CreateFunction(create) => {
            create.scope == CreateScope::Temporary && !in_script_or_session
        }
        StatementKind::CreateSchema(create) => create.is_or_replace,
        StatementKind::CreateExternalSchema(create) => create.is_or_replace,
        StatementKind::CreateTable(create) => {
            created(&create.name, create.scope) || clause_error(statement).is_some()
        }
        StatementKind::CreateModel(create) => {
            created(&create.name, create.scope) || clause_error(statement).is_some()
        }
        StatementKind::LoadData(load) if load.is_temp => {
            !in_script_or_session || created(&load.name, CreateScope::Temporary)
        }
        _ => clause_error(statement).is_some(),
    }
}

const INFORMATION_SCHEMA: &str = "INFORMATION_SCHEMA";

/// The views that `INFORMATION_SCHEMA` has in each dataset. BigQuery reads the models' names as such
/// but has no such views.
const DATASET_VIEWS: &[&str] = &[
    "COLUMNS",
    "COLUMN_FIELD_PATHS",
    "CONSTRAINT_COLUMN_USAGE",
    "KEY_COLUMN_USAGE",
    "MATERIALIZED_VIEWS",
    "MODELS",
    "MODEL_OPTIONS",
    "PARAMETERS",
    "PARTITIONS",
    "PROPERTY_GRAPHS",
    "ROUTINES",
    "ROUTINE_OPTIONS",
    "ROW_ACCESS_POLICIES",
    "SEARCH_INDEXES",
    "SEARCH_INDEX_COLUMNS",
    "SEARCH_INDEX_COLUMN_OPTIONS",
    "SEARCH_INDEX_OPTIONS",
    "TABLES",
    "TABLE_CONSTRAINTS",
    "TABLE_OPTIONS",
    "TABLE_SNAPSHOTS",
    "VECTOR_INDEXES",
    "VECTOR_INDEX_COLUMNS",
    "VECTOR_INDEX_OPTIONS",
    "VIEWS",
];

/// The segments of the project and of the dataset in the path of an object of `kind`.
fn qualifiers<'p, 'a>(kind: ObjectKind, segments: &'p [&'a str]) -> (&'p [&'a str], &'p [&'a str]) {
    let front = &segments[..segments.len() - 1];
    match segments {
        [project @ .., _] if kind == ObjectKind::Dataset => (project, &segments[project.len()..]),
        [front @ .., INFORMATION_SCHEMA, view] if kind == ObjectKind::Table => match front {
            [project @ .., region] if region.starts_with("region-") => (project, &[]),
            [project @ .., _] if DATASET_VIEWS.contains(view) => (project, &front[project.len()..]),
            [] | [_] => (front, &[]),
            _ => front.split_at(1),
        },
        _ => {
            // A project of a domain, `google.com:project`, has several segments.
            let colon = front.iter().position(|segment| segment.contains(':'));
            front.split_at(match colon {
                Some(colon) if colon > 0 && colon + 1 < front.len() => colon + 1,
                _ => usize::from(front.len() > 1),
            })
        }
    }
}

fn qualifier_error_in(
    in_script_or_session: bool,
    kind: ObjectKind,
    names: &[&str],
) -> Option<String> {
    let error = qualifier_error(kind, names)?;
    Some(if in_script_or_session && path_segments(names).is_empty() {
        format!("Invalid {} name \"{}\"", kind.noun(), names.join("."))
    } else {
        error
    })
}

/// The two parts of the ID of a project in a domain, such as `google.com:project`. The domain is
/// `.` for a project without one.
fn project_domain_and_id(project: &str) -> (&str, &str) {
    project.split_once(':').unwrap_or((".", project))
}

/// BigQuery's error for `project` if it cannot be the ID of a project.
pub fn project_id_error(project: &str) -> Option<String> {
    let (domain, id) = project_domain_and_id(project);
    let is_id_byte = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    let is_project_id = domain.contains('.')
        && !id.is_empty()
        && !id.starts_with('-')
        && id.bytes().all(is_id_byte);
    (!is_project_id).then(|| {
        format!(
            "Invalid project ID '{project}'. Project IDs must contain 6-63 lowercase letters, \
             digits, or dashes. Some project IDs also include domain name separated by a colon. \
             IDs must start with a letter and may not end with a dash."
        )
    })
}

/// Jobs and dataset qualifiers allow dashes. A statement that changes the dataset
/// checks for dashes separately after resolution.
fn valid_job_or_dataset_id(id: &str) -> bool {
    id.len() <= 1024
        && id
            .bytes()
            .all(|byte| byte == b'-' || is_identifier_byte(byte))
}

/// BigQuery's error for `job_id` if no job can have it.
pub fn job_id_error(job_id: &str) -> Option<String> {
    (!valid_job_or_dataset_id(job_id)).then(|| {
        format!(
            "Invalid job ID \"{job_id}\". Job IDs must be alphanumeric (plus underscores and \
             dashes) and must be at most 1024 characters long."
        )
    })
}

/// BigQuery's error for the path `names` to an object of `kind`: that it is empty, or that its
/// project or its dataset is one that cannot exist.
pub fn qualifier_error(kind: ObjectKind, names: &[&str]) -> Option<String> {
    if let [name] = names
        && kind != ObjectKind::Dataset
        && !name.contains(['.', ':'])
    {
        return None;
    }
    if let Some(error) = undivided_path_error(kind, names) {
        return Some(error);
    }
    let segments = path_segments(names);
    let (project, dataset) = qualifiers(kind, &segments);
    let project = project.join(".");
    if !project.is_empty()
        && let Some(error) = project_id_error(&project)
    {
        return Some(error);
    }
    (!dataset.iter().copied().all(valid_job_or_dataset_id)).then(|| {
        format!(
            "Invalid dataset ID \"{}\". Dataset IDs must be alphanumeric (plus underscores and \
             dashes) and must be at most 1024 characters long.",
            dataset.join(".")
        )
    })
}

/// BigQuery's error for the path `names` to an object of `kind` in which it finds no project,
/// dataset and name: for one that is empty or has a colon in the wrong place.
pub(crate) fn undivided_path_error(kind: ObjectKind, names: &[&str]) -> Option<String> {
    let segments = path_segments(names);
    if segments.is_empty() {
        return Some(format!("{} name cannot be empty", kind.noun()));
    }
    let (project, dataset) = qualifiers(kind, &segments);
    let project = project.join(".");
    let has_domain = project_domain_and_id(&project).0.contains('.');
    let has_misplaced_colon = dataset.iter().any(|dataset| dataset.contains(':'))
        || kind == ObjectKind::Dataset && !has_domain;
    has_misplaced_colon.then(|| {
        let noun = match kind {
            ObjectKind::Dataset => "Dataset",
            _ => kind.noun(),
        };
        format!(
            "Project name needs to be separated by dot from dataset name, not by colon in {noun} \
             name \"{}\".",
            names.join(".")
        )
    })
}

/// BigQuery's error for the project in the path `names` of a routine, if it cannot exist.
pub(crate) fn routine_project_error(names: &[&str]) -> Option<String> {
    let segments = path_segments(names);
    if segments.len() < 3 {
        return None;
    }
    let (project, _) = qualifiers(ObjectKind::Routine, &segments);
    project_id_error(&project.join("."))
}

/// The error for the name of a table or model that a statement creates or changes, whose
/// project and dataset are valid.
fn changed_table_error(kind: ObjectKind, names: &[&str], role: PathRole) -> Option<String> {
    let segments = path_segments(names);
    if kind == ObjectKind::Table && matches!(&*segments, [.., INFORMATION_SCHEMA, _]) {
        return Some("Invalid table ID: tables within INFORMATION_SCHEMA are reserved.".into());
    }
    table_id_error(segments.last()?).or_else(|| match role {
        PathRole::PoliciesDropped => None,
        _ => dashed_dataset_error(&qualifiers(kind, &segments).1.join(".")),
    })
}

/// BigQuery's error for the ID of a dataset that a statement creates, changes or creates a table
/// in, whose other characters are valid.
fn dashed_dataset_error(id: &str) -> Option<String> {
    id.contains('-').then(|| {
        format!(
            "Invalid dataset ID \"{id}\". Dataset IDs must be alphanumeric (plus underscores) \
             and must be at most 1024 characters long."
        )
    })
}

/// BigQuery's error for the ID of the dataset that is created at the resolved path `name_path`.
pub(crate) fn created_dataset_error(name_path: &[&str]) -> Option<String> {
    let id = *path_segments(name_path).last()?;
    if [INFORMATION_SCHEMA, SESSION_DATASET]
        .iter()
        .any(|reserved| id.eq_ignore_case(reserved))
    {
        return Some(format!("Invalid dataset ID: \"{id}\" is a reserved name."));
    }
    dashed_dataset_error(id)
}

/// BigQuery's error for the ID of the dataset that the resolved path `name_path` names, which it
/// reports once the statement that creates or changes the dataset is analyzed.
pub(crate) fn changed_dataset_error(name_path: &[&str]) -> Option<String> {
    dashed_dataset_error(path_segments(name_path).last()?)
}

/// BigQuery's error for the ID of a table that a statement or a request creates or changes: at
/// most 1024 bytes of letters, marks, numbers, dashes, underscores and spaces.
pub fn table_id_error(id: &str) -> Option<String> {
    if [
        "INFORMATION_SCHEMA",
        "TABLE",
        "__TABLES__",
        "__TABLES_SUMMARY__",
    ]
    .iter()
    .any(|name| id.eq_ignore_case(name))
    {
        return Some(format!("Invalid table ID: \"{id}\" is a reserved name."));
    }
    let is_decorator = |ch| matches!(ch, '$' | '@' | '+' | '%');
    let wildcard_prefix = id
        .strip_suffix('*')
        .filter(|prefix| !prefix.contains(is_decorator));
    let undecorated = wildcard_prefix.unwrap_or(id);
    let is_spelled_well = id.len() <= 1024
        && (undecorated.chars()).all(|ch| is_decorator(ch) || valid_table_id_char(ch));
    if !is_spelled_well {
        return Some(format!("Invalid table ID \"{id}\"."));
    }
    (wildcard_prefix.is_some() || id.contains(is_decorator)).then(|| {
        format!(
            "Invalid table ID \"{id}\". Table IDs must be alphanumeric (plus underscores) and \
             must be at most 1024 characters long. Also, Table decorators cannot be used."
        )
    })
}

/// BigQuery's error for the name of the stored routine that a statement creates at `name_path`,
/// which it reports once the statement is analyzed.
pub(crate) fn created_routine_error(name_path: &[&str]) -> Option<String> {
    let segments = path_segments(name_path);
    let name = *segments.last()?;
    let is_valid = name.len() <= 256 && (name.is_empty() || has_identifier_spelling(name));
    (!is_valid).then(|| {
        format!(
            "Invalid routine name \"{name}\". Routine names must contain only letters, numbers, \
             and underscores, and be at most 256 characters long."
        )
    })
}
