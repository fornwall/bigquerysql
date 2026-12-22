use super::walk::{CalledFunctions, called_body};
use super::*;
use crate::analyzer::free_columns;
use crate::resolved::visit::Node;
use std::collections::HashMap;

pub(super) fn subquery_in_a_join_predicate(stmt: &r::Statement) -> Result<()> {
    let mut walk = Walk::default();
    let mut root = Node::Statement(stmt);
    let mut at = 0;
    loop {
        walk.collect(root);
        if let Some(message) = walk.error() {
            return reject(message);
        }
        let Some(next) = walk.queries.get(at) else {
            return Ok(());
        };
        root = *next;
        at += 1;
    }
}

struct JoinPredicate<'a> {
    expr: &'a r::Expr,
    left: &'a [r::ResolvedColumn],
    right: &'a [r::ResolvedColumn],
}

#[derive(Default)]
struct Walk<'a> {
    queries: Vec<Node<'a>>,
    with_entries: HashMap<&'a str, Node<'a>>,
    unread_entries: HashMap<&'a str, Node<'a>>,
    predicates: Vec<JoinPredicate<'a>>,
    stack: Vec<Node<'a>>,
}

impl<'a> Walk<'a> {
    fn collect(&mut self, root: Node<'a>) {
        self.predicates.clear();
        self.stack.push(root);
        while let Some(node) = self.stack.pop() {
            match node {
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
                    self.queries.push(Node::Scan(&subquery.subquery));
                    if let Some(in_expr) = &subquery.in_expr {
                        self.stack.push(Node::Expr(in_expr));
                    }
                    continue;
                }
                // BigQuery checks an entry where a query reads it, and a recursive one anyway.
                Node::WithEntry(entry) => {
                    let query = Node::Scan(&entry.subquery);
                    if matches!(entry.subquery, r::Scan::Recursive(_)) {
                        self.queries.push(query);
                    } else {
                        self.unread_entries.insert(&entry.name, query);
                    }
                    self.with_entries.insert(&entry.name, query);
                    continue;
                }
                Node::Scan(r::Scan::WithRef(reference)) => {
                    let name = reference.with_query_name.as_str();
                    self.queries.extend(self.unread_entries.remove(name));
                }
                Node::Scan(r::Scan::Join(join)) => {
                    if let Some(expr) = &join.join_expr {
                        self.predicates.push(JoinPredicate {
                            expr,
                            left: join.left.column_list(),
                            right: join.right.column_list(),
                        });
                    }
                }
                Node::MergeStmt(merge) => self.predicates.push(JoinPredicate {
                    expr: &merge.merge_expr,
                    left: &merge.table_scan.column_list,
                    right: merge.from_scan.column_list(),
                }),
                _ => {}
            }
            let from = self.stack.len();
            push_children_except_options(node, &mut self.stack);
            self.stack[from..].reverse();
        }
    }

    fn error(&mut self) -> Option<String> {
        let mut stack = std::mem::take(&mut self.stack);
        let message = self
            .predicates
            .iter()
            .find_map(|predicate| predicate.unsupported_kind(&mut stack))
            .or_else(|| {
                self.predicates.iter().find_map(|predicate| {
                    predicate.unsupported_subquery(&self.with_entries, &mut stack)
                })
            });
        self.stack = stack;
        message
    }
}

impl<'a> JoinPredicate<'a> {
    fn unsupported_kind(&self, stack: &mut Vec<Node<'a>>) -> Option<String> {
        self.first_error(stack, |node| {
            let kind = match node.as_expr() {
                Some(r::Expr::SubqueryExpr(subquery)) => match subquery.subquery_type {
                    r::SubqueryType::Exists => "EXISTS",
                    r::SubqueryType::In => "IN",
                    r::SubqueryType::Scalar | r::SubqueryType::Array => return None,
                },
                _ => return None,
            };
            Some(format!(
                "{kind} subquery is not supported inside join predicate."
            ))
        })
    }

    /// BigQuery reads a `WITH` expression as a subquery, and a call to a SQL function as one of the
    /// function's body.
    fn unsupported_subquery(
        &self,
        with_entries: &HashMap<&'a str, Node<'a>>,
        stack: &mut Vec<Node<'a>>,
    ) -> Option<String> {
        self.first_error(stack, |node| {
            let expr = node.as_expr()?;
            let parameters = match expr {
                r::Expr::SubqueryExpr(subquery) => {
                    let parameters = subquery.parameter_list.iter();
                    Some(parameters.map(|parameter| &parameter.column).collect())
                }
                r::Expr::WithExpr(_) => Some(free_columns(node)),
                _ => {
                    expr.user_defined_function()?;
                    None
                }
            };
            if reads_a_table(node, with_entries) {
                return Some("Unsupported subquery with table in join predicate.".to_owned());
            }
            let parameters = parameters?;
            if parameters.is_empty() {
                return Some(
                    "Subquery in join predicate should depend on one of join sides.".to_owned(),
                );
            }
            let depends_only_on = |side: &[r::ResolvedColumn]| {
                parameters
                    .iter()
                    .all(|parameter| side.iter().any(|column| column.id == parameter.id))
            };
            (!depends_only_on(self.left) && !depends_only_on(self.right)).then(|| {
                "Subquery in join predicate should only depend on exactly one join side.".to_owned()
            })
        })
    }

    /// The first error of `error` on the predicate's nodes outside its subqueries.
    fn first_error(
        &self,
        stack: &mut Vec<Node<'a>>,
        mut error: impl FnMut(Node<'a>) -> Option<String>,
    ) -> Option<String> {
        stack.push(Node::Expr(self.expr));
        while let Some(node) = stack.pop() {
            if let Some(message) = error(node) {
                stack.clear();
                return Some(message);
            }
            match node {
                Node::Expr(r::Expr::SubqueryExpr(subquery)) => {
                    stack.extend(subquery.in_expr.as_deref().map(Node::Expr));
                }
                Node::Expr(r::Expr::WithExpr(_)) => {}
                _ => {
                    let from = stack.len();
                    push_children_except_options(node, stack);
                    stack[from..].reverse();
                }
            }
        }
        None
    }
}

/// Whether `node` reads a table, also through a `WITH` entry or the body of a function it calls.
fn reads_a_table<'a>(node: Node<'a>, with_entries: &HashMap<&'a str, Node<'a>>) -> bool {
    let mut with_entries = with_entries.clone();
    let mut functions = CalledFunctions::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node {
            Node::Scan(r::Scan::Table(_)) => return true,
            Node::Scan(r::Scan::With(with)) => {
                for entry in &with.entries {
                    with_entries.insert(&entry.name, Node::Scan(&entry.subquery));
                }
                stack.push(Node::Scan(&with.query));
                continue;
            }
            Node::Scan(r::Scan::WithRef(reference)) => {
                stack.extend(with_entries.remove(reference.with_query_name.as_str()));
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
