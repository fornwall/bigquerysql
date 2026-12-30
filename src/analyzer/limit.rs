use super::{Analyzer, Scope, no_columns};
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_limit_offset_scan(
        &mut self,
        input: r::Scan,
        limit_offset: &ast::LimitOffset,
    ) -> Result<r::Scan> {
        let scope = &self.scope_of(no_columns());
        let ast::LimitCount::Expr(limit) = &limit_offset.limit.count else {
            reject!(limit_offset.limit.span, "LIMIT ALL is not supported");
        };
        let limit = self.resolve_limit_operand(limit, scope, "LIMIT")?;
        let offset = limit_offset
            .offset
            .as_ref()
            .map(|o| self.resolve_limit_operand(o, scope, "OFFSET"))
            .transpose()?;
        Ok(limit_offset_scan(input, limit, offset))
    }

    /// Resolves the operand of a clause that takes an integer literal or parameter.
    pub(super) fn resolve_limit_operand(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        clause: &str,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_expr_in("LIMIT OFFSET", expr, scope)?;
        if !is_int64_literal_or_parameter(&resolved) {
            reject!(
                expr.span(),
                "{clause} expects an integer literal or parameter"
            );
        }
        match &resolved {
            r::Expr::Literal {
                value: r::Value::Null,
                ..
            } => reject!(expr.span(), "{clause} must not be null"),
            r::Expr::Literal {
                value: r::Value::Int64(n),
                ..
            } if *n < 0 => reject!(
                expr.span(),
                "{clause} expects a non-negative integer literal or parameter"
            ),
            _ => Ok(resolved),
        }
    }
}

pub(super) fn limit_offset_scan(
    input: r::Scan,
    limit: r::Expr,
    offset: Option<r::Expr>,
) -> r::Scan {
    let column_list = input.column_list().to_vec();
    r::Scan::LimitOffset(Box::new(r::LimitOffsetScan {
        input: r::Spine::new(input),
        limit,
        offset,
        column_list,
    }))
}

pub(super) fn is_int64_literal_or_parameter(expr: &r::Expr) -> bool {
    matches!(expr, r::Expr::Literal { .. } | r::Expr::Parameter { .. }) && *expr.ty() == Type::Int64
}
