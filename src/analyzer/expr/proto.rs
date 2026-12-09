use crate::analyzer::expr::name::implicit_field_name;
use crate::analyzer::expr::suggestion::closest_name;
use crate::analyzer::types::{add_cast_or_convert_literal, resolve_constructor_type};
use crate::analyzer::{Analyzer, Scope};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::{ExtensionLookup, ProtoField, ProtoFieldCardinality, ProtoType, Type};
use std::fmt::Write as _;

impl Analyzer<'_> {
    pub(super) fn resolve_proto_extension_expr(
        &mut self,
        expr: &ast::Expr,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let base = self.resolve_expr(expr, scope)?;
        get_proto_extension(base, path)
    }

    pub(super) fn resolve_new_constructor(
        &mut self,
        written_type: &ast::Type,
        args: &[ast::NewConstructorArg],
        scope: &Scope,
    ) -> Result<r::Expr> {
        let ty = resolve_constructor_type(written_type, self.catalog, self.src)?;
        let Type::Proto(proto) = &ty else {
            return Err(Error::type_mismatch(
                Some(written_type.span),
                format!(
                    "NEW constructors are not allowed for type {}",
                    ty.short_type_name(),
                ),
            ));
        };

        let mut fields = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            let field = self.resolve_new_field(proto, arg, index)?;
            let expr = self.resolve_expr(&arg.expr, scope)?;
            let input_type = expr.ty().short_type_name();
            let expr = add_cast_or_convert_literal(expr, field.ty(), self.fold_env(), None).map_err(|error| {
                if error.is_unsupported() {
                    error
                } else {
                    Error::type_mismatch(
                        Some(arg.span),
                        format!(
                            "Could not store value with type {} into proto field {} which has SQL \
                             type {}",
                            input_type,
                            field_full_name(proto, &field),
                            field.ty(),
                        ),
                    )
                }
            })?;
            fields.push(r::MakeProtoField { field, expr });
        }

        for index in 0..fields.len() {
            let field = &fields[index].field;
            if let Some(earlier) = fields[..index]
                .iter()
                .find(|earlier| earlier.field.number() == field.number())
            {
                let message = if earlier.field == *field {
                    if field.extension_name_path().is_some() {
                        format!(
                            "Constructor has duplicate extension field {}",
                            field_full_name(proto, field),
                        )
                    } else {
                        format!(
                            "Constructor has duplicate column name `{}` so constructing proto \
                             field {} is ambiguous",
                            field.name(),
                            field_full_name(proto, field),
                        )
                    }
                } else {
                    format!(
                        "Constructor refers to duplicate tag number {} with proto field names {} \
                         and {}",
                        field.number(),
                        field_full_name(proto, &earlier.field),
                        field_full_name(proto, field),
                    )
                };
                return Err(Error::duplicate_name(Some(args[index].span), message));
            }
        }

        let mut missing: Vec<&str> = proto
            .fields()
            .iter()
            .filter(|field| {
                field.cardinality() == ProtoFieldCardinality::Required
                    && field.extension_name_path().is_none()
                    && !fields
                        .iter()
                        .any(|assigned| assigned.field.number() == field.number())
            })
            .map(ProtoField::name)
            .collect();
        missing.sort_unstable();
        if !missing.is_empty() {
            let plural = missing.len() > 1;
            return Err(Error::type_mismatch(
                Some(written_type.span),
                format!(
                    "Cannot construct proto {} because required field{} {} {} missing",
                    proto.descriptor_name(),
                    if plural { "s" } else { "" },
                    missing.join(","),
                    if plural { "are" } else { "is" },
                ),
            ));
        }

        Ok(r::Expr::MakeProto { fields, ty })
    }

    fn resolve_new_field(
        &self,
        proto: &ProtoType,
        arg: &ast::NewConstructorArg,
        index: usize,
    ) -> Result<ProtoField> {
        let (field, display_name) = match &arg.name {
            Some(ast::NewConstructorArgName::Identifier(identifier)) => (
                proto.find_field(&identifier.name),
                to_identifier_literal(&identifier.name),
            ),
            Some(ast::NewConstructorArgName::Path(path)) => {
                let names = crate::analyzer::name_strs(path);
                match proto.find_extension(&names) {
                    ExtensionLookup::Found(field) => (Some(field), path.to_sql()),
                    ExtensionLookup::WholeNameAsOneIdentifier => {
                        return Err(whole_extension_name_as_one_identifier(path));
                    }
                    ExtensionLookup::NotFound => (None, path.to_sql()),
                }
            }
            None => {
                let Some(name) = implicit_field_name(&arg.expr) else {
                    return Err(Error::name_not_found(
                        Some(arg.span),
                        format!(
                            "Cannot construct proto because argument {} does not have an alias to \
                             match to a field name",
                            index + 1,
                        ),
                    ));
                };
                (proto.find_field(name), to_identifier_literal(name))
            }
        };
        field.cloned().ok_or_else(|| {
            Error::name_not_found(
                Some(arg.span),
                format!(
                    "Argument {} has name {} which is not a field in proto {}",
                    index + 1,
                    display_name,
                    proto.descriptor_name(),
                ),
            )
        })
    }
}

pub(super) fn get_proto_field(
    base: r::Expr,
    proto: &ProtoType,
    field: &ast::Identifier,
) -> Result<r::Expr> {
    let direct = proto.find_field(&field.name);
    let presence = field
        .name
        .get(..4)
        .filter(|prefix| prefix.eq_ignore_case("has_"))
        .and_then(|_| field.name.get(4..))
        .and_then(|name| proto.find_field(name));
    let (descriptor, get_has_bit) = match (direct, presence) {
        (Some(direct), Some(presence)) => {
            return Err(Error::name_ambiguous(
                Some(field.span),
                format!(
                    "Protocol buffer {} has fields called both {} and {}, so {} is ambiguous",
                    proto.descriptor_name(),
                    direct.name(),
                    presence.name(),
                    field.name,
                ),
            ));
        }
        (Some(direct), None) => (direct, false),
        (None, Some(presence)) => (presence, true),
        (None, None) => {
            return Err(missing_proto_field(proto, field));
        }
    };
    if get_has_bit && descriptor.cardinality() == ProtoFieldCardinality::Repeated {
        return Err(Error::type_mismatch(
            Some(field.span),
            format!(
                "Protocol buffer {} field {} is repeated, so {} is not allowed",
                proto.descriptor_name(),
                descriptor.name(),
                field.name,
            ),
        ));
    }
    Ok(r::Expr::GetProtoField {
        ty: if get_has_bit {
            Type::Bool
        } else {
            descriptor.ty().clone()
        },
        expr: Box::new(base),
        field: descriptor.clone(),
        get_has_bit,
    })
}

pub(super) fn get_proto_extension(base: r::Expr, path: &ast::PathExpression) -> Result<r::Expr> {
    let Type::Proto(proto) = base.ty().clone() else {
        return Err(Error::type_mismatch(
            Some(path.span),
            format!(
                "Generalized field access is not supported on expressions of type {}",
                base.ty().short_type_name(),
            ),
        ));
    };
    let names = crate::analyzer::name_strs(path);
    let field = match proto.find_extension(&names) {
        ExtensionLookup::Found(field) => field,
        ExtensionLookup::WholeNameAsOneIdentifier => {
            return Err(whole_extension_name_as_one_identifier(path));
        }
        ExtensionLookup::NotFound => {
            return Err(Error::name_not_found(
                Some(path.span),
                format!(
                    "Extension {} not found for protocol buffer {}",
                    path.to_sql(),
                    proto.descriptor_name(),
                ),
            ));
        }
    };
    Ok(r::Expr::GetProtoField {
        ty: field.ty().clone(),
        expr: Box::new(base),
        field: field.clone(),
        get_has_bit: false,
    })
}

fn whole_extension_name_as_one_identifier(path: &ast::PathExpression) -> Error {
    Error::invalid_clause(
        Some(path.span),
        format!(
            "Specifying the fully qualified extension name as a quoted identifier is \
             disallowed: {}",
            path.to_sql(),
        ),
    )
}

fn missing_proto_field(proto: &ProtoType, field: &ast::Identifier) -> Error {
    let mut message = format!(
        "Protocol buffer {} does not have a field called {}",
        proto.descriptor_name(),
        field.name,
    );
    let names = proto
        .fields()
        .iter()
        .filter(|field| field.extension_name_path().is_none())
        .map(ProtoField::name);
    if let Some(suggestion) = closest_name(&field.name, names) {
        let _ = write!(message, "; Did you mean {suggestion}?");
    }
    Error::name_not_found(Some(field.span), message)
}

fn field_full_name(proto: &ProtoType, field: &ProtoField) -> String {
    field.extension_name_path().map_or_else(
        || format!("{}.{}", proto.descriptor_name(), field.name()),
        |path| path.join("."),
    )
}
