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

/// What a type is written in, which decides the names, parameters and collation it may have.
enum TypeContext<'a> {
    Standalone,
    Variable,
    /// A `CAST`, whose error for a parameterized type is kept for later.
    Cast(&'a mut Option<Error>),
    /// A signature or a constructor, as errors name it.
    Other(&'a str, TypeNames),
}

impl TypeContext<'_> {
    fn names(&self) -> TypeNames {
        match self {
            TypeContext::Standalone | TypeContext::Variable => TypeNames::BuiltinOnly,
            TypeContext::Cast(_) => TypeNames::WithInt64Aliases,
            TypeContext::Other(_, names) => *names,
        }
    }

    fn parameters(&mut self, t: &ast::Type, ty: &Type) -> Result<TypeParameters> {
        let Some(parameters) = &t.parameters else {
            return Ok(TypeParameters::default());
        };
        if let TypeContext::Other(context, _) = self {
            return Err(Error::feature_not_enabled(
                Some(parameters.span),
                format!("Parameterized types are not supported in {context}"),
            ));
        }
        let resolved = crate::analyzer::type_parameters::resolve(parameters, ty)?;
        if let TypeContext::Cast(parameters_error) = self {
            parameters_error.get_or_insert_with(|| {
                Error::bigquery_restriction(
                    None,
                    "Parameterized types are not allowed in CAST expressions.",
                )
            });
        }
        Ok(resolved)
    }

    fn collation(&self, collate: &ast::Collate, ty: &Type) -> Result<Collation> {
        let context = match self {
            TypeContext::Standalone => {
                return Ok(
                    crate::analyzer::ddl::resolve_column_collation(collate, ty)?.into_collation()
                );
            }
            TypeContext::Variable => String::new(),
            TypeContext::Cast(_) => " in cast".to_owned(),
            TypeContext::Other(context, _) => format!(" in {context}"),
        };
        Err(Error::feature_not_enabled(
            Some(collate.span),
            format!("Type with collation name is not supported{context}"),
        ))
    }
}

pub(crate) fn resolve_standalone_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
) -> Result<AnalyzedType> {
    resolve_type(t, catalog, src, &mut TypeContext::Standalone)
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
    let resolved = resolve_type(t, catalog, src, &mut TypeContext::Variable).map_err(|error| {
        // Wherever in the type an error is, BigQuery points at the start of the type.
        if error.analysis_kind().is_none() {
            return error;
        }
        let position = error.position();
        error.with_location(Some(t.span), position)
    })?;
    fn contains_max(parameters: &TypeParameterTree) -> bool {
        parameters.parameters.is_max() || parameters.children.iter().any(contains_max)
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

pub(in crate::analyzer) fn resolve_signature_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
    context: &str,
    names: TypeNames,
) -> Result<Type> {
    Ok(resolve_type(t, catalog, src, &mut TypeContext::Other(context, names))?.ty)
}

pub(in crate::analyzer) fn resolve_cast_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
    parameters_error: &mut Option<Error>,
) -> Result<Type> {
    Ok(resolve_type(t, catalog, src, &mut TypeContext::Cast(parameters_error))?.ty)
}

fn resolve_type(
    t: &ast::Type,
    catalog: &dyn Catalog,
    src: &str,
    context: &mut TypeContext<'_>,
) -> Result<AnalyzedType> {
    let mut children = Vec::new();
    let mut collations = Vec::new();
    let ty = match &t.kind {
        ast::TypeKind::Array(element) => {
            let element = resolve_type(element, catalog, src, context)?;
            let array = array_of(element.ty, t.span)?;
            children.push(element.type_parameters);
            collations.push(element.collation);
            array
        }
        ast::TypeKind::Struct(fields) => {
            let mut resolved_fields = Vec::with_capacity(fields.len());
            for field in fields {
                let resolved = resolve_type(&field.ty, catalog, src, context)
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
            let element_type = resolve_type(element, catalog, src, context)?;
            range_of(element_type.ty, element.span)?
        }
        ast::TypeKind::Map { .. } | ast::TypeKind::Function { .. }
            if matches!(context, TypeContext::Variable) =>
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
            resolve_type(key, catalog, src, context)?;
            resolve_type(value, catalog, src, context)?;
            return Err(Error::feature_not_enabled(
                Some(t.span),
                "MAP datatype is not supported",
            ));
        }
        ast::TypeKind::Simple(path) => resolve_type_path(path, t.span, catalog, context.names())?,
        // A routine parameter's own `FUNCTION<…>` type fails before it gets here, with an
        // error that names the routine kind.
        ast::TypeKind::Function { .. } => {
            return Err(Error::feature_not_enabled(
                Some(t.span),
                "FUNCTION type not supported",
            ));
        }
    };
    let parameters = context.parameters(t, &ty)?;
    let collation = match &t.collate {
        Some(collate) => context.collation(collate, &ty)?,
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
            "an array constructor with the non-array type {other}"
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
            "a struct constructor with the non-struct type {other}"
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
    let Some(field_type) = src.get(field.ty.span.start..field.ty.span.end) else {
        return error;
    };
    Error::analysis_of(
        kind,
        error.span(),
        format!(
            "{}; Did you mean to define the STRUCT field as `{field_type} {}` instead? ",
            error.message(),
            name.name
        ),
    )
}
