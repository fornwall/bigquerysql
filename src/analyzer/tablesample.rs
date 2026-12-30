use super::{Analyzer, Scope};
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::Result;
use crate::resolved as r;
use crate::types::Type;

const WEIGHT_PRODUCER: &str = "$sample_weight";
const WEIGHT_ALIAS: &str = "weight";

impl Analyzer<'_> {
    pub(crate) fn resolve_tablesample(
        &mut self,
        sample: &ast::SampleClause,
        input: r::Scan,
        mut scope: Scope,
    ) -> Result<(r::Scan, Scope)> {
        let empty = Scope::default();
        let unit = sample.size.unit;
        let size = match unit {
            ast::SampleUnit::Rows => {
                self.resolve_limit_operand(&sample.size.value, &empty, "ROWS")?
            }
            ast::SampleUnit::Percent => self.resolve_sample_percent(&sample.size.value)?,
        };

        if let Some(partition) = &sample.size.partition_by {
            if !sample.method.name.eq_ignore_case("reservoir") {
                reject!(
                    partition.span,
                    "The TABLESAMPLE {} method does not support PARTITION BY. Remove PARTITION \
                     BY, or use the TABLESAMPLE RESERVOIR method",
                    sample.method.name
                );
            }
            if unit != ast::SampleUnit::Rows {
                reject!(
                    partition.span,
                    "TABLESAMPLE with PERCENT does not support PARTITION BY. Remove PARTITION BY, \
                     or use TABLESAMPLE RESERVOIR with ROWS"
                );
            }
            let local_scope = Scope {
                correlated: None,
                ..scope.clone()
            };
            self.resolve_partitioning(&partition.exprs, "PARTITION BY", &local_scope)?;
        }

        let suffix = sample.suffix.as_ref();
        let repeatable_argument = suffix
            .and_then(|suffix| suffix.repeatable.as_ref())
            .map(|repeatable| self.resolve_limit_operand(&repeatable.expr, &empty, "REPEATABLE"))
            .transpose()?;

        let mut column_list = input.column_list().to_vec();
        let weight_column = match suffix.and_then(|suffix| suffix.with_weight.as_ref()) {
            None => None,
            Some(weight) => {
                let (alias, at) = match &weight.alias {
                    Some(alias) => (alias.name.as_str(), alias.span),
                    None => (WEIGHT_ALIAS, weight.span),
                };
                let column = self.new_column(WEIGHT_PRODUCER, alias, Type::Float64);
                column_list.push(column.clone());
                super::array::add_value_table_column(&mut scope, &column, at)?;
                Some(column)
            }
        };

        Ok((
            r::Scan::Sample(Box::new(r::SampleScan {
                input_scan: r::Spine::new(input),
                method: sample.method.name.to_lower(),
                size,
                unit,
                repeatable_argument,
                weight_column,
                column_list,
            })),
            scope,
        ))
    }

    fn resolve_sample_percent(&mut self, size: &ast::Expr) -> Result<r::Expr> {
        let resolved = self.resolve_expr_in("TABLESAMPLE clause", size, &Scope::default())?;
        let in_range = match &resolved {
            r::Expr::Literal {
                value: r::Value::Int64(value),
                ..
            } => (0..=100).contains(value),
            r::Expr::Literal {
                value: r::Value::Float64(value),
                ..
            } => (0.0..=100.0).contains(value),
            r::Expr::Parameter {
                ty: Type::Int64 | Type::Float64,
                ..
            } => true,
            _ => reject!(
                size.span(),
                "PERCENT expects either a double or an integer literal or parameter"
            ),
        };
        if !in_range {
            reject!(size.span(), "PERCENT value must be in the range [0, 100]");
        }
        Ok(resolved)
    }
}
