use super::limit::non_negative_operand;
use super::{Analyzer, ExprContext, PartitioningClause, Scope};
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

const TABLESAMPLE_CLAUSE: &str = "TABLESAMPLE clause";
const WEIGHT_PRODUCER: &str = "$sample_weight";
const WEIGHT_ALIAS: &str = "weight";

impl Analyzer<'_> {
    pub(super) fn check_postfix_table_operators(
        &self,
        has_pivot_or_unpivot: bool,
        postfix: &[ast::PostfixTableOperator],
    ) -> Result<()> {
        let invalid = match postfix.first() {
            Some(ast::PostfixTableOperator::MatchRecognize(_)) if has_pivot_or_unpivot => {
                postfix.first()
            }
            _ => postfix.get(1),
        };
        if let Some(invalid) = invalid {
            return Err(Error::invalid_clause(
                Some(invalid.span()),
                "Unsupported combination of table operators. The only allowed combination is \
                 PIVOT/UNPIVOT followed by TABLESAMPLE. ",
            ));
        }
        Ok(())
    }

    pub(super) fn resolve_postfix_table_operators(
        &mut self,
        postfix: &[ast::PostfixTableOperator],
        scan: r::Scan,
        scope: Scope,
    ) -> Result<(r::Scan, Scope)> {
        match postfix.first() {
            None => Ok((scan, scope)),
            Some(ast::PostfixTableOperator::Sample(sample)) => {
                self.resolve_tablesample(sample, scan, scope)
            }
            Some(ast::PostfixTableOperator::MatchRecognize(clause)) => {
                self.resolve_match_recognize(scan, scope, clause)
            }
        }
    }

    pub(in crate::analyzer) fn resolve_tablesample(
        &mut self,
        sample: &ast::SampleClause,
        input: r::Scan,
        mut scope: Scope,
    ) -> Result<(r::Scan, Scope)> {
        let empty = Scope::empty();
        let size = self.in_context(ExprContext::clause(TABLESAMPLE_CLAUSE), |a| {
            a.resolve_expr(&sample.size.value, &empty)
        })?;
        let (size, unit) = match sample.size.unit {
            ast::SampleUnit::Rows => (
                self.validate_sample_integer("ROWS", &sample.size.value, size)?,
                r::SampleUnit::Rows,
            ),
            ast::SampleUnit::Percent => (
                self.validate_sample_percent(&sample.size.value, size)?,
                r::SampleUnit::Percent,
            ),
        };

        let partition_by_list = match &sample.size.partition_by {
            None => Vec::new(),
            Some(partition) => {
                if !sample.method.name.eq_ignore_case("reservoir") {
                    return Err(Error::invalid_clause_argument(
                        Some(partition.span),
                        format!(
                            "The TABLESAMPLE {} method does not support PARTITION BY. Remove \
                             PARTITION BY, or use the TABLESAMPLE RESERVOIR method",
                            sample.method.name
                        ),
                    ));
                }
                if unit != r::SampleUnit::Rows {
                    return Err(Error::invalid_clause_argument(
                        Some(partition.span),
                        "TABLESAMPLE with PERCENT does not support PARTITION BY. Remove PARTITION \
                         BY, or use TABLESAMPLE RESERVOIR with ROWS",
                    ));
                }
                let local_scope = Scope {
                    correlated: None,
                    ..scope.clone()
                };
                self.resolve_partitioning(
                    &partition.exprs,
                    PartitioningClause::PartitionBy,
                    &local_scope,
                )?
            }
        };

        let repeatable_argument = match sample
            .suffix
            .as_ref()
            .and_then(|suffix| suffix.repeatable.as_ref())
        {
            None => None,
            Some(repeatable) => {
                let resolved = self.in_context(ExprContext::clause(TABLESAMPLE_CLAUSE), |a| {
                    a.resolve_expr(&repeatable.value, &empty)
                })?;
                Some(self.validate_sample_integer("REPEATABLE", &repeatable.value, resolved)?)
            }
        };

        let mut column_list = input.column_list().to_vec();
        let weight_column = match sample
            .suffix
            .as_ref()
            .and_then(|suffix| suffix.with_weight.as_ref())
        {
            None => None,
            Some(weight) => {
                let (alias, at) = match &weight.alias {
                    Some(alias) => (alias.name.name.as_str(), alias.span),
                    None => (WEIGHT_ALIAS, weight.span),
                };
                let column = self.new_column(WEIGHT_PRODUCER, alias, Type::Float64);
                column_list.push(column.clone());
                super::array::add_value_table_column(&mut scope, alias, &column, at)?;
                Some(column)
            }
        };

        Ok((
            r::Scan::Sample(Box::new(r::SampleScan {
                input_scan: r::ScanSpine::new(input),
                method: sample.method.name.to_lower(),
                size,
                unit,
                repeatable_argument,
                weight_column,
                partition_by_list,
                column_list,
            })),
            scope,
        ))
    }

    fn validate_sample_integer(
        &self,
        clause: &str,
        ast: &ast::Expr,
        resolved: r::Expr,
    ) -> Result<r::Expr> {
        let literal_or_parameter =
            |expr: &r::Expr| matches!(expr, r::Expr::Literal { .. } | r::Expr::Parameter { .. });
        let integer =
            |ty: &Type| matches!(ty, Type::Int32 | Type::Int64 | Type::Uint32 | Type::Uint64);
        let valid = if resolved.ty() == &Type::Int64
            && let r::Expr::Cast { expr, .. } = &resolved
        {
            literal_or_parameter(expr) && integer(expr.ty())
        } else {
            literal_or_parameter(&resolved) && integer(resolved.ty())
        };
        if !valid {
            return Err(Error::invalid_clause_argument(
                Some(ast.span()),
                format!("{clause} expects an integer literal or parameter"),
            ));
        }

        let resolved = match resolved {
            r::Expr::Literal {
                value,
                has_explicit_type,
                float_literal_id,
                ..
            } => r::Expr::Literal {
                value,
                ty: Type::Int64,
                has_explicit_type,
                float_literal_id,
            },
            expr @ r::Expr::Parameter { .. } if expr.ty() != &Type::Int64 => {
                r::Expr::cast(expr, Type::Int64)
            }
            expr => expr,
        };
        non_negative_operand(clause, ast.span(), resolved)
    }

    fn validate_sample_percent(&self, ast: &ast::Expr, resolved: r::Expr) -> Result<r::Expr> {
        if !matches!(
            resolved,
            r::Expr::Literal { .. } | r::Expr::Parameter { .. }
        ) || !matches!(resolved.ty(), Type::Int64 | Type::Float64)
        {
            return Err(Error::invalid_clause_argument(
                Some(ast.span()),
                "PERCENT expects either a double or an integer literal or parameter",
            ));
        }
        let in_range = match &resolved {
            r::Expr::Literal {
                value: r::Value::Int64(value),
                ..
            } => (0..=100).contains(value),
            r::Expr::Literal {
                value: r::Value::Float64(value),
                ..
            } => (0.0..=100.0).contains(value),
            r::Expr::Literal { .. } => false,
            r::Expr::Parameter { .. } => true,
            _ => unreachable!("node kind checked above"),
        };
        if !in_range {
            return Err(Error::invalid_clause_argument(
                Some(ast.span()),
                "PERCENT value must be in the range [0, 100]",
            ));
        }
        Ok(resolved)
    }
}
