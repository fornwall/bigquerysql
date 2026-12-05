use crate::error::{Error, Result};
use crate::resolved as r;
use crate::resolved::visit::Node;

pub(super) fn merge_clause_subqueries(stmt: &r::Statement) -> Result<()> {
    let r::Statement::Merge(merge) = stmt else {
        return Ok(());
    };
    for clause in &merge.when_clause_list {
        if let Some(condition) = &clause.match_expr {
            reject_correlated(Node::Expr(condition), "WHEN")?;
        }
        match clause.action_type {
            r::MergeActionType::Update => {
                for item in &clause.update_item_list {
                    reject_correlated(Node::DmlValue(&item.set_value), "UPDATE")?;
                }
            }
            r::MergeActionType::Insert => {
                if let Some(row) = &clause.insert_row {
                    reject_correlated(Node::InsertRow(row), "INSERT")?;
                }
            }
            r::MergeActionType::Delete => {}
        }
    }
    Ok(())
}

fn reject_correlated(root: Node<'_>, clause: &str) -> Result<()> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if let Node::Expr(r::Expr::SubqueryExpr(subquery)) = node
            && !subquery.parameter_list.is_empty()
        {
            return Err(Error::product_restriction(
                None,
                format!("Correlated Subquery is unsupported in {clause} clause."),
            ));
        }
        node.children(&mut stack);
    }
    Ok(())
}
