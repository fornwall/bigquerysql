use super::*;
use crate::resolved::visit::Node;

pub(super) fn subquery_in_a_join_predicate(stmt: &r::Statement) -> Result<()> {
    let mut walk = Walk::default();
    let mut root = Node::Statement(stmt);
    let mut at = 0;
    loop {
        walk.collect(root);
        if let Some(message) = walk.rejection() {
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
                Node::WithEntry(entry) => {
                    self.queries.push(Node::Scan(&entry.subquery));
                    continue;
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

    fn rejection(&mut self) -> Option<String> {
        let mut stack = std::mem::take(&mut self.stack);
        let message = self
            .predicates
            .iter()
            .find_map(|predicate| predicate.unsupported_kind(&mut stack))
            .or_else(|| {
                self.predicates
                    .iter()
                    .find_map(|predicate| predicate.unmet_dependence(&mut stack))
            });
        self.stack = stack;
        message
    }
}

impl<'a> JoinPredicate<'a> {
    fn unsupported_kind(&self, stack: &mut Vec<Node<'a>>) -> Option<String> {
        self.first_written(stack, |subquery| match subquery.subquery_type {
            r::SubqueryType::Exists => Some(unsupported_kind_rejection("EXISTS")),
            r::SubqueryType::In => Some(unsupported_kind_rejection("IN")),
            r::SubqueryType::Scalar | r::SubqueryType::Array => None,
        })
    }

    fn unmet_dependence(&self, stack: &mut Vec<Node<'a>>) -> Option<String> {
        self.first_written(stack, |subquery| self.dependence_of(subquery).rejection())
    }

    fn first_written(
        &self,
        stack: &mut Vec<Node<'a>>,
        mut rejection: impl FnMut(&'a r::SubqueryExpr) -> Option<String>,
    ) -> Option<String> {
        stack.push(Node::Expr(self.expr));
        while let Some(node) = stack.pop() {
            if let Node::Expr(r::Expr::SubqueryExpr(subquery)) = node {
                if let Some(message) = rejection(subquery) {
                    stack.clear();
                    return Some(message);
                }
                if let Some(in_expr) = &subquery.in_expr {
                    stack.push(Node::Expr(in_expr));
                }
                continue;
            }
            let from = stack.len();
            push_children_except_options(node, stack);
            stack[from..].reverse();
        }
        None
    }

    fn dependence_of(&self, subquery: &r::SubqueryExpr) -> Dependence {
        let mut dependence = Dependence {
            left: false,
            right: false,
            elsewhere: false,
        };
        for parameter in &subquery.parameter_list {
            let side = if holds(self.left, &parameter.column) {
                &mut dependence.left
            } else if holds(self.right, &parameter.column) {
                &mut dependence.right
            } else {
                &mut dependence.elsewhere
            };
            *side = true;
        }
        dependence
    }
}

struct Dependence {
    left: bool,
    right: bool,
    elsewhere: bool,
}

impl Dependence {
    fn rejection(&self) -> Option<String> {
        match (self.left, self.right, self.elsewhere) {
            (false, false, false) => {
                Some("Subquery in join predicate should depend on one of join sides.".to_string())
            }
            (true, false, false) | (false, true, false) => None,
            _ => Some(
                "Subquery in join predicate should only depend on exactly one join side."
                    .to_string(),
            ),
        }
    }
}

fn holds(columns: &[r::ResolvedColumn], column: &r::ResolvedColumn) -> bool {
    columns.iter().any(|held| held.id == column.id)
}

fn unsupported_kind_rejection(kind: &str) -> String {
    format!("{kind} subquery is not supported inside join predicate.")
}
