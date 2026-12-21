use super::properties::range_of;
use crate::ast;
use crate::bigquery::type_name::{self, Lookup, TypeNames};
use crate::catalog::Catalog;
use crate::error::{Error, Result, Span};
use crate::types::{AnalyzedType, Collation, StructField, Type, TypeParameterTree, TypeParameters};
use std::sync::Arc;

pub(in crate::analyzer) fn array_of(element: Type, at: Span) -> Result<Type> {
    if matches!(element, Type::Array(_)) {
        return Err(Error::feature_not_enabled(
            Some(at),
            "Arrays of arrays are not supported",
        ));
    }
    Ok(Type::Array(Arc::new(element)))
}

pub(in crate::analyzer) fn resolve_type_path(
    path: &ast::PathExpression,
    at: Span,
    catalog: &dyn Catalog,
    names: TypeNames,
) -> Result<Type> {
    let name = path.names.first().map_or("", |name| name.name.as_str());
    let builtin = if path.names.len() == 1 {
        type_name::lookup(name, names)
    } else {
        Lookup::Unknown
    };
    match builtin {
        Lookup::Found(ty) => return Ok(ty),
        Lookup::NotInThisProduct => {
            return Err(Error::type_not_found(
                Some(at),
                format!("Type not found: {name}"),
            ));
        }
        Lookup::Unknown => {}
    }
    let names = crate::analyzer::name_strs(path);
    crate::analyzer::catalog_hit(catalog.find_type(&names), Some(at))?.ok_or_else(|| {
        Error::type_not_found(Some(at), format!("Type not found: {}", path.to_sql()))
    })
}

enum TypeUse<'a> {
    Standalone,
    Variable(Span),
    Cast(&'a mut Option<Error>),
    BracedConstructor,
    Signature(&'a str, TypeNames),
}

impl TypeUse<'_> {
    fn names(&self) -> TypeNames {
        match self {
            TypeUse::Standalone | TypeUse::Variable(_) => TypeNames::BuiltinOnly,
            TypeUse::Cast(_) | TypeUse::BracedConstructor => TypeNames::WithInt64Aliases,
            TypeUse::Signature(_, names) => *names,
        }
    }

    fn at(&self, written: Span) -> Span {
        match self {
            TypeUse::Variable(variable) => *variable,
            TypeUse::Standalone
            | TypeUse::Cast(_)
            | TypeUse::BracedConstructor
            | TypeUse::Signature(..) => written,
        }
    }

    fn at_variable(&self, error: Error) -> Error {
        if let TypeUse::Variable(variable) = self
            && error.analysis_kind().is_some()
        {
            let position = error.position();
            return error.with_location(Some(*variable), position);
        }
        error
    }

    fn parameters(&mut self, t: &ast::Type, ty: &Type) -> Result<TypeParameters> {
        let Some(parameters) = &t.parameters else {
            return Ok(TypeParameters::default());
        };
        match self {
            TypeUse::Standalone | TypeUse::Variable(_) => {
                crate::analyzer::type_parameters::resolve(parameters, ty)
                    .map_err(|error| self.at_variable(error))
            }
            TypeUse::Cast(parameter_restriction) => {
                let resolved = crate::analyzer::type_parameters::resolve(parameters, ty)?;
                parameter_restriction.get_or_insert_with(|| {
                    Error::product_restriction(
                        None,
                        "Parameterized types are not allowed in CAST expressions.",
                    )
                });
                Ok(resolved)
            }
            TypeUse::Signature(context, _) => Err(Error::feature_not_enabled(
                Some(parameters.span),
                format!("Parameterized types are not supported in {context}"),
            )),
            TypeUse::BracedConstructor => Err(Error::feature_not_enabled(
                Some(parameters.span),
                "Parameterized types are not supported in braced constructor",
            )),
        }
    }

    fn collation(&self, collate: &ast::Collate, ty: &Type) -> Result<Collation> {
        let rejected = match self {
            TypeUse::Standalone => {
                return Ok(
                    crate::analyzer::ddl::resolve_column_collation(collate, ty)?.into_collation()
                );
            }
            TypeUse::Variable(_) => "Type with collation name is not supported".to_owned(),
            TypeUse::Cast(_) => "Type with collation name is not supported in cast".to_owned(),
            TypeUse::BracedConstructor => {
                "Type with collation name is not supported in braced constructor".to_owned()
            }
            TypeUse::Signature(context, _) => {
                format!("Type with collation name is not supported in {context}")
            }
        };
        Err(Error::feature_not_enabled(Some(collate.span), rejected))
    }
}

pub(crate) fn resolve_standalone_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<AnalyzedType> {
    resolve_written_type(t, catalog, src, &mut TypeUse::Standalone)
}

pub(crate) fn resolve_variable_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<AnalyzedType> {
    use crate::ast::visit::{Node, Visitable};
    for node in std::iter::once(Node::Type(t)).chain(t.descendants()) {
        if let Node::Type(ty) = node
            && let Some(collate) = &ty.collate
        {
            return Err(Error::feature_not_enabled(
                Some(collate.span),
                "Type with collation name is not supported",
            ));
        }
    }
    let resolved = resolve_written_type(t, catalog, src, &mut TypeUse::Variable(t.span))?;
    fn contains_max(parameters: &TypeParameterTree) -> bool {
        parameters.parameters.holds_the_max_keyword()
            || parameters.children.iter().any(contains_max)
    }
    if contains_max(&resolved.type_parameters) {
        return Err(Error::feature_not_enabled(
            Some(t.span),
            format!("Unsupported variable type: {}", t.span.text(src)),
        ));
    }
    Ok(resolved)
}

pub(in crate::analyzer) fn resolve_constructor_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<Type> {
    resolve_signature_type(
        t,
        catalog,
        src,
        "literal value construction",
        TypeNames::WithInt64Aliases,
    )
}

pub(in crate::analyzer) fn resolve_braced_constructor_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<Type> {
    Ok(resolve_written_type(t, catalog, src, &mut TypeUse::BracedConstructor)?.ty)
}

pub(in crate::analyzer) fn resolve_signature_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
    context: &str,
    names: TypeNames,
) -> Result<Type> {
    let mut use_ = TypeUse::Signature(context, names);
    Ok(resolve_written_type(t, catalog, src, &mut use_)?.ty)
}

pub(in crate::analyzer) fn resolve_cast_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
    parameter_restriction: &mut Option<Error>,
) -> Result<Type> {
    let mut use_ = TypeUse::Cast(parameter_restriction);
    Ok(resolve_written_type(t, catalog, src, &mut use_)?.ty)
}

fn resolve_written_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
    use_: &mut TypeUse<'_>,
) -> Result<AnalyzedType> {
    let mut children = Vec::new();
    let mut collations = Vec::new();
    let ty = match &t.kind {
        ast::TypeKind::Array(element) => {
            let element = resolve_written_type(element, catalog, src, use_)?;
            let array = array_of(element.ty, use_.at(t.span))?;
            children.push(element.type_parameters);
            collations.push(element.collation);
            array
        }
        ast::TypeKind::Struct(fields) => {
            let mut resolved_fields = Vec::with_capacity(fields.len());
            for field in fields {
                let resolved = resolve_written_type(&field.ty, catalog, src, use_)
                    .map_err(|e| struct_field_hint(e, field, src))?;
                children.push(resolved.type_parameters);
                collations.push(resolved.collation);
                resolved_fields.push(StructField {
                    name: field.name.as_ref().map(|name| name.name.clone()),
                    ty: resolved.ty,
                });
            }
            Type::Struct(resolved_fields.into())
        }
        ast::TypeKind::Range(element) => {
            let element_type = resolve_written_type(element, catalog, src, use_)?;
            range_of(element_type.ty, use_.at(element.span))?
        }
        ast::TypeKind::Map { .. } | ast::TypeKind::Function { .. }
            if matches!(use_, TypeUse::Variable(_)) =>
        {
            // A dry run of `DECLARE m MAP<STRING, INT64>; SELECT 1`, or of the same with
            // `FUNCTION<INT64->INT64>`, answers HTTP 500 internalError (measured 2026-12-09), so
            // there is no behavior to follow.
            return Err(Error::unsupported(
                "a MAP or FUNCTION type in a variable declaration (BigQuery answers an internal \
                 error)",
            ));
        }
        ast::TypeKind::Map { key, value } => {
            if let Some(collate) = &t.collate {
                return Err(Error::feature_not_enabled(
                    Some(collate.span),
                    "Collation is not supported on MAP or its key and value types",
                ));
            }
            resolve_written_type(key, catalog, src, use_)?;
            resolve_written_type(value, catalog, src, use_)?;
            return Err(Error::feature_not_enabled(
                Some(t.span),
                "MAP datatype is not supported",
            ));
        }
        ast::TypeKind::Simple(path) => resolve_type_path(path, t.span, catalog, use_.names())
            .map_err(|error| use_.at_variable(error))?,
        // A routine parameter's own `FUNCTION<…>` type is refused before it gets here, with a
        // sentence that names the routine kind.
        ast::TypeKind::Function { .. } => {
            return Err(Error::feature_not_enabled(
                Some(t.span),
                "FUNCTION type not supported",
            ));
        }
    };
    let parameters = use_.parameters(t, &ty)?;
    let collation = match &t.collate {
        Some(collate) => use_.collation(collate, &ty)?,
        None if collations.iter().any(Collation::is_specified) => {
            Collation::Children(collations.into())
        }
        None => Collation::Unspecified,
    };
    if children
        .iter()
        .all(|child| child == &TypeParameterTree::default())
    {
        children.clear();
    }
    Ok(AnalyzedType {
        ty,
        type_parameters: TypeParameterTree {
            parameters,
            children,
        },
        collation,
    })
}

pub(in crate::analyzer) fn resolve_constructor_array_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<Type> {
    match resolve_constructor_type(t, catalog, src)? {
        Type::Array(element) => Ok(Arc::unwrap_or_clone(element)),
        other => Err(Error::unsupported(format!(
            "an array constructor written with the non-array type {other}"
        ))),
    }
}

pub(in crate::analyzer) fn resolve_constructor_struct_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<Vec<StructField>> {
    match resolve_constructor_type(t, catalog, src)? {
        Type::Struct(fields) => Ok(Arc::unwrap_or_clone(fields)),
        other => Err(Error::unsupported(format!(
            "a struct constructor written with the non-struct type {other}"
        ))),
    }
}

fn struct_field_hint(error: Error, field: &ast::StructField, src: &str) -> Error {
    let Some(kind) = error.analysis_kind() else {
        return error;
    };
    let Some(name) = &field.name else {
        return error;
    };
    if !matches!(
        type_name::lookup(&name.name, TypeNames::BuiltinOnly),
        Lookup::Found(_)
    ) {
        return error;
    }
    let Some(written) = src.get(field.ty.span.start..field.ty.span.end) else {
        return error;
    };
    Error::analysis_of(
        kind,
        error.span(),
        format!(
            "{}; Did you mean to define the STRUCT field as `{written} {}` instead? ",
            error.message(),
            name.name
        ),
    )
}
