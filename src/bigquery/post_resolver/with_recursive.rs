use super::*;

pub(super) fn with_recursive_nesting_then_set_operation(
    stmt: &r::Statement,
    checking: Checking,
    placed_before_resolution: bool,
) -> Result<()> {
    let mut a_recursive_union_distinct = false;
    let mut a_with_inside_a_recursive_entry = false;
    let mut stack = vec![r::visit::Node::Statement(stmt)];
    let mut recursive_entry_boundary = None;
    while let Some(node) = stack.pop() {
        if recursive_entry_boundary.is_some_and(|boundary| stack.len() < boundary) {
            recursive_entry_boundary = None;
        }
        let inside_recursive_entry = recursive_entry_boundary.is_some();
        match node.as_scan() {
            Some(r::Scan::With(with)) => {
                if with.recursive && !placed_before_resolution {
                    return reject(crate::bigquery::with_recursive::NESTED_WITH_RECURSIVE);
                }
                a_with_inside_a_recursive_entry |= inside_recursive_entry;
                stack.push(r::visit::Node::Scan(&with.query));
                if with.recursive && !inside_recursive_entry && !with.entries.is_empty() {
                    recursive_entry_boundary = Some(stack.len());
                }
                stack.extend(with.entries.iter().rev().map(r::visit::Node::WithEntry));
                continue;
            }
            Some(r::Scan::Recursive(recursive)) => {
                a_recursive_union_distinct |=
                    recursive.op_type == r::RecursiveSetOperationType::UnionDistinct;
            }
            _ => {}
        }
        let children_start = stack.len();
        node.children(&mut stack);
        stack[children_start..].reverse();
    }
    if a_recursive_union_distinct && checking != Checking::ViewBodyOnRead {
        return reject("Only UNION ALL is supported for WITH RECURSIVE.");
    }
    if a_with_inside_a_recursive_entry && checking != Checking::ViewBodyOnRead {
        return reject("WITH is not allowed inside WITH RECURSIVE.");
    }
    Ok(())
}
