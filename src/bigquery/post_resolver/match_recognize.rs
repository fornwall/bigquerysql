use super::*;
use crate::resolved::visit::Node;

/// A MATCH_RECOGNIZE that reads another one, except through a `WITH` entry.
pub(super) fn nested(stmt: &r::Statement) -> Result<()> {
    let is_match = |node: &Node<'_>| matches!(node.as_scan(), Some(r::Scan::MatchRecognize(_)));
    let nested = nodes_except_options(Node::Statement(stmt))
        .filter(is_match)
        .any(|outer| {
            nodes_except_options(outer)
                .skip(1)
                .any(|node| is_match(&node))
        });
    reject_if(nested.then(|| "Nested MATCH_RECOGNIZE is not allowed".to_owned()))
}
