use super::{Analyzer, ExprContext, Scope, value};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

#[derive(Clone, Copy)]
pub(super) enum LimitOperandClause {
    Limit,
    Offset,
    AssertRowsModified,
}

impl LimitOperandClause {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Limit => "LIMIT",
            Self::Offset => "OFFSET",
            Self::AssertRowsModified => "ASSERT_ROWS_MODIFIED",
        }
    }
}

const LIMIT_OFFSET_CLAUSE: &str = "LIMIT OFFSET";

impl Analyzer<'_> {
    fn resolve_limit(&mut self, limit: &ast::Limit, scope: &Scope) -> Result<r::Expr> {
        match &limit.expr {
            Some(expr) => self.resolve_limit_operand(expr, scope, LimitOperandClause::Limit),
            None => Err(Error::feature_not_enabled(
                Some(limit.span),
                "LIMIT ALL is not supported",
            )),
        }
    }

    pub(super) fn resolve_limit_offset_scan(
        &mut self,
        input: r::Scan,
        limit_offset: &ast::LimitOffset,
        scope: &Scope,
    ) -> Result<r::Scan> {
        let limit = self.resolve_limit(&limit_offset.limit, scope)?;
        let offset = limit_offset
            .offset
            .as_ref()
            .map(|o| self.resolve_limit_operand(o, scope, LimitOperandClause::Offset))
            .transpose()?;
        let column_list = input.column_list().to_vec();
        Ok(r::Scan::LimitOffset(Box::new(r::LimitOffsetScan {
            is_ordered: input.is_ordered(),
            input: r::ScanSpine::new(input),
            limit,
            offset,
            column_list,
        })))
    }

    pub(super) fn resolve_limit_operand(
        &mut self,
        expr: &ast::Expr,
        scope: &Scope,
        clause: LimitOperandClause,
    ) -> Result<r::Expr> {
        let clause_name = clause.name();
        let resolved = self.in_context(ExprContext::clause(LIMIT_OFFSET_CLAUSE), |analyzer| {
            analyzer.resolve_expr(expr, scope)
        })?;
        if let r::Expr::Cast { ty, .. } = &resolved
            && *ty == Type::Int64
            && let value::Declined::Fold { .. } =
                value::declined_fold_over_literal(&resolved, self.fold_env())?
        {
            return Err(Error::unsupported(format!(
                "`CAST(<literal> AS INT64)` as a {clause_name} operand that bigquerysql cannot \
                 constant-fold (GoogleSQL folds the cast into the literal the clause requires)"
            )));
        }
        let integer_literal_or_parameter = |e: &r::Expr| {
            matches!(e, r::Expr::Literal { .. } | r::Expr::Parameter { .. })
                && matches!(e.ty(), Type::Int64)
        };
        if !integer_literal_or_parameter(&resolved) {
            return Err(Error::invalid_clause_argument(
                Some(expr.span()),
                format!("{clause_name} expects an integer literal or parameter"),
            ));
        }
        non_negative_operand(clause_name, expr.span(), resolved)
    }
}

pub(super) fn non_negative_operand(clause: &str, span: Span, resolved: r::Expr) -> Result<r::Expr> {
    match &resolved {
        r::Expr::Literal {
            value: r::Value::Null,
            ..
        } => Err(Error::invalid_clause_argument(
            Some(span),
            format!("{clause} must not be null"),
        )),
        r::Expr::Literal {
            value: r::Value::Int64(n),
            ..
        } if *n < 0 => Err(Error::invalid_clause_argument(
            Some(span),
            format!("{clause} expects a non-negative integer literal or parameter"),
        )),
        _ => Ok(resolved),
    }
}
