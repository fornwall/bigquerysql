use super::{Analyzer, Scope, no_columns, value};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_limit_offset_scan(
        &mut self,
        input: r::Scan,
        limit_offset: &ast::LimitOffset,
    ) -> Result<r::Scan> {
        let scope = &self.scope_of(no_columns());
        let Some(limit) = &limit_offset.limit.expr else {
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

    pub(super) fn resolve_limit_operand(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        clause: &str,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_expr_in("LIMIT OFFSET", expr, scope)?;
        if let r::Expr::Cast { ty, .. } = &resolved
            && *ty == Type::Int64
            && value::unfoldable_cast_over_literal(&resolved, self.fold_env())?.is_some()
        {
            return Err(Error::unsupported(format!(
                "`CAST(<literal> AS INT64)` as a {clause} operand that bigquerysql cannot \
                 constant-fold (GoogleSQL folds the cast into the literal the clause requires)"
            )));
        }
        if !is_int64_literal_or_parameter(&resolved) {
            reject!(
                expr.span(),
                "{clause} expects an integer literal or parameter"
            );
        }
        non_negative_operand(clause, expr.span(), resolved)
    }
}

pub(super) fn limit_offset_scan(
    input: r::Scan,
    limit: r::Expr,
    offset: Option<r::Expr>,
) -> r::Scan {
    let column_list = input.column_list().to_vec();
    r::Scan::LimitOffset(Box::new(r::LimitOffsetScan {
        is_ordered: input.is_ordered(),
        input: r::ScanSpine::new(input),
        limit,
        offset,
        column_list,
    }))
}

pub(super) fn is_int64_literal_or_parameter(expr: &r::Expr) -> bool {
    matches!(expr, r::Expr::Literal { .. } | r::Expr::Parameter { .. }) && *expr.ty() == Type::Int64
}

pub(super) fn non_negative_operand(clause: &str, span: Span, resolved: r::Expr) -> Result<r::Expr> {
    match &resolved {
        r::Expr::Literal {
            value: r::Value::Null,
            ..
        } => Err(invalid!(span, "{clause} must not be null")),
        r::Expr::Literal {
            value: r::Value::Int64(n),
            ..
        } if *n < 0 => Err(invalid!(
            span,
            "{clause} expects a non-negative integer literal or parameter"
        )),
        _ => Ok(resolved),
    }
}
