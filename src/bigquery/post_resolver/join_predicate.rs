use super::walk::{CalledFunctions, called_body, entry_read};
use super::*;
use crate::analyzer::free_columns;
use crate::descendants::Descendants;
use crate::resolved::visit::Node;

/// The columns of the two inputs of a join.
pub(super) type Sides<'a> = [&'a [r::ResolvedColumn]; 2];

/// The condition of `node`, if that is a join with one or a `MERGE`.
pub(super) fn join_condition(node: Node<'_>) -> Option<(&r::Expr, Sides<'_>)> {
    match node {
        Node::Scan(r::Scan::Join(join)) => {
            let sides = [join.left.column_list(), join.right.column_list()];
            Some((join.join_expr.as_ref()?, sides))
        }
        Node::MergeStmt(merge) => {
            let sides = [&merge.table_scan.column_list, merge.from_scan.column_list()];
            Some((&merge.merge_expr, sides))
        }
        _ => None,
    }
}

/// BigQuery checks the query of the statement and then those in it, each without the queries that
/// it holds. In each it looks for `EXISTS` and `IN` before it checks the other subqueries.
pub(super) fn subquery_in_a_join_predicate(stmt: &r::Statement) -> Result<()> {
    let mut entries = Vec::new();
    let mut queries = vec![Node::Statement(stmt)];
    let mut at = 0;
    while let Some(&query) = queries.get(at) {
        at += 1;
        let mut checked = Ok(());
        for node in Descendants::new(query, push_children_except_queries) {
            match node {
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
                    queries.push(Node::Scan(&subquery.subquery));
                }
                // BigQuery checks an entry where a query reads it, and a recursive one anyway.
                Node::WithEntry(entry) => {
                    if matches!(entry.subquery, r::Scan::Recursive(_)) {
                        queries.push(Node::Scan(&entry.subquery));
                    }
                    entries.push(entry);
                }
                Node::Scan(r::Scan::WithRef(reference)) => {
                    if let Some(entry) = entry_read(reference, &entries).map(Node::Scan)
                        && (queries.iter()).all(|query| query.address() != entry.address())
                    {
                        queries.push(entry);
                    }
                }
                _ => {}
            }
            let Some((condition, sides)) = join_condition(node) else {
                continue;
            };
            let mut nodes = Descendants::new(Node::Expr(condition), push_children_except_queries);
            while let Some(node) = nodes.next() {
                match node.as_expr() {
                    Some(r::Expr::SubqueryExpr(subquery)) => match subquery.subquery_type {
                        r::SubqueryType::Exists => {
                            reject!("EXISTS subquery is not supported inside join predicate.")
                        }
                        r::SubqueryType::In => {
                            reject!("IN subquery is not supported inside join predicate.")
                        }
                        r::SubqueryType::Scalar | r::SubqueryType::Array => {}
                    },
                    Some(r::Expr::WithExpr(_)) => nodes.skip_children(),
                    _ => {}
                }
                if checked.is_ok() {
                    checked = subquery_of_one_side(node, sides, &entries);
                }
            }
        }
        checked?;
    }
    Ok(())
}

fn push_children_except_queries<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    match node {
        Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
            out.extend(subquery.in_expr.as_deref().map(Node::Expr));
        }
        Node::WithEntry(_) => {}
        _ => push_children_except_options(node, out),
    }
}

/// Checks a subquery in the condition that joins `sides`. BigQuery reads a `WITH` expression as a
/// subquery, and a call to a SQL function as one of the function's body.
fn subquery_of_one_side<'a>(
    node: Node<'a>,
    sides: Sides<'_>,
    entries: &[&'a r::WithEntry],
) -> Result<()> {
    let outer_columns = match node.as_expr() {
        Some(r::Expr::SubqueryExpr(subquery)) => {
            let parameters = subquery.parameter_list.iter();
            Some(parameters.map(|parameter| &parameter.column).collect())
        }
        Some(r::Expr::WithExpr(_)) => Some(free_columns(node)),
        Some(expr) if expr.user_defined_function().is_some() => None,
        _ => return Ok(()),
    };
    if reads_a_table(node, entries) {
        reject!("Unsupported subquery with table in join predicate.");
    }
    let Some(outer_columns) = outer_columns else {
        return Ok(());
    };
    if outer_columns.is_empty() {
        reject!("Subquery in join predicate should depend on one of join sides.");
    }
    let is_of = |side: &[r::ResolvedColumn], id| side.iter().any(|column| column.id == id);
    if !(sides.iter()).any(|side| outer_columns.iter().all(|column| is_of(side, column.id))) {
        reject!("Subquery in join predicate should only depend on exactly one join side.");
    }
    Ok(())
}

/// Whether `node` reads a table, also through a `WITH` entry or the body of a function it calls.
fn reads_a_table<'a>(node: Node<'a>, entries: &[&'a r::WithEntry]) -> bool {
    let mut unread_entries = entries.to_vec();
    let mut functions = CalledFunctions::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node {
            Node::Scan(r::Scan::Table(_)) => return true,
            Node::Scan(r::Scan::With(with)) => {
                unread_entries.extend(&with.entries);
                stack.push(Node::Scan(&with.query));
                continue;
            }
            Node::Scan(r::Scan::WithRef(reference)) => {
                let mut entries = unread_entries.iter();
                let read = entries.rposition(|entry| entry.name == reference.with_query_name);
                stack.extend(read.map(|at| Node::Scan(&unread_entries.remove(at).subquery)));
            }
            Node::Expr(expr) => {
                stack.extend(called_body(expr, &mut functions).into_iter().flatten());
            }
            _ => {}
        }
        push_children_except_options(node, &mut stack);
    }
    false
}
