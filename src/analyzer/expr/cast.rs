use super::literal;
use crate::analyzer::types::{
    CoercionMode, cast_resolution_error, collapse_explicit_literal_struct, explicit_cast_allowed,
    explicit_lit, is_error_call, is_untyped_empty_array, is_untyped_null, resolve_cast_type,
    retype_error_call,
};
use crate::analyzer::value::{self, CastFailure};
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};
use std::sync::Arc;

pub(super) fn cast_operators_are_not_supported(span: crate::Span) -> Error {
    Error::feature_not_enabled(Some(span), "CAST operators are not supported")
}

enum Cast {
    Converted(r::Expr),
    /// The operand had no type of its own, so the target's type parameters do not restrict it.
    ConvertedUntyped(r::Expr),
    /// A literal has no value of the target type: the operand, with the fields before the
    /// literal converted.
    Failed(r::Expr),
}

fn format_is_defined(from: &Type, target: &Type) -> bool {
    matches!(
        (from, target),
        (
            Type::String,
            Type::Bytes | Type::Date | Type::Datetime | Type::Time | Type::Timestamp
        ) | (
            Type::Bytes
                | Type::Date
                | Type::Datetime
                | Type::Time
                | Type::Timestamp
                | Type::Int32
                | Type::Uint32
                | Type::Int64
                | Type::Uint64
                | Type::Float32
                | Type::Float64
                | Type::Numeric
                | Type::BigNumeric,
            Type::String
        )
    )
}

impl Analyzer<'_> {
    pub(super) fn resolve_cast(
        &mut self,
        operand: &ast::Expr,
        type_name: &ast::Type,
        format_clause: Option<&ast::FormatClause>,
        is_safe: bool,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let mut parameter_restriction = None;
        let target = resolve_cast_type(
            type_name,
            self.catalog,
            self.src,
            &mut parameter_restriction,
        )?;
        let inner = self.resolve_expr(operand, scope)?;
        let format = match format_clause {
            None => None,
            Some(clause) => Some(Box::new(self.resolve_format_clause(
                clause,
                inner.ty(),
                &target,
                scope,
            )?)),
        };
        let cast = self.cast_resolved_operand(inner, operand, target.clone(), is_safe, format)?;
        if let Some(restriction) = parameter_restriction
            && !matches!(cast, Cast::ConvertedUntyped(_))
        {
            return Err(restriction);
        }
        Ok(match cast {
            Cast::Converted(e) | Cast::ConvertedUntyped(e) => e,
            Cast::Failed(operand) => r::Expr::Cast {
                collation: Default::default(),
                expr: Box::new(operand),
                ty: target,
                return_null_on_error: is_safe,
                format: None,
            },
        })
    }

    fn resolve_format_clause(
        &mut self,
        clause: &ast::FormatClause,
        from: &Type,
        target: &Type,
        scope: &Scope,
    ) -> Result<r::CastFormat> {
        if !format_is_defined(from, target) {
            return Err(Error::invalid_clause(
                Some(clause.span),
                format!(
                    "FORMAT is not allowed for cast from {} to {}",
                    from.short_type_name(),
                    target.short_type_name(),
                ),
            ));
        }
        let format =
            self.resolve_format_or_time_zone_expr(&clause.format, "FORMAT expression", scope)?;
        let time_zone = match &clause.time_zone {
            None => None,
            Some(written) => {
                if *from != Type::Timestamp && *target != Type::Timestamp {
                    return Err(Error::invalid_clause(
                        Some(written.span()),
                        format!(
                            "AT TIME ZONE is not allowed for cast from {} to {}",
                            from.short_type_name(),
                            target.short_type_name(),
                        ),
                    ));
                }
                Some(self.resolve_format_or_time_zone_expr(
                    written,
                    "AT TIME ZONE expression",
                    scope,
                )?)
            }
        };
        Ok(r::CastFormat { format, time_zone })
    }

    fn resolve_format_or_time_zone_expr(
        &mut self,
        written: &ast::Expr,
        clause_name: &str,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_expr(written, scope)?;
        self.coerce_expr_to_type(
            resolved,
            &Type::String,
            CoercionMode::ImplicitCoercion,
            Some(written.span()),
            AnalysisKind::TypeMismatch,
            &|target, found| {
                format!("{clause_name} should return type {target}, but returns {found}")
            },
        )
    }

    fn cast_resolved_operand(
        &mut self,
        inner: r::Expr,
        source: &ast::Expr,
        target: Type,
        is_safe: bool,
        format: Option<Box<r::CastFormat>>,
    ) -> Result<Cast> {
        if is_untyped_null(&inner) {
            return Ok(Cast::ConvertedUntyped(explicit_lit(
                r::Value::Null,
                target,
            )));
        }
        if is_untyped_empty_array(&inner) {
            if matches!(target, Type::Array(_)) {
                return Ok(Cast::ConvertedUntyped(explicit_lit(
                    r::Value::Array(Vec::new()),
                    target,
                )));
            }
            return Err(cast_resolution_error(source.span(), inner.ty(), &target));
        }
        if is_error_call(&inner) {
            return Ok(Cast::ConvertedUntyped(retype_error_call(
                inner, &target, is_safe,
            )));
        }
        if let Some(inferred) = self.fold_env().assign_undeclared_parameter(&inner, &target) {
            return Ok(Cast::Converted(inferred));
        }
        let operand_type = inner.ty().clone();
        let inner = infer_untyped_struct_fields(inner, &target);
        let from = inner.ty().clone();
        if !from.equals(&target) && !explicit_cast_allowed(&from, &target) {
            return Err(cast_resolution_error(source.span(), &operand_type, &target));
        }
        if let Type::Struct(target_fields) = &target
            && let Some(field_sources) = struct_constructor_field_expressions(source)
            && let r::Expr::MakeStruct {
                fields,
                ty: Type::Struct(source_fields),
            } = inner
        {
            return self.cast_make_struct_field_by_field(
                fields,
                &field_sources,
                &source_fields,
                target_fields,
                is_safe,
            );
        }
        if format.is_none()
            && let Some(cast) = self.cast_literal(&inner, source, &target, is_safe)?
        {
            return Ok(cast);
        }
        if from.equals(&target) && !inner.value_collation().is_specified() {
            return Ok(Cast::Converted(inner));
        }
        Ok(Cast::Converted(r::Expr::Cast {
            collation: Default::default(),
            expr: Box::new(inner),
            ty: target,
            return_null_on_error: is_safe,
            format,
        }))
    }

    /// Converts a literal, when analysis can and does not leave it to the engine.
    fn cast_literal(
        &self,
        literal: &r::Expr,
        source: &ast::Expr,
        target: &Type,
        is_safe: bool,
    ) -> Result<Option<Cast>> {
        let r::Expr::Literal { value, ty, .. } = literal else {
            return Ok(None);
        };
        let converted = if ty != target && ty.equivalent(target) {
            Some(value.clone())
        } else if let (r::Value::Float64(_), Type::Numeric | Type::BigNumeric) = (value, target)
            && let Some(text) = literal::float_literal_text(source)
        {
            value::decimal_value(&text, target)
        } else {
            match value::fold_cast(literal, target, self.fold_env()) {
                Ok(value) => Some(value),
                Err(CastFailure::InvalidFields(value)) if is_safe => Some(value),
                Err(CastFailure::Invalid) if is_safe => Some(r::Value::Null),
                Err(CastFailure::InvalidFields(_) | CastFailure::Invalid) => None,
                Err(CastFailure::Unfoldable) => return Ok(None),
                Err(CastFailure::NeedsZoneOffsets(zone)) => {
                    return Err(value::zone_offsets_unsupported(&zone, target));
                }
            }
        };
        Ok(Some(match converted {
            Some(value) => Cast::Converted(explicit_lit(value, target.clone())),
            None => Cast::Failed(literal.clone()),
        }))
    }

    fn cast_make_struct_field_by_field(
        &mut self,
        fields: Vec<r::Expr>,
        field_sources: &[&ast::Expr],
        source_fields: &[StructField],
        target_fields: &Arc<Vec<StructField>>,
        is_safe: bool,
    ) -> Result<Cast> {
        let mut fields = fields.into_iter();
        let mut cast: Vec<r::Expr> = Vec::with_capacity(target_fields.len());
        for (target_field, source) in target_fields.iter().zip(field_sources) {
            let field = fields
                .next()
                .expect("explicit_cast_allowed rejects a struct target with another field count");
            match self.cast_resolved_operand(
                explicit_where_type_agrees(field, &target_field.ty),
                source,
                target_field.ty.clone(),
                is_safe,
                None,
            )? {
                Cast::Converted(e) | Cast::ConvertedUntyped(e) => cast.push(e),
                Cast::Failed(field) => {
                    cast.push(field);
                    cast.extend(fields);
                    return Ok(Cast::Failed(make_struct_named_like(source_fields, cast)));
                }
            }
        }
        Ok(Cast::Converted(collapse_explicit_literal_struct(
            cast,
            Type::Struct(Arc::clone(target_fields)),
        )))
    }
}

fn explicit_where_type_agrees(e: r::Expr, target: &Type) -> r::Expr {
    match e {
        r::Expr::Literal {
            value,
            ty,
            has_explicit_type: false,
            float_literal_id,
        } if ty.equals(target) => r::Expr::Literal {
            value,
            ty,
            has_explicit_type: true,
            float_literal_id,
        },
        other => other,
    }
}

fn struct_constructor_field_expressions(source: &ast::Expr) -> Option<Vec<&ast::Expr>> {
    let mut source = source.unparenthesized();
    while let ast::Expr::Cast { operand, .. } = source {
        source = operand.unparenthesized();
    }
    match source {
        ast::Expr::StructConstructorWithParens { fields, .. } => Some(fields.iter().collect()),
        ast::Expr::StructConstructorWithKeyword { args, .. } => {
            Some(args.iter().map(|arg| &arg.expr).collect())
        }
        _ => None,
    }
}

fn infer_untyped_struct_fields(operand: r::Expr, target: &Type) -> r::Expr {
    let Type::Struct(wanted) = target else {
        return operand;
    };
    let r::Expr::MakeStruct { fields, ty } = operand else {
        return operand;
    };
    let unchanged = |fields, ty| r::Expr::MakeStruct { fields, ty };
    let Type::Struct(named) = &ty else {
        return unchanged(fields, ty);
    };
    if fields.len() != wanted.len() || named.len() != wanted.len() {
        return unchanged(fields, ty);
    }
    let inferred: Vec<r::Expr> = fields
        .into_iter()
        .zip(wanted.iter())
        .map(|(field, want)| {
            if is_untyped_null(&field) {
                explicit_lit(r::Value::Null, want.ty.clone())
            } else if is_untyped_empty_array(&field) && matches!(want.ty, Type::Array(_)) {
                explicit_lit(r::Value::Array(Vec::new()), want.ty.clone())
            } else {
                infer_untyped_struct_fields(field, &want.ty)
            }
        })
        .collect();
    make_struct_named_like(named, inferred)
}

fn make_struct_named_like(named: &[StructField], fields: Vec<r::Expr>) -> r::Expr {
    let ty = Type::Struct(
        named
            .iter()
            .zip(fields.iter())
            .map(|(field, e)| StructField {
                name: field.name.clone(),
                ty: e.ty().clone(),
            })
            .collect::<Vec<_>>()
            .into(),
    );
    r::Expr::MakeStruct { fields, ty }
}
