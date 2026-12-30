//! The checks and result types of the `AI.` functions.

use std::sync::Arc;

use super::argument_check::{Arguments, literal, string};
use super::argument_type::BuiltinArgumentType as A;
use super::named::{argument_name, argument_value};
use crate::analyzer::types::is_literal;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::hash::HashSet;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::{StructField, Type};

/// Whether `ty` is an `ObjectRef`, by the names and types of its fields.
fn is_object_ref(ty: &Type) -> bool {
    ty.equals(A::ObjectRef.concrete())
}

/// The argument of the parameter called `name` unless it is `NULL`.
fn not_null<'a>(call: &'a Arguments<'_>, name: &str) -> Option<&'a r::Expr> {
    (call.named(name)).filter(|value| !matches!(literal(value), Some(r::Value::Null)))
}

pub(super) fn agg(call: &Arguments<'_>) -> Result<()> {
    service(call)?;
    max_error_ratio(call)
}

pub(super) fn generate(call: &Arguments<'_>) -> Result<()> {
    prompt(call)?;
    service(call)
}

pub(super) fn score(call: &Arguments<'_>) -> Result<()> {
    generate(call)?;
    if not_null(call, "model_params").is_some() {
        reject!(call.span, "'model_params' parameter is not supported.");
    }
    if let Some(mode) = not_null(call, "optimization_mode")
        && !string(mode).is_some_and(|mode| {
            mode.eq_ignore_case("MINIMIZE_COST") || mode.eq_ignore_case("MAXIMIZE_QUALITY")
        })
    {
        reject!(
            call.span,
            "optimization_mode must be one of (MINIMIZE_COST, MAXIMIZE_QUALITY)."
        );
    }
    max_error_ratio(call)
}

/// `AI.IF`.
pub(super) fn condition(call: &Arguments<'_>) -> Result<()> {
    score(call)?;
    examples_and_embeddings(call, &Type::Bool)
}

pub(super) fn classify(call: &Arguments<'_>) -> Result<()> {
    score(call)?;
    let valid = match call.args[1].ty() {
        Type::Array(element) => match &**element {
            Type::String => true,
            Type::Struct(fields) => {
                fields.len() == 2 && fields.iter().all(|field| field.ty == Type::String)
            }
            _ => false,
        },
        _ => false,
    };
    if !valid {
        reject!(
            call.span,
            "The categories argument to ai.classify must be an array of string or array of struct \
             with two string fields for label and description."
        );
    }
    examples_and_embeddings(call, &Type::String)
}

pub(super) fn embed(call: &Arguments<'_>) -> Result<()> {
    let ty = call.args[0].ty();
    if *ty != Type::Json {
        text_or_struct(call, ty, "first")?;
    }
    if call.named("endpoint").is_some() == call.named("model").is_some() {
        reject!(
            call.span,
            "ai.embed requires exactly one of 'endpoint' or 'model' argument."
        );
    }
    struct_is_object_ref(call, ty, "content")?;
    service(call)
}

pub(super) fn similarity(call: &Arguments<'_>) -> Result<()> {
    for (arg, (ordinal, name)) in
        (call.args.iter()).zip([("first", "content1"), ("second", "content2")])
    {
        text_or_struct(call, arg.ty(), ordinal)?;
        struct_is_object_ref(call, arg.ty(), name)?;
    }
    service(call)
}

pub(super) fn parse_document(call: &Arguments<'_>) -> Result<()> {
    let ty = call.args[0].ty();
    if !matches!(ty, Type::String | Type::Struct(_)) {
        reject!(
            call.span,
            "The document argument to AI.PARSE_DOCUMENT must be a STRING or ObjectRef STRUCT, but \
             got {}.",
            ty.short_type_name()
        );
    }
    service(call)
}

pub(super) fn translate(call: &Arguments<'_>) -> Result<()> {
    if !call.named("return_details").is_none_or(is_literal) {
        reject!(
            call.span,
            "The return_details argument of AI.TRANSLATE must be a bool literal."
        );
    }
    Ok(())
}

fn text_or_struct(call: &Arguments<'_>, ty: &Type, ordinal: &str) -> Result<()> {
    if matches!(ty, Type::String | Type::Struct(_)) {
        return Ok(());
    }
    Err(invalid!(
        call.span,
        "The {ordinal} argument to {} must be a string or ObjectRef struct.",
        call.function.name()
    ))
}

fn struct_is_object_ref(call: &Arguments<'_>, ty: &Type, name: &str) -> Result<()> {
    if matches!(ty, Type::Struct(_)) && !is_object_ref(ty) {
        reject!(
            call.span,
            "Unsupported type {} for field `{name}`. Supported types are STRING or ObjectRef.",
            ty.short_type_name()
        );
    }
    Ok(())
}

/// Checks that a call of `function`, written as `path`, names its connection in a literal, which
/// BigQuery reads before it resolves the arguments.
pub(crate) fn connection_literal(
    function: BuiltinFunction,
    path: &ast::PathExpression,
    args: &[ast::Expr],
) -> Result<()> {
    if !function.name().starts_with("ai.") || function == BuiltinFunction::AiCountTokens {
        return Ok(());
    }
    for arg in args {
        let value = argument_value(arg).unparenthesized();
        if argument_name(arg).is_some_and(|name| name.name.eq_ignore_case("connection_id"))
            && !matches!(
                value,
                ast::Expr::StringLiteral { .. } | ast::Expr::NullLiteral { .. }
            )
        {
            reject!(
                value.span(),
                "The connection_id argument of {}() must be a string literal.",
                path.name_strs().join(".")
            );
        }
    }
    Ok(())
}

/// Checks which service answers the call.
fn service(call: &Arguments<'_>) -> Result<()> {
    for parameter in ["connection_id", "endpoint"] {
        let Some(expr) = call.named(parameter) else {
            continue;
        };
        let Some(name) = string(expr) else {
            reject!(
                call.span,
                "The {parameter} argument of {} must be a string literal.",
                call.function.name()
            );
        };
        if parameter == "connection_id" {
            crate::analyzer::connection::check_name(name)?;
        }
    }
    Ok(())
}

fn max_error_ratio(call: &Arguments<'_>) -> Result<()> {
    if !call.named("max_error_ratio").is_none_or(is_literal) {
        reject!(
            call.span,
            "The max_error_ratio argument to {} must be a double literal.",
            call.function.name()
        );
    }
    Ok(())
}

fn examples_and_embeddings(call: &Arguments<'_>, label: &Type) -> Result<()> {
    if let Some(examples) = not_null(call, "examples") {
        let is_content = |ty: &Type| *ty == Type::String || ty.equivalent(A::ObjectRef.concrete());
        let valid = matches!(examples.ty(), Type::Array(element)
            if matches!(&**element, Type::Struct(fields)
                if fields.len() == 2 && is_content(&fields[0].ty) && fields[1].ty == *label));
        if !valid {
            reject!(
                call.span,
                "The examples argument to {} must be an array of struct with two fields for \
                 content values and labels. The content values can be string or objectref.",
                call.function.name()
            );
        }
    }
    if matches!(not_null(call, "embeddings"), Some(r::Expr::Literal { .. })) {
        reject!(
            call.span,
            "The embeddings argument of {} cannot be literal.",
            call.function.name()
        );
    }
    Ok(())
}

fn prompt(call: &Arguments<'_>) -> Result<()> {
    let fields = match call.args[0].ty() {
        Type::String => return Ok(()),
        ty if ty.equivalent(A::ObjectRef.concrete()) => return Ok(()),
        Type::Struct(fields) => fields,
        _ => reject!(
            call.span,
            "The first argument to {} must be a string or a struct.",
            call.function.name()
        ),
    };
    for field in fields.iter() {
        let part = match &field.ty {
            Type::Array(element) => element,
            ty => ty,
        };
        if *part != Type::String && !is_object_ref(part) {
            reject!(
                call.span,
                "Unsupported type {} for field `{}`. Supported types are STRING or ObjectRef.; An \
                 ARRAY of these types is also supported.",
                field.ty.short_type_name(),
                field.name.as_deref().unwrap_or("")
            );
        }
    }
    Ok(())
}

pub(super) fn custom_aggregate(_: &Arguments<'_>) -> Result<Type> {
    Err(Error::unsupported(
        "AI.AGG with a customized output_schema (BigQuery did not offer it when tested)",
    ))
}

pub(super) fn generated(call: &Arguments<'_>) -> Result<Type> {
    let Some(schema) = not_null(call, "output_schema") else {
        return Ok(A::AiGenerateString.concrete().clone());
    };
    let schema = string(schema).ok_or_else(|| {
        Error::unsupported("AI.GENERATE output_schema value unavailable during analysis")
    })?;
    Ok(Type::Struct(output_schema(schema, call.span)?.into()))
}

pub(super) fn categories(call: &Arguments<'_>) -> Result<Type> {
    match call.named("output_mode").and_then(literal) {
        Some(r::Value::Null) => Err(invalid!(
            call.span,
            "output_mode must be specified for multi-label AI.CLASSIFY."
        )),
        Some(r::Value::String(mode)) if mode == "single" => Ok(Type::String),
        Some(r::Value::String(mode)) if mode == "multi" => Ok(A::ArrayString.concrete().clone()),
        _ => Err(invalid!(
            call.span,
            "output_mode must be one of (multi, single) for multi-label AI.CLASSIFY."
        )),
    }
}

pub(super) fn translation(call: &Arguments<'_>) -> Result<Type> {
    match call.named("return_details").and_then(literal) {
        Some(r::Value::Bool(true)) => Ok(A::AiTranslateDetails.concrete().clone()),
        _ => Ok(Type::String),
    }
}

fn output_schema(image: &str, span: Span) -> Result<Vec<StructField>> {
    const PARSE_MESSAGE: &str = "Failed to parse the option `output_schema`. It must be a valid Google SQL string that \
         specifies the column names and types. For example, to specify a schema with two columns, \
         foo of type STRING and bar of type INT64, the `output_schema` should be `foo STRING, bar \
         INT64`.";
    if image.is_empty() {
        reject!(
            span,
            "The output_schema argument of ai.generate must not be empty if set."
        );
    }
    if crate::parse_type(image).is_ok_and(|ty| matches!(ty.kind, ast::TypeKind::Struct(_))) {
        reject!(
            span,
            "Field name in option `output_schema` cannot be empty."
        );
    }
    let synthetic = format!("CREATE TEMP TABLE ai_result ({image})");
    let parsed = crate::parse(&synthetic).map_err(|_| invalid!(span, "{PARSE_MESSAGE}"))?;
    let ast::StatementKind::CreateTable(table) = parsed.kind else {
        reject!(span, "{PARSE_MESSAGE}");
    };
    if table.query.is_some()
        || table.options.is_some()
        || table.partition_by.is_some()
        || table.cluster_by.is_some()
        || table.collate.is_some()
        || table.with_connection.is_some()
        || table.like_path.is_some()
        || table.clone_from.is_some()
        || table.copy_from.is_some()
    {
        reject!(span, "{PARSE_MESSAGE}");
    }
    fn convert(schema: &ast::ColumnSchema, depth: usize, span: Span) -> Result<Type> {
        if depth > 64 {
            return Err(Error::unsupported(
                "an AI function output_schema nested more than 64 levels deep",
            ));
        }
        if schema.parameters.is_some()
            || schema.collate.is_some()
            || schema.info.is_some()
            || schema.attributes.as_ref().is_some_and(|attributes| {
                attributes
                    .iter()
                    .any(|attribute| !matches!(attribute, ast::ColumnAttribute::NotNull { .. }))
            })
        {
            reject!(span, "{PARSE_MESSAGE}");
        }
        match &schema.kind {
            ast::ColumnSchemaKind::Simple(path) => {
                let ty = crate::analyzer::types::resolve_type_path(
                    path,
                    span,
                    crate::bigquery::type_name::TypeNames::BuiltinOnly,
                )
                .map_err(|_| invalid!(span, "{PARSE_MESSAGE}"))?;
                match ty {
                    Type::Int64 | Type::Float64 | Type::Bool | Type::String => Ok(ty),
                    Type::Bytes | Type::Date | Type::Timestamp => Err(invalid!(
                        span,
                        "Unsupported field type: TYPE_{}. Only INT64, FLOAT64, BOOL, STRING, \
                         ARRAY, and STRUCT are supported.",
                        ty.to_string().to_upper()
                    )),
                    _ => Err(invalid!(span, "{PARSE_MESSAGE}")),
                }
            }
            ast::ColumnSchemaKind::Array(element) => {
                let element = convert(element, depth + 1, span)?;
                if matches!(element, Type::Array(_)) {
                    reject!(span, "{PARSE_MESSAGE}");
                }
                Ok(Type::Array(Arc::new(element)))
            }
            ast::ColumnSchemaKind::Struct(fields) => {
                let mut output = Vec::new();
                for field in fields {
                    let name = field.name.as_ref().map_or("", |name| name.as_str());
                    if name.is_empty() {
                        reject!(
                            span,
                            "Field name in option `output_schema` cannot be empty."
                        );
                    }
                    output.push(StructField::named(
                        name,
                        convert(&field.schema, depth + 1, span)?,
                    ));
                }
                order_fields(&mut output, span)?;
                Ok(Type::Struct(output.into()))
            }
            _ => Err(invalid!(span, "{PARSE_MESSAGE}")),
        }
    }
    fn order_fields(fields: &mut [StructField], span: Span) -> Result<()> {
        let mut names = HashSet::default();
        for field in fields.iter() {
            if !names.insert(field.name.clone()) {
                reject!(
                    span,
                    "Duplicate field in option `output_schema`: {}",
                    field.name.as_deref().unwrap_or("")
                );
            }
        }
        stable_sort::sort_by(fields, |left, right| left.name.cmp(&right.name));
        Ok(())
    }
    let mut fields = Vec::new();
    let elements = table
        .elements
        .ok_or_else(|| invalid!(span, "{PARSE_MESSAGE}"))?;
    for element in elements.items {
        let ast::TableElement::Column(column) = element else {
            reject!(span, "{PARSE_MESSAGE}");
        };
        fields.push(StructField::named(
            column.name.name.to_string(),
            convert(&column.schema, 0, span)?,
        ));
    }
    order_fields(&mut fields, span)?;
    fields.push(StructField::named("full_response", Type::Json));
    fields.push(StructField::named("status", Type::String));
    Ok(fields)
}
