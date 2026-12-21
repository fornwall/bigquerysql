//! Drops the chains an expression can repeat without bound, such as `a + b + c` or `x.f.g`,
//! in a loop instead of by recursion, and tells [`Spine`](crate::spine::Spine) where they run.

use super::Expr;
use crate::spine::SpineNode;

impl Drop for Expr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.detach_children(&mut stack);
        while let Some(mut node) = stack.pop() {
            node.detach_children(&mut stack);
        }
    }
}

impl SpineNode for Expr {
    fn spine_child(&self) -> Option<&Expr> {
        match self {
            Expr::Unary { operand: child, .. }
            | Expr::Binary { left: child, .. }
            | Expr::BitwiseShift { left: child, .. }
            | Expr::GraphIsLabeled { expr: child, .. }
            | Expr::ArrayElement { array: child, .. }
            | Expr::CastOperator { operand: child, .. }
            | Expr::DotIdentifier { expr: child, .. }
            | Expr::DotGeneralizedField { expr: child, .. }
            | Expr::BracedConstructorExtendedExpr { expr: child, .. } => Some(child),
            Expr::FunctionCall { chained_base, .. } => chained_base.as_deref(),
            _ => None,
        }
    }
}
