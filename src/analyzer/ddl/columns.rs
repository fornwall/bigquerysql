use crate::analyzer::{Analyzer, Scope, WrittenStatement, column_default, types};
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{Collation, CollationName, Type};

fn generated_column_rejection() -> Error {
    Error::unsupported("generated columns")
}

#[derive(PartialEq, Clone, Copy)]
enum ColumnResolutionPass {
    Plain,
    Default,
    Generated,
}

fn resolution_pass_of(column: &ast::ColumnDefinition) -> ColumnResolutionPass {
    match column.schema.info.as_deref() {
        None => ColumnResolutionPass::Plain,
        Some(ast::ColumnInfo::Default(_)) => ColumnResolutionPass::Default,
        Some(ast::ColumnInfo::Generated(_)) => ColumnResolutionPass::Generated,
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_column_definitions(
        &mut self,
        columns: &[&ast::ColumnDefinition],
        table_name: &str,
        written: WrittenStatement,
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
        for (at, column) in columns.iter().enumerate() {
            if !names.insert(&column.name.name) {
                return Err(Error::duplicate_name(
                    Some(column.span),
                    format!(
                        "Duplicate column name {} in {}",
                        column.name.name,
                        written.name()
                    ),
                ));
            }
            if resolution_pass_of(column) == ColumnResolutionPass::Plain {
                resolved[at] = Some(self.resolve_column_definition(
                    column,
                    table_name,
                    &default_scope,
                    written.column_option_site(),
                )?);
            }
        }
        for pass in [
            ColumnResolutionPass::Default,
            ColumnResolutionPass::Generated,
        ] {
            for (at, column) in columns.iter().enumerate() {
                if resolution_pass_of(column) == pass {
                    resolved[at] = Some(self.resolve_column_definition(
                        column,
                        table_name,
                        &default_scope,
                        written.column_option_site(),
                    )?);
                }
            }
        }
        Ok(resolved
            .into_iter()
            .map(|definition| {
                definition.expect(
                    "every column must be resolved by its plain, default, or generated pass",
                )
            })
            .collect())
    }

    pub(in crate::analyzer) fn resolve_column_definition(
        &mut self,
        column: &ast::ColumnDefinition,
        table_name: &str,
        default_scope: &Scope,
        option_target: OptionTarget,
    ) -> Result<r::ColumnDefinition> {
        let written_default = match column.schema.info.as_deref() {
            Some(ast::ColumnInfo::Generated(_)) => return Err(generated_column_rejection()),
            Some(ast::ColumnInfo::Default(expr)) => Some(expr),
            None => None,
        };
        let (ty, annotations) =
            self.resolve_column_type_and_annotations(&column.schema, option_target)?;
        let default_value = match written_default {
            Some(expr) => {
                Some(self.resolve_column_default_value(expr, Some(&ty), default_scope)?)
            }
            None => None,
        };
        let resolved = self.new_column(table_name, column.name.name.clone(), ty.clone());
        Ok(r::ColumnDefinition {
            name: column.name.name.clone(),
            ty,
            annotations,
            column: resolved,
            default_value,
        })
    }

    pub(in crate::analyzer) fn resolve_column_type_and_annotations(
        &mut self,
        schema: &ast::ColumnSchema,
        option_target: OptionTarget,
    ) -> Result<(Type, Option<r::ColumnAnnotations>)> {
        assert!(
            !matches!(schema.info.as_deref(), Some(ast::ColumnInfo::Generated(_))),
            "generated columns require expression-based type inference",
        );
        self.resolve_column_schema_at(schema, true, option_target)
    }

    fn resolve_column_schema_at(
        &mut self,
        schema: &ast::ColumnSchema,
        want_annotations: bool,
        option_target: OptionTarget,
    ) -> Result<(Type, Option<r::ColumnAnnotations>)> {
        if !want_annotations {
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
        let mut not_null = false;
        for attribute in column_attributes(schema) {
            match attribute {
                ast::ColumnAttribute::NotNull(_) => not_null = true,
                ast::ColumnAttribute::Hidden(_) => {
                    return Err(Error::unsupported("HIDDEN columns"));
                }
                ast::ColumnAttribute::PrimaryKey { .. }
                | ast::ColumnAttribute::ForeignKey { .. } => {}
            }
        }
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
                    self.resolve_column_schema_at(element, want_annotations, option_target)?;
                if let Some(a) = element_annotations {
                    child_list.push(a);
                }
                types::array_of(element_ty, schema.span)?
            }
            ast::ColumnSchemaKind::Struct(fields) => {
                let mut resolved = Vec::with_capacity(fields.len());
                for (index, field) in fields.iter().enumerate() {
                    let (field_ty, field_annotations) = self.resolve_column_schema_at(
                        &field.schema,
                        want_annotations,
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
                    self.resolve_column_schema_at(element, false, option_target)?;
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
            || collation_name.is_written()
            || type_parameters.is_written()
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
    Ok(CollationName::written(value))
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
    if annotations.collation_name.is_written() {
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

pub(in crate::analyzer) fn written_columns(
    elements: &[ast::TableElement],
) -> Vec<&ast::ColumnDefinition> {
    elements
        .iter()
        .filter_map(|element| match element {
            ast::TableElement::Column(column) => Some(&**column),
            ast::TableElement::Constraint(_) => None,
        })
        .collect()
}

pub(in crate::analyzer) fn column_attributes(
    schema: &ast::ColumnSchema,
) -> impl Iterator<Item = &ast::ColumnAttribute> {
    schema
        .attributes
        .iter()
        .flat_map(|list| list.attributes.iter())
}
