//! Generated columns: identity columns, and those with an expression. BigQuery resolves the
//! expression, and then supports only a call of `AI.EMBED`.

use super::types::CoercionMode;
use super::{Analyzer, NamedColumn, Scope};
use crate::ast::{self, visit::Visitable as _};
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{AnalysisKind, Error, Result};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;

const CLAUSE: &str = "computed column expression";

impl Analyzer<'_> {
    /// Resolves the columns of `columns` that `resolved` has no definition of yet, which are
    /// generated ones. A generated column may read one that is declared after it.
    pub(super) fn resolve_generated_columns(
        &mut self,
        columns: &[&ast::ColumnDefinition],
        resolved: &mut [Option<r::ColumnDefinition>],
        table_name: &str,
        option_target: OptionTarget,
    ) -> Result<()> {
        let mut scope = Scope::default();
        let named = |definition: &r::ColumnDefinition| {
            NamedColumn::explicit(definition.name.as_str(), definition.column.clone())
        };
        Rc::make_mut(&mut scope.columns).extend(resolved.iter().flatten().map(named));
        for first in 0..columns.len() {
            // Each column but the first is one that the column before it reads.
            let mut pending = vec![first];
            while let Some(&at) = pending.last() {
                if resolved[at].is_some() {
                    pending.pop();
                    continue;
                }
                let column = columns[at];
                let mut others = resolved.iter().flatten();
                if let Some(ast::ColumnInfo::Generated(generated)) = column.schema.info.as_deref()
                    && matches!(generated.value, ast::GeneratedColumnValue::Identity(_))
                    && let Some(other) = others.find(|column| column.identity.is_some())
                {
                    return Err(Error::invalid_clause(
                        Some(column.span),
                        format!(
                            "A table can have at most one identity column; column {} is already \
                             specified as an identity column",
                            other.name
                        ),
                    ));
                }
                match self.resolve_column_definition(column, table_name, &scope, option_target) {
                    Ok(definition) => {
                        Rc::make_mut(&mut scope.columns).push(named(&definition));
                        resolved[at] = Some(definition);
                    }
                    Err(error) => {
                        let read = name_at(column, &error)
                            .and_then(|name| columns.iter().position(|c| c.name.name == name))
                            .filter(|&read| resolved[read].is_none());
                        match read {
                            None => return Err(error),
                            Some(read) if pending.contains(&read) => {
                                let pending: Vec<_> =
                                    pending.iter().map(|&at| columns[at]).collect();
                                return Err(recursive_columns(&pending));
                            }
                            Some(read) => pending.push(read),
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn resolve_generated_expression(
        &mut self,
        generated: &ast::GeneratedColumnInfo,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let expr = match &generated.value {
            ast::GeneratedColumnValue::Expr(expr) => expr,
            ast::GeneratedColumnValue::Identity(identity) => {
                return Err(Error::invalid_clause(
                    Some(identity.span),
                    "An identity column must have an explicit type",
                ));
            }
        };
        self.enclosed(
            |enclosing| enclosing.stored_column = generated.stored_mode == ast::StoredMode::Stored,
            |analyzer| analyzer.resolve_expr_in_clause(CLAUSE, expr, scope),
        )
    }

    /// Resolves the clause of an identity column, and returns the error for what BigQuery does not
    /// support in it. `ty` is the column's type, or `None` for a column that `IF EXISTS` lets be
    /// missing; `is_if_exists` tells whether that is the column's own.
    pub(super) fn resolve_identity(
        &mut self,
        generated_mode: ast::GeneratedMode,
        identity: &ast::IdentityColumnInfo,
        ty: Option<&Type>,
        is_if_exists: bool,
    ) -> Result<(r::IdentityColumn, Option<&'static str>)> {
        if ty.is_some_and(|ty| *ty != Type::Int64) {
            return Err(Error::type_mismatch(
                Some(identity.span),
                "Identity columns must have an integer type",
            ));
        }
        let mut value = |clause: &str, expr: Option<&ast::Expr>, default: i64| {
            let Some(expr) = expr else {
                return Ok(default);
            };
            let mut value =
                self.resolve_expr_in_clause("IDENTITY clause", expr, &Scope::default())?;
            if let Some(ty) = ty {
                value = self.coerce_expr_to_type(
                    value,
                    ty,
                    CoercionMode::ImplicitAssignment,
                    Some(expr.span()),
                    AnalysisKind::TypeMismatch,
                    &|target, actual| {
                        format!(
                            "{clause} value has type {actual} which cannot be assigned to an \
                             identity column with type {target}"
                        )
                    },
                )?;
            }
            match value {
                r::Expr::Literal {
                    value: r::Value::Int64(value),
                    ..
                } => Ok(value),
                _ => Err(Error::type_mismatch(
                    Some(expr.span()),
                    "Identity column attributes must be an integer value",
                )),
            }
        };
        let (max_default, min_default) = if ty.is_some() {
            (i64::MAX, i64::MIN)
        } else {
            (1, 1)
        };
        let start_with = identity.start_with.as_ref().map(|clause| &clause.value);
        let start_with = value("START WITH", start_with, 1)?;
        let increment_clause = identity.increment_by.as_ref();
        let increment_by = value(
            "INCREMENT BY",
            increment_clause.map(|clause| &clause.value),
            1,
        )?;
        let max = identity.max_value.as_ref().map(|clause| &clause.value);
        let max = value("MAXVALUE", max, max_default)?;
        let min = identity.min_value.as_ref().map(|clause| &clause.value);
        let min = value("MINVALUE", min, min_default)?;
        for (is_beyond, limit, name, relation) in [
            (start_with < min, min, "MINVALUE", "greater"),
            (start_with > max, max, "MAXVALUE", "less"),
        ] {
            if is_beyond {
                return Err(Error::invalid_clause(
                    Some(identity.span),
                    format!(
                        "Invalid START WITH value {start_with} and {name} value {limit}; START \
                         WITH must be {relation} than or equal to {name}"
                    ),
                ));
            }
        }
        if increment_by == 0 {
            return Err(Error::invalid_clause(
                increment_clause.map(|clause| clause.span),
                "INCREMENT BY cannot be 0",
            ));
        }
        let has_limit =
            |limit, default, unlimited| limit != unlimited && !(is_if_exists && limit == default);
        let unsupported = if has_limit(max, max_default, i64::MAX) {
            Some("MAXVALUE for identity columns is not supported")
        } else if has_limit(min, min_default, i64::MIN) {
            Some("MINVALUE for identity columns is not supported")
        } else {
            identity
                .is_cycling
                .then_some("Cycling is not supported for identity columns")
        };
        let identity = r::IdentityColumn {
            generated_mode,
            start_with,
            increment_by,
        };
        Ok((identity, unsupported))
    }

    /// The error BigQuery gives for a generated column whose expression resolves. `declared` is
    /// the column's type, unless it is that of the expression, with its annotations.
    pub(super) fn generated_column_error(
        &mut self,
        generated: &ast::GeneratedColumnInfo,
        declared: Option<(&Type, Option<&r::ColumnAnnotations>)>,
        scope: &Scope,
    ) -> Result<&'static str> {
        let mut expression = self.resolve_generated_expression(generated, scope)?;
        if let r::Expr::FunctionCall { function, .. } = &expression
            && *function == Function::Builtin(BuiltinFunction::AiEmbed)
        {
            return Err(Error::unsupported("a column generated by AI.EMBED"));
        }
        let casts_to_annotations = if let Some((ty, annotations)) = declared {
            expression = self.coerce_expr_to_type(
                expression,
                ty,
                CoercionMode::ImplicitAssignment,
                Some(generated.value.span()),
                AnalysisKind::TypeMismatch,
                &|target, actual| {
                    format!(
                        "Generated column expression has type {actual} which cannot be assigned \
                         to column type {target}"
                    )
                },
            )?;
            let collation =
                annotations.map_or_default(|column| column.collation_name.clone().into_collation());
            annotations.is_some_and(|column| column.type_parameters.is_specified())
                || !matches!(expression, r::Expr::MakeStruct { .. })
                    && expression.value_collation() != collation
        } else {
            false
        };
        Ok(
            if casts_to_annotations || matches!(expression, r::Expr::Cast { .. }) {
                "Generated embedding column must be of type STRUCT<result ARRAY<FLOAT64>, status \
                 STRING>. The fields cannot be renamed."
            } else {
                "Unsupported generated column expression."
            },
        )
    }
}

/// The first name of the path in the expression of `column` that `error` is about.
fn name_at<'a>(column: &'a ast::ColumnDefinition, error: &Error) -> Option<&'a str> {
    let at = error.span()?.start;
    column.descendants().find_map(|node| match node.as_expr() {
        Some(ast::Expr::Path(path)) if path.span.start == at => Some(path.names[0].name.as_str()),
        _ => None,
    })
}

/// The error for `columns`, each of which reads the next, where the last reads one of them.
fn recursive_columns(columns: &[&ast::ColumnDefinition]) -> Error {
    let names: Vec<_> = columns.iter().map(|column| column.name.as_str()).collect();
    let message = match &names[..] {
        [only] => format!("The column {only} is recursive"),
        _ => format!(
            "Recursive dependencies detected when resolving column {}, which include objects ({})",
            names[0],
            names.join(", "),
        ),
    };
    Error::invalid_clause(Some(columns[0].span), message)
}
