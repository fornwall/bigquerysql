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
    let label = match call.named("output_mode") {
        Some(_) => A::ArrayString.concrete(),
        None => &Type::String,
    };
    examples_and_embeddings(call, label)
}

pub(super) fn embed(call: &Arguments<'_>) -> Result<()> {
    let ty = call.args[0].ty();
    text_or_struct(call, ty, "first")?;
    if call.named("endpoint").is_some() == call.named("model").is_some() {
        reject!(
            call.span,
            "ai.embed requires exactly one of 'endpoint' or 'model' argument."
        );
    }
    let endpoint = call.named("endpoint").and_then(string);
    if endpoint.is_some_and(|name| name.contains("gemini-embedding-2")) {
        prompt_fields(call, ty)?;
    } else {
        struct_is_object_ref(call, ty, "content")?;
    }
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
    if matches!(ty, Type::String | Type::Json | Type::Struct(_)) {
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
    let ty = call.args[0].ty();
    if !matches!(ty, Type::String | Type::Struct(_)) {
        reject!(
            call.span,
            "The first argument to {} must be a string or a struct.",
            call.function.name()
        );
    }
    prompt_fields(call, ty)
}

fn prompt_fields(call: &Arguments<'_>, ty: &Type) -> Result<()> {
    unsupported_prompt_field(ty).map_or(Ok(()), |why| Err(invalid!(call.span, "{why}")))
}

/// Why no model reads a struct of the type `ty`, if that is so.
pub(crate) fn unsupported_prompt_field(ty: &Type) -> Option<String> {
    let Type::Struct(fields) = ty else {
        return None;
    };
    if ty.equivalent(A::ObjectRef.concrete()) {
        return None;
    }
    let is_unsupported = |field: &&StructField| {
        let part = match &field.ty {
            Type::Array(element) => element,
            ty => ty,
        };
        *part != Type::String && !is_object_ref(part)
    };
    let field = fields.iter().find(is_unsupported)?;
    Some(format!(
        "Unsupported type {} for field `{}`. Supported types are STRING or ObjectRef.; An ARRAY of \
         these types is also supported.",
        field.ty.short_type_name(),
        field.name.as_deref().unwrap_or("")
    ))
}

pub(super) fn aggregated(call: &Arguments<'_>) -> Result<Type> {
    match not_null(call, "output_schema")
        .map(schema_text)
        .transpose()?
    {
        None | Some("") => Err(invalid!(
            call.span,
            "Invalid AI.AGG() output_schema argument value. Argument output_schema can only be \
             non-empty string literal."
        )),
        Some(schema) => Ok(Type::Struct(output_schema(schema, call.span)?.into())),
    }
}

pub(super) fn generated(call: &Arguments<'_>) -> Result<Type> {
    let Some(schema) = not_null(call, "output_schema") else {
        return Ok(A::AiGenerateString.concrete().clone());
    };
    let schema = schema_text(schema)?;
    if schema.is_empty() {
        reject!(
            call.span,
            "The output_schema argument of ai.generate must not be empty if set."
        );
    }
    let mut fields = output_schema(schema, call.span)?;
    fields.push(StructField::named("full_response", Type::Json));
    fields.push(StructField::named("status", Type::String));
    Ok(Type::Struct(fields.into()))
}

fn schema_text(schema: &r::Expr) -> Result<&str> {
    string(schema).ok_or_else(|| Error::unsupported("an output_schema that analysis does not know"))
}

pub(super) fn categories(call: &Arguments<'_>) -> Result<Type> {
    match call.named("output_mode").and_then(literal) {
        Some(r::Value::Null) => Err(invalid!(
            call.span,
            "output_mode must be specified for multi-label AI.CLASSIFY."
        )),
        Some(r::Value::String(mode)) if mode == "single" || mode == "multi" => {
            Ok(A::ArrayString.concrete().clone())
        }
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

/// The fields that the text `schema` names, in the order in which BigQuery returns them.
fn output_schema(schema: &str, span: Span) -> Result<Vec<StructField>> {
    let schema = crate::parser::parse_column_schema(&format!("STRUCT<{schema}>"));
    let Some(Type::Struct(fields)) = schema.ok().and_then(|schema| output_type(&schema)) else {
        reject!(
            span,
            "Failed to parse the option `output_schema`. It must be a valid Google SQL string that \
             specifies the column names and types. For example, to specify a schema with two \
             columns, foo of type STRING and bar of type INT64, the `output_schema` should be \
             `foo STRING, bar INT64`."
        );
    };
    output_fields(&fields, span)
}

/// The type of `schema`, unless BigQuery cannot read it.
fn output_type(schema: &ast::ColumnSchema) -> Option<Type> {
    use crate::bigquery::type_name::TypeNames;

    if schema.parameters.is_some() || schema.collate.is_some() {
        return None;
    }
    match &schema.kind {
        ast::ColumnSchemaKind::Simple(path) => {
            let names = TypeNames::BuiltinOnly;
            let ty = crate::analyzer::types::resolve_type_path(path, schema.span, names).ok()?;
            let is_read = matches!(ty, Type::Int64 | Type::Float64 | Type::Bool | Type::String)
                || is_unsupported_output(&ty);
            is_read.then_some(ty)
        }
        ast::ColumnSchemaKind::Array(element) => {
            let element = output_type(element)?;
            (!matches!(element, Type::Array(_))).then(|| Type::Array(Arc::new(element)))
        }
        ast::ColumnSchemaKind::Struct(fields) => {
            let field = |field: &ast::StructColumnField| {
                let ty = output_type(&field.schema)?;
                Some(match &field.name {
                    Some(name) => StructField::named(name.as_str(), ty),
                    None => StructField::unnamed(ty),
                })
            };
            let fields: Option<Vec<_>> = fields.iter().map(field).collect();
            Some(Type::Struct(fields?.into()))
        }
        _ => None,
    }
}

fn is_unsupported_output(ty: &Type) -> bool {
    matches!(ty, Type::Bytes | Type::Date | Type::Timestamp)
}

/// Checks `fields` before those within them, and orders them by their names.
fn output_fields(fields: &[StructField], span: Span) -> Result<Vec<StructField>> {
    let mut names = HashSet::default();
    for field in fields {
        let Some(name) = &field.name else {
            reject!(
                span,
                "Field name in option `output_schema` cannot be empty."
            );
        };
        if !names.insert(name.clone()) {
            reject!(span, "Duplicate field in option `output_schema`: {name}");
        }
        let (ty, kind, supported) = match &field.ty {
            Type::Array(element) => (&**element, "array element", "STRING, and STRUCT"),
            ty => (ty, "field", "STRING, ARRAY, and STRUCT"),
        };
        if is_unsupported_output(ty) {
            reject!(
                span,
                "Unsupported {kind} type: TYPE_{ty}. Only INT64, FLOAT64, BOOL, {supported} are \
                 supported."
            );
        }
    }
    let ordered = |ty: &Type| -> Result<Type> {
        Ok(match ty {
            Type::Struct(fields) => Type::Struct(output_fields(fields, span)?.into()),
            ty => ty.clone(),
        })
    };
    let mut fields = fields.to_vec();
    for field in &mut fields {
        field.ty = match &field.ty {
            Type::Array(element) => Type::Array(Arc::new(ordered(element)?)),
            ty => ordered(ty)?,
        };
    }
    stable_sort::sort_by(&mut fields, |left, right| left.name.cmp(&right.name));
    Ok(fields)
}
