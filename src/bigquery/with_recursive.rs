use crate::ast;
use crate::ast::visit::Node;
use crate::error::{Error, Result};

pub(crate) const NESTED_WITH_RECURSIVE: &str = "WITH RECURSIVE is only allowed at the top level of \
                                         the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, \
                                         INSERT, EXPORT DATA statements.";

/// Checks that `WITH RECURSIVE` is only at the top level of the statements that may have one, and
/// not in pipe syntax, for the statements whose queries BigQuery checks before it resolves them.
pub(crate) fn check_placement(
    stmt: &ast::Statement,
    src: &str,
    temporary_tables: crate::TemporaryTableHolder,
) -> Result<()> {
    use ast::StatementKind as K;
    if !stmt
        .span
        .text(src)
        .as_bytes()
        .windows(9)
        .any(|word| word.eq_ignore_ascii_case(b"recursive"))
    {
        return Ok(());
    }
    let is_temporary = |scope| scope == ast::CreateScope::Temporary;
    let (checks_queries, top_level) = match &stmt.unhinted().kind {
        K::CreateTable(create)
            if is_temporary(create.scope)
                && temporary_tables == crate::TemporaryTableHolder::None =>
        {
            return Ok(());
        }
        K::CreateFunction(create) if is_temporary(create.scope) => return Ok(()),
        K::CreateTableFunction(create) if is_temporary(create.scope) => return Ok(()),
        K::CreateView(view) if view.kind == ast::ViewKind::Approx => return Ok(()),
        K::Query(query) => (true, Some(&query.query)),
        K::CreateTable(create) => (create.query.is_some(), create.query.as_ref()),
        K::ExportData(export) => (export.query.is_some(), export.query.as_ref()),
        K::CreateView(view) if view.kind == ast::ViewKind::View => {
            (view.query.is_some(), view.query.as_ref())
        }
        K::Insert(insert) => match &insert.source {
            Some(ast::InsertSource::Query(query)) => (true, Some(&**query)),
            _ => (true, None),
        },
        K::CreateView(_)
        | K::CreateFunction(_)
        | K::CreateTableFunction(_)
        | K::CreateProcedure(_)
        | K::Delete(_)
        | K::Update(_)
        | K::Merge(_)
        | K::Assert(_)
        | K::Call(_) => (true, None),
        _ => (false, None),
    };
    let top_level = top_level.map_or_else(Vec::new, parenthesized_chain);
    let message = Node::Statement(stmt)
        .descendants()
        .find_map(|node| match node {
            Node::Query(query)
                if checks_queries
                    && query
                        .with_clause
                        .as_ref()
                        .is_some_and(|with| with.recursive)
                    && !top_level.iter().any(|top| std::ptr::eq(*top, query)) =>
            {
                Some(NESTED_WITH_RECURSIVE)
            }
            Node::PipeOperator(ast::PipeOperator {
                kind: ast::PipeOperatorKind::With(with),
                ..
            }) if with.recursive => Some("WITH RECURSIVE is not supported in pipe syntax."),
            _ => None,
        });
    match message {
        Some(message) => Err(Error::bigquery_restriction(None, message)),
        None => Ok(()),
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
