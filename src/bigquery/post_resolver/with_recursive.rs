use super::*;

/// Checks each scan before its children. Nested WITH is restricted only inside the entries.
pub(super) fn validate(stmt: &r::Statement, root: AnalysisRoot) -> Result<()> {
    let mut stack = vec![(Node::Statement(stmt), false)];
    let mut children = Vec::new();
    while let Some((node, in_recursive_entry)) = stack.pop() {
        let recursive_with = match node {
            Node::Scan(r::Scan::With(with)) => {
                if with.recursive && root != AnalysisRoot::Statement {
                    reject!("{}", crate::bigquery::with_recursive::NESTED_WITH_RECURSIVE);
                }
                if in_recursive_entry {
                    reject!("WITH is not allowed inside WITH RECURSIVE.");
                }
                with.recursive
            }
            Node::Scan(r::Scan::Recursive(scan))
                if scan.op_type == r::RecursiveSetOperationType::UnionDistinct =>
            {
                reject!("Only UNION ALL is supported for WITH RECURSIVE.");
            }
            _ => false,
        };
        node.children(&mut children);
        stack.extend(children.drain(..).rev().map(|child| {
            let enters_entry = recursive_with && matches!(child, Node::WithEntry(_));
            (child, in_recursive_entry || enters_entry)
        }));
    }
    Ok(())
}
