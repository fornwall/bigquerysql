use crate::analyzer::{Analyzer, Scope, column_default, types};
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{Collation, CollationName, Type};
use std::mem::discriminant;

/// The order in which column definitions are resolved: plain columns, those with a default,
/// then generated ones.
fn resolution_pass(column: &ast::ColumnDefinition) -> u8 {
    match column.schema.info.as_deref() {
        None => 0,
        Some(ast::ColumnInfo::Default(_)) => 1,
        Some(ast::ColumnInfo::Generated(_)) => 2,
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_column_definitions(
        &mut self,
        columns: &[&ast::ColumnDefinition],
        table_name: &str,
        statement: &str,
        option_target: OptionTarget,
        already_defined: &[r::ColumnDefinition],
    ) -> Result<Vec<r::ColumnDefinition>> {
        let default_scope = column_default::scope_rejecting_every_column(
            columns.iter().map(|c| c.name.name.as_str()),
        );
        let mut resolved: Vec<Option<r::ColumnDefinition>> = vec![None; columns.len()];
        let mut names = NameSet::default();
        for definition in already_defined {
            names.insert(&definition.name);
        }
        for pass in 0..=2 {
            for (at, column) in columns.iter().enumerate() {
                if pass == 0 && !names.insert(&column.name.name) {
                    return Err(Error::duplicate_name(
                        Some(column.span),
                        format!("Duplicate column name {} in {statement}", column.name.name),
                    ));
                }
                if resolution_pass(column) == pass {
                    resolved[at] = Some(self.resolve_column_definition(
                        column,
                        table_name,
                        &default_scope,
                        option_target,
                    )?);
                }
            }
        }
        Ok(resolved.into_iter().flatten().collect())
    }

    pub(in crate::analyzer) fn resolve_column_definition(
        &mut self,
        column: &ast::ColumnDefinition,
        table_name: &str,
        default_scope: &Scope,
        option_target: OptionTarget,
    ) -> Result<r::ColumnDefinition> {
        let default = match column.schema.info.as_deref() {
            Some(ast::ColumnInfo::Generated(_)) => {
                return Err(Error::unsupported("generated columns"));
            }
            Some(ast::ColumnInfo::Default(expr)) => Some(expr),
            None => None,
        };
        let (ty, annotations) = self.resolve_column_schema(&column.schema, true, option_target)?;
        let default_value = default
            .map(|expr| self.resolve_column_default_value(expr, Some(&ty), default_scope))
            .transpose()?;
        let resolved = self.new_column(table_name, column.name.name.clone(), ty.clone());
        Ok(r::ColumnDefinition {
            name: column.name.name.clone(),
            ty,
            annotations,
            is_hidden: column_attributes(&column.schema)
                .any(|attribute| matches!(attribute, ast::ColumnAttribute::Hidden { .. })),
            column: resolved,
            default_value,
        })
    }

    /// The type and annotations of a column or, in recursion, of one of its elements or fields,
    /// which take attributes and options unless `annotations_allowed` is false.
    pub(in crate::analyzer) fn resolve_column_schema(
        &mut self,
        schema: &ast::ColumnSchema,
        annotations_allowed: bool,
        option_target: OptionTarget,
    ) -> Result<(Type, Option<r::ColumnAnnotations>)> {
        if !annotations_allowed {
            if let Some(attributes) = &schema.attributes {
                return Err(Error::invalid_clause(
                    Some(attributes.span),
                    "Nested column attributes are unsupported",
                ));
            }
            if let Some(options) = &schema.options {
                return Err(Error::invalid_clause(
                    Some(options.span),
                    "Nested column options are unsupported",
                ));
            }
        }
        reject_repeated_attributes(schema)?;
        let not_null = column_attributes(schema)
            .any(|attribute| matches!(attribute, ast::ColumnAttribute::NotNull { .. }));
        let option_list =
            self.resolve_options_list(schema.options.as_ref(), Some(option_target))?;
        let mut child_list: Vec<r::ColumnAnnotations> = Vec::new();

        let ty = match &schema.kind {
            ast::ColumnSchemaKind::Simple(path) => types::resolve_type_path(
                path,
                schema.span,
                self.catalog,
                crate::bigquery::type_name::TypeNames::WithInt64Aliases,
            )?,
            ast::ColumnSchemaKind::Array(element) => {
                let (element_ty, element_annotations) =
                    self.resolve_column_schema(element, annotations_allowed, option_target)?;
                if let Some(a) = element_annotations {
                    child_list.push(a);
                }
                types::array_of(element_ty, schema.span)?
            }
            ast::ColumnSchemaKind::Struct(fields) => {
                let mut resolved = Vec::with_capacity(fields.len());
                for (index, field) in fields.iter().enumerate() {
                    let (field_ty, field_annotations) = self.resolve_column_schema(
                        &field.schema,
                        annotations_allowed,
                        option_target,
                    )?;
                    resolved.push(crate::types::StructField {
                        name: field.name.as_ref().map(|n| n.name.clone()),
                        ty: field_ty,
                    });
                    if let Some(a) = field_annotations {
                        child_list.resize(index + 1, r::ColumnAnnotations::default());
                        child_list[index] = a;
                    }
                }
                Type::Struct(resolved.into())
            }
            ast::ColumnSchemaKind::Inferred => {
                return Err(Error::invalid_clause(
                    Some(schema.span),
                    "Column must have a type",
                ));
            }
            ast::ColumnSchemaKind::Range(element) => {
                let (element_ty, element_annotations) =
                    self.resolve_column_schema(element, false, option_target)?;
                if element_annotations.is_some() {
                    return Err(Error::unsupported(
                        "RANGE column elements with collation or type parameters",
                    ));
                }
                types::range_of(element_ty, schema.span)?
            }
            // Ahead of the key and value types: a column typed `MAP<STRING, MissingType>`
            // answers this, not that the type is missing.
            ast::ColumnSchemaKind::Map { .. } => {
                return Err(Error::feature_not_enabled(
                    Some(schema.span),
                    "MAP type is not supported",
                ));
            }
        };
        let type_parameters = schema
            .parameters
            .as_ref()
            .map(|list| crate::analyzer::type_parameters::resolve(list, &ty))
            .transpose()?
            .unwrap_or_default();
        let collation_name = schema
            .collate
            .as_ref()
            .map(|collate| resolve_column_collation(collate, &ty))
            .transpose()?
            .unwrap_or_default();

        let annotations = if not_null
            || !option_list.is_empty()
            || !child_list.is_empty()
            || collation_name.is_specified()
            || type_parameters.is_specified()
        {
            Some(r::ColumnAnnotations {
                collation_name,
                not_null,
                option_list,
                child_list,
                type_parameters,
            })
        } else {
            None
        };
        Ok((ty, annotations))
    }
}

pub(in crate::analyzer) fn resolve_default_collation(
    collate: &ast::Collate,
) -> Result<CollationName> {
    let ast::Expr::StringLiteral { value, .. } = &collate.value else {
        return Err(Error::invalid_clause_argument(
            Some(collate.value.span()),
            "COLLATE must be followed by a string literal",
        ));
    };
    Ok(CollationName::new(value))
}

pub(in crate::analyzer) fn resolve_column_collation(
    collate: &ast::Collate,
    ty: &Type,
) -> Result<CollationName> {
    if ty != &Type::String {
        return Err(Error::type_mismatch(
            Some(collate.span),
            format!(
                "COLLATE can only be applied to columns or expressions of type STRING, but was \
                 applied to {ty}"
            ),
        ));
    }
    resolve_default_collation(collate)
}

pub(in crate::analyzer) fn column_annotations_collation(
    annotations: Option<&r::ColumnAnnotations>,
    ty: &Type,
) -> Collation {
    let Some(annotations) = annotations else {
        return Collation::Unspecified;
    };
    if annotations.collation_name.is_specified() {
        return annotations.collation_name.clone().into_collation();
    }
    match ty {
        Type::Array(element) if !annotations.child_list.is_empty() => Collation::Children(
            vec![column_annotations_collation(
                annotations.child_list.first(),
                element,
            )]
            .into(),
        ),
        Type::Struct(fields) if !annotations.child_list.is_empty() => Collation::Children(
            fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    column_annotations_collation(annotations.child_list.get(index), &field.ty)
                })
                .collect::<Vec<_>>()
                .into(),
        ),
        _ => Collation::Unspecified,
    }
}

pub(super) fn column_definitions(elements: &[ast::TableElement]) -> Vec<&ast::ColumnDefinition> {
    elements
        .iter()
        .filter_map(|element| match element {
            ast::TableElement::Column(column) => Some(&**column),
            ast::TableElement::Constraint(_) => None,
        })
        .collect()
}

pub(super) fn table_constraints(
    elements: &[ast::TableElement],
) -> impl Iterator<Item = &ast::TableConstraint> {
    elements.iter().filter_map(|element| match element {
        ast::TableElement::Column(_) => None,
        ast::TableElement::Constraint(constraint) => Some(&**constraint),
    })
}

fn reject_repeated_attributes(schema: &ast::ColumnSchema) -> Result<()> {
    for (index, attribute) in column_attributes(schema).enumerate() {
        let (name, span) = match attribute {
            ast::ColumnAttribute::NotNull { span } => ("NOT NULL", span),
            ast::ColumnAttribute::Hidden { span } => ("HIDDEN", span),
            ast::ColumnAttribute::PrimaryKey { span, .. } => ("PRIMARY KEY", span),
            ast::ColumnAttribute::ForeignKey { .. } => continue,
        };
        let is_repeated = column_attributes(schema)
            .take(index)
            .any(|earlier| discriminant(earlier) == discriminant(attribute));
        if is_repeated {
            return Err(Error::invalid_clause(
                Some(*span),
                format!("The {name} attribute was specified multiple times"),
            ));
        }
    }
    Ok(())
}

pub(in crate::analyzer) fn column_attributes(
    schema: &ast::ColumnSchema,
) -> impl Iterator<Item = &ast::ColumnAttribute> {
    schema.attributes.iter().flat_map(|list| list.iter())
}
