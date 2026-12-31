use crate::ast;
use crate::ast::visit::Node;
use crate::error::Result;

pub(crate) const NESTED_WITH_RECURSIVE: &str = "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE \
     VIEW, INSERT, EXPORT DATA statements.";

/// Checks that `WITH RECURSIVE` is only at the top level of the statements that may have one, and
/// not in pipe syntax, for the statements whose queries BigQuery checks before it resolves them.
pub(crate) fn check_placement(
    stmt: &ast::Statement,
    src: &str,
    in_script_or_session: bool,
) -> Result<()> {
    use ast::StatementKind as K;
    if !mentions_recursive(stmt.span.text(src)) {
        return Ok(());
    }
    let is_temporary = |scope| scope == ast::CreateScope::Temporary;
    let mut top_level = top_level_query(stmt).map_or_else(Vec::new, parenthesized_chain);
    let checks_queries = match &stmt.unhinted().kind {
        K::CreateTable(create) if is_temporary(create.scope) && !in_script_or_session => {
            return Ok(());
        }
        K::CreateFunction(create) if is_temporary(create.scope) => return Ok(()),
        K::CreateTableFunction(create) if is_temporary(create.scope) => return Ok(()),
        K::CreateView(view) if view.kind == ast::ViewKind::Approx => return Ok(()),
        K::CreateView(view) if view.kind == ast::ViewKind::Materialized => {
            top_level.clear();
            true
        }
        K::CreateModel(_) => {
            top_level.clear();
            true
        }
        K::CreateTable(_) | K::ExportData(_) | K::CreateView(_) => !top_level.is_empty(),
        K::Query(_)
        | K::Insert(_)
        | K::CreateFunction(_)
        | K::CreateTableFunction(_)
        | K::CreateProcedure(_)
        | K::Delete(_)
        | K::Update(_)
        | K::Merge(_)
        | K::Assert(_)
        | K::Call(_) => true,
        _ => false,
    };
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
        Some(message) => reject!("{message}"),
        None => Ok(()),
    }
}

fn mentions_recursive(sql: &str) -> bool {
    let is_v = |byte: &u8| byte | 0x20 == b'v';
    // Without an early exit, the search for a rare letter is compiled to vector instructions.
    let has_v = (sql.as_bytes().iter()).fold(false, |found, byte| found | is_v(byte));
    let is_start = |start: &[u8; 7]| start.eq_ignore_ascii_case(b"recursi");
    has_v && (sql.as_bytes().split(is_v)).any(|part| part.last_chunk().is_some_and(is_start))
}

/// The query whose rows `statement` returns or stores.
pub(crate) fn top_level_query(statement: &ast::Statement) -> Option<&ast::Query> {
    use ast::StatementKind as K;
    match &statement.unhinted().kind {
        K::Query(query) => Some(&query.query),
        K::CreateTable(create) => create.query.as_ref(),
        K::ExportData(export) => Some(&export.query),
        K::CreateView(view) => view.source.query(),
        K::CreateModel(model) => model.query.as_ref(),
        K::Insert(insert) => match &insert.source {
            ast::InsertSource::Query(query) => Some(&**query),
            ast::InsertSource::Values(_) => None,
        },
        _ => None,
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
