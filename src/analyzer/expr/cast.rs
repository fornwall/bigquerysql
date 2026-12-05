use super::literal;
use crate::analyzer::types::{
    CoercionMode, cast_resolution_error, collapse_explicit_literal_struct, explicit_cast_allowed,
    explicit_lit, is_error_call, is_untyped_empty_array, is_untyped_null, resolve_cast_type,
    retype_error_call,
};
use crate::analyzer::{Analyzer, Scope, value};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};
use std::sync::Arc;

pub(super) fn cast_operators_are_not_supported(span: crate::Span) -> Error {
    Error::feature_not_enabled(Some(span), "CAST operators are not supported")
}

enum Cast {
    To(r::Expr),
    ToWithoutTheTargetsTypeModifiers(r::Expr),
    FoldAbandoned(r::Expr, Option<Box<r::CastFormat>>),
}

enum Folding {
    To(r::Value),
    Abandoned,
}

fn a_format_string_is_defined_from(from: &Type, target: &Type) -> bool {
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
        written_format: Option<&ast::FormatClause>,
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
        let format = match written_format {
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
            && !matches!(cast, Cast::ToWithoutTheTargetsTypeModifiers(_))
        {
            return Err(restriction);
        }
        Ok(match cast {
            Cast::To(e) | Cast::ToWithoutTheTargetsTypeModifiers(e) => e,
            Cast::FoldAbandoned(as_far_as_it_got, format) => r::Expr::Cast {
                collation: Default::default(),
                expr: Box::new(as_far_as_it_got),
                ty: target,
                return_null_on_error: is_safe,
                format,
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
        if !a_format_string_is_defined_from(from, target) {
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
        written: &ast::Expr,
        target: Type,
        is_safe: bool,
        format: Option<Box<r::CastFormat>>,
    ) -> Result<Cast> {
        if is_untyped_null(&inner) {
            return Ok(Cast::ToWithoutTheTargetsTypeModifiers(explicit_lit(
                r::Value::Null,
                target,
            )));
        }
        if is_untyped_empty_array(&inner) {
            if matches!(target, Type::Array(_)) {
                return Ok(Cast::ToWithoutTheTargetsTypeModifiers(explicit_lit(
                    r::Value::Array(Vec::new()),
                    target,
                )));
            }
            return Err(cast_resolution_error(written.span(), inner.ty(), &target));
        }
        if is_error_call(&inner) {
            return Ok(Cast::ToWithoutTheTargetsTypeModifiers(retype_error_call(
                inner, &target, is_safe,
            )));
        }
        if let Some(inferred) = self.fold_env().assign_undeclared_parameter(&inner, &target) {
            return Ok(Cast::To(inferred));
        }
        let as_written = inner.ty().clone();
        let inner = infer_untyped_struct_fields(inner, &target);
        let from = inner.ty().clone();
        if !from.equals(&target) && !explicit_cast_allowed(&from, &target) {
            return Err(cast_resolution_error(written.span(), &as_written, &target));
        }
        if let Type::Struct(target_fields) = &target
            && let Some(field_written) = struct_constructor_field_expressions(written)
            && let r::Expr::MakeStruct {
                fields,
                ty: Type::Struct(written_fields),
            } = inner
        {
            return self.cast_make_struct_field_by_field(
                fields,
                &field_written,
                &written_fields,
                target_fields,
                is_safe,
            );
        }
        if format.is_none() {
            match self.fold_cast_of_a_literal(&inner, written, &from, &target, is_safe)? {
                Some(Folding::To(value)) => return Ok(Cast::To(explicit_lit(value, target))),
                Some(Folding::Abandoned) => return Ok(Cast::FoldAbandoned(inner, None)),
                None => {}
            }
        }
        if from.equals(&target) && !inner.value_collation().is_specified() {
            return Ok(Cast::To(inner));
        }
        Ok(Cast::To(r::Expr::Cast {
            collation: Default::default(),
            expr: Box::new(inner),
            ty: target,
            return_null_on_error: is_safe,
            format,
        }))
    }

    fn fold_cast_of_a_literal(
        &mut self,
        inner: &r::Expr,
        written: &ast::Expr,
        from: &Type,
        target: &Type,
        is_safe: bool,
    ) -> Result<Option<Folding>> {
        if let r::Expr::Literal { value, .. } = inner
            && from != target
            && from.equivalent(target)
        {
            return Ok(Some(Folding::To(value.clone())));
        }
        let float_image = match (inner, target) {
            (
                r::Expr::Literal {
                    value: r::Value::Float64(_),
                    ..
                },
                Type::Numeric | Type::BigNumeric,
            ) => literal::float_literal_image(written),
            _ => None,
        };
        if let Some(image) = float_image {
            return Ok(Some(
                value::fold_float_image_to_decimal(&image, target)
                    .map_or(Folding::Abandoned, Folding::To),
            ));
        }
        if !matches!(inner, r::Expr::Literal { .. }) {
            return Ok(None);
        }
        Ok(match value::fold_cast(inner, target, self.fold_env()) {
            value::Folded::To(folded) => Some(Folding::To(folded)),
            value::Folded::NeedsZoneDatabase(zone) => {
                return Err(value::zone_database_unsupported(&zone, target));
            }
            value::Folded::FailedFieldsNulled(folded) if is_safe => Some(Folding::To(folded)),
            value::Folded::Failed if is_safe => Some(Folding::To(r::Value::Null)),
            value::Folded::FailedFieldsNulled(_) | value::Folded::Failed => {
                Some(Folding::Abandoned)
            }
            value::Folded::Unmodelled => None,
        })
    }

    fn cast_make_struct_field_by_field(
        &mut self,
        fields: Vec<r::Expr>,
        field_written: &[&ast::Expr],
        written_fields: &[StructField],
        target_fields: &Arc<Vec<StructField>>,
        is_safe: bool,
    ) -> Result<Cast> {
        let mut fields = fields.into_iter();
        let mut cast: Vec<r::Expr> = Vec::with_capacity(target_fields.len());
        for (target_field, written) in target_fields.iter().zip(field_written) {
            let field = fields.next().expect(
                "a MakeStruct has one field per written field expression, and a target with a \
                 different field count was already refused by `explicit_cast_allowed`",
            );
            match self.cast_resolved_operand(
                explicit_where_the_type_already_agrees(field, &target_field.ty),
                written,
                target_field.ty.clone(),
                is_safe,
                None,
            )? {
                Cast::To(e) | Cast::ToWithoutTheTargetsTypeModifiers(e) => cast.push(e),
                Cast::FoldAbandoned(as_far_as_it_got, format) => {
                    cast.push(as_far_as_it_got);
                    cast.extend(fields.by_ref());
                    return Ok(Cast::FoldAbandoned(
                        make_struct_named_like(written_fields, cast),
                        format,
                    ));
                }
            }
        }
        Ok(Cast::To(collapse_explicit_literal_struct(
            cast,
            Type::Struct(Arc::clone(target_fields)),
        )))
    }
}

fn explicit_where_the_type_already_agrees(e: r::Expr, target: &Type) -> r::Expr {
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

fn struct_constructor_field_expressions(written: &ast::Expr) -> Option<Vec<&ast::Expr>> {
    let mut written = written.unparenthesized();
    while let ast::Expr::Cast { operand, .. } = written {
        written = operand.unparenthesized();
    }
    match written {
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
    let Type::Struct(written) = &ty else {
        return unchanged(fields, ty);
    };
    if fields.len() != wanted.len() || written.len() != wanted.len() {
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
    make_struct_named_like(written, inferred)
}

fn make_struct_named_like(written: &[StructField], fields: Vec<r::Expr>) -> r::Expr {
    let ty = Type::Struct(
        written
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
