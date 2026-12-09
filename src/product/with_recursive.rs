use crate::ast;
use crate::ast::visit::Node;
use crate::error::{Error, Result};

pub(crate) const NESTED_WITH_RECURSIVE: &str = "WITH RECURSIVE is only allowed at the top level of \
                                         the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, \
                                         INSERT, EXPORT DATA statements.";

pub(crate) const PIPE_WITH_RECURSIVE_IS_NOT_SUPPORTED: &str =
    "WITH RECURSIVE is not supported in pipe syntax.";

pub(crate) fn with_recursive_rejected_before_resolution(
    stmt: &ast::Statement,
    src: &str,
    temporary_tables: crate::service::session::TemporaryTableHolder,
) -> Result<()> {
    let written = stmt.span.text(src).as_bytes();
    if !written
        .windows(9)
        .any(|word| word.eq_ignore_ascii_case(b"recursive"))
    {
        return Ok(());
    }
    let placement = Placement::of(stmt, temporary_tables);
    let top_level = match placement.nesting {
        Nesting::AtTheTopOf(query) => parenthesized_chain(query),
        Nesting::Nowhere | Nesting::Unchecked => Vec::new(),
    };
    let rejection = Node::Statement(stmt)
        .descendants()
        .find_map(|node| match node {
            Node::Query(query)
                if query
                    .with_clause
                    .as_ref()
                    .is_some_and(|with| with.recursive)
                    && placement.rejects_a_with_recursive_heading(query, &top_level) =>
            {
                Some(NESTED_WITH_RECURSIVE)
            }
            Node::PipeOperator(ast::PipeOperator {
                kind: ast::PipeOperatorKind::With(with),
                ..
            }) if with.recursive && placement.rejects_a_pipe_with_recursive => {
                Some(PIPE_WITH_RECURSIVE_IS_NOT_SUPPORTED)
            }
            _ => None,
        });
    match rejection {
        Some(sentence) => Err(Error::product_restriction(None, sentence)),
        None => Ok(()),
    }
}

enum Nesting<'a> {
    AtTheTopOf(&'a ast::Query),
    Nowhere,
    Unchecked,
}

struct Placement<'a> {
    nesting: Nesting<'a>,
    rejects_a_pipe_with_recursive: bool,
}

impl<'a> Placement<'a> {
    fn of(
        stmt: &'a ast::Statement,
        temporary_tables: crate::service::session::TemporaryTableHolder,
    ) -> Self {
        use ast::StatementKind as K;
        let (nesting, rejects_a_pipe_with_recursive) = match &stmt.kind {
            K::Hinted(hinted) => return Placement::of(&hinted.statement, temporary_tables),
            K::Query(query) => (Nesting::AtTheTopOf(&query.query), true),
            K::CreateTable(create)
                if create.scope == ast::CreateScope::Temporary
                    && temporary_tables
                        == crate::service::session::TemporaryTableHolder::NoneForALoneStatement =>
            {
                (Nesting::Unchecked, false)
            }
            K::CreateTable(create) => (Nesting::at_the_top_of(create.query.as_ref()), true),
            K::ExportData(export) => (Nesting::at_the_top_of(export.query.as_ref()), true),
            K::CreateView(view) => match view.kind {
                ast::ViewKind::View => (Nesting::at_the_top_of(view.query.as_ref()), true),
                ast::ViewKind::Materialized => (Nesting::Nowhere, true),
                ast::ViewKind::Approx => (Nesting::Unchecked, false),
            },
            K::Insert(insert) => match &insert.source {
                Some(ast::InsertSource::Query(query)) => (Nesting::AtTheTopOf(query), true),
                Some(ast::InsertSource::Values(_)) | None => (Nesting::Nowhere, true),
            },
            K::CreateFunction(create) if create.scope == ast::CreateScope::Temporary => {
                (Nesting::Unchecked, false)
            }
            K::CreateTableFunction(create) if create.scope == ast::CreateScope::Temporary => {
                (Nesting::Unchecked, false)
            }
            K::CreateFunction(_)
            | K::CreateTableFunction(_)
            | K::CreateProcedure(_)
            | K::Delete(_)
            | K::Update(_)
            | K::Merge(_)
            | K::Assert(_)
            | K::Call(_) => (Nesting::Nowhere, true),
            K::Subpipeline(_)
            | K::CreateExternalTable(_)
            | K::CreateLiveTable(_)
            | K::CreateSnapshotTable(_)
            | K::CreateSnapshot(_)
            | K::CreateIndex(_)
            | K::CreateModel(_)
            | K::CreateSchema(_)
            | K::CreateExternalSchema(_)
            | K::CreateDatabase(_)
            | K::CreateConnection(_)
            | K::CreateSequence(_)
            | K::CreateConstant(_)
            | K::CreatePropertyGraph(_)
            | K::CreatePropertyGraphType(_)
            | K::CreateRowAccessPolicy(_)
            | K::CreatePrivilegeRestriction(_)
            | K::CreateEntity(_)
            | K::Drop(_)
            | K::DropObject(_)
            | K::DropRowAccessPolicy(_)
            | K::DropAllRowAccessPolicies(_)
            | K::Undrop(_)
            | K::DropPrivilegeRestriction(_)
            | K::Grant(_)
            | K::Revoke(_)
            | K::DropEntity(_)
            | K::Alter(_)
            | K::AlterIndex(_)
            | K::AlterEntity(_)
            | K::AlterRowAccessPolicy(_)
            | K::AlterPrivilegeRestriction(_)
            | K::AlterAllRowAccessPolicies(_)
            | K::Truncate(_)
            | K::Begin(_)
            | K::StartBatch(_)
            | K::RunBatch(_)
            | K::AbortBatch(_)
            | K::SetTransaction(_)
            | K::SingleAssignment(_)
            | K::ParameterAssignment(_)
            | K::SystemVariableAssignment(_)
            | K::AssignmentFromStruct(_)
            | K::Commit(_)
            | K::Rollback(_)
            | K::ExecuteImmediate(_)
            | K::Import(_)
            | K::Module(_)
            | K::ExportModel(_)
            | K::ExportMetadata(_)
            | K::Describe(_)
            | K::Show(_)
            | K::Rename(_)
            | K::DefineTable(_)
            | K::Analyze(_)
            | K::Explain(_)
            | K::CloneData(_)
            | K::LoadData(_)
            | K::BeginEndBlock(_)
            | K::If(_)
            | K::Case(_)
            | K::While(_)
            | K::Repeat(_)
            | K::ForIn(_)
            | K::VariableDeclaration(_)
            | K::Break(_)
            | K::Continue(_)
            | K::Return(_)
            | K::Raise(_) => (Nesting::Unchecked, true),
        };
        Placement {
            nesting,
            rejects_a_pipe_with_recursive,
        }
    }

    fn rejects_a_with_recursive_heading(
        &self,
        query: &ast::Query,
        top_level: &[&ast::Query],
    ) -> bool {
        match self.nesting {
            Nesting::AtTheTopOf(_) => !top_level.iter().any(|top| std::ptr::eq(*top, query)),
            Nesting::Nowhere => true,
            Nesting::Unchecked => false,
        }
    }
}

impl<'a> Nesting<'a> {
    fn at_the_top_of(query: Option<&'a ast::Query>) -> Self {
        query.map_or(Nesting::Unchecked, Nesting::AtTheTopOf)
    }
}

fn parenthesized_chain(mut query: &ast::Query) -> Vec<&ast::Query> {
    let mut chain = vec![query];
    while let ast::QueryBody::Primary(ast::QueryPrimary::Parenthesized(inner)) = &query.body {
        query = &inner.query;
        chain.push(query);
    }
    chain
}
