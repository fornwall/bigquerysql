//! The checks and result types of the `AI.` functions.

use std::sync::Arc;

use super::argument_check::Arguments;
use super::argument_type::BuiltinArgumentType as A;
use super::named::{argument_name, argument_value};
use crate::analyzer::types::is_literal;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::{Result, Span};
use crate::function::BuiltinFunction;
use crate::hash::HashSet;
use crate::resolved as r;
use crate::stable_sort;
use crate::types::{StructField, Type};

/// Whether `ty` is an `ObjectRef`, by the names and types of its fields.
fn is_object_ref(ty: &Type) -> bool {
    ty.equals(A::ObjectRef.concrete())
}

/// The value of `expr` if it is a literal without a cast, the only kind that these functions read.
fn literal(expr: &r::Expr) -> Option<&r::Value> {
    is_literal(expr).then(|| expr.as_literal())?
}

fn string(expr: &r::Expr) -> Option<&str> {
    match literal(expr)? {
        r::Value::String(value) => Some(value),
        _ => None,
    }
}

/// The argument of the parameter called `name` unless it is `NULL`.
fn not_null<'a>(call: &'a Arguments<'_>, name: &str) -> Option<&'a r::Expr> {
    (call.named(name)).filter(|value| !matches!(literal(value), Some(r::Value::Null)))
}

pub(super) fn agg(call: &Arguments<'_>) -> Result<()> {
    if call
        .named("connection_id")
        .is_some_and(|id| string(id).is_none())
    {
        reject!(
            call.span,
            "The connection_id argument of AI.AGG() must be a string literal."
        );
    }
    max_error_ratio(call)
}

pub(super) fn generate(call: &Arguments<'_>) -> Result<()> {
    if let Some(model) = call.named("model") {
        // BigQuery documents no model that this overload takes, and refuses all that were tried.
        let Some(model) = string(model) else {
            reject!(
                call.span,
                "The model argument of ai.generate must be a non-NULL string literal."
            );
        };
        reject!(call.span, "Model {model} is not supported for ai.generate.");
    }
    prompt(call)?;
    service(call)
}

pub(super) fn score(call: &Arguments<'_>) -> Result<()> {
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
    generate(call)?;
    max_error_ratio(call)?;
    if not_null(call, "model_params").is_some() {
        reject!(call.span, "'model_params' parameter is not supported.");
    }
    Ok(())
}

/// `AI.IF`.
pub(super) fn condition(call: &Arguments<'_>) -> Result<()> {
    examples_and_embeddings(call, &Type::Bool)?;
    score(call)
}

pub(super) fn classify(call: &Arguments<'_>) -> Result<()> {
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
    examples_and_embeddings(call, label)?;
    score(call)
}

pub(super) fn embed(call: &Arguments<'_>) -> Result<()> {
    let ty = call.args[0].ty();
    text_or_struct(call, ty, "first")?;
    if not_null(call, "endpoint").is_some() == call.named("model").is_some() {
        reject!(
            call.span,
            "ai.embed requires exactly one of 'endpoint' or 'model' argument."
        );
    }
    let endpoint = call.named("endpoint").and_then(string);
    let reads_prompts = endpoint.is_some_and(|name| name.contains("gemini-embedding-2"));
    if reads_prompts {
        prompt_fields(call, ty)?;
    } else {
        struct_is_object_ref(call, ty, "content")?;
    }
    service(call)?;
    let task = not_null(call, "task_type");
    if task.is_some_and(|task| string(task).is_none()) {
        reject!(
            call.span,
            "The task_type argument of ai.embed must be a string literal."
        );
    }
    if reads_prompts && (task.is_some() || not_null(call, "title").is_some()) {
        reject!(
            call.span,
            "The task_type and title arguments of ai.embed are not supported for \
             gemini-embedding-2 model."
        );
    }
    Ok(())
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
            ty.internal_short_type_name()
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

/// Checks that a call of `function`, written as `path`, names its connection, and the endpoint of
/// `AI.AGG`, in a literal. BigQuery reads them before it resolves the arguments.
pub(crate) fn service_literals(
    function: BuiltinFunction,
    path: &ast::PathExpression,
    args: &[ast::Expr],
) -> Result<()> {
    if !function.name().starts_with("ai.") || function == BuiltinFunction::AiCountTokens {
        return Ok(());
    }
    let mut connections = Vec::new();
    for arg in args {
        let Some(name) = argument_name(arg) else {
            continue;
        };
        let is_connection = name.name.eq_ignore_case("connection_id");
        let is_endpoint =
            function == BuiltinFunction::AiAgg && name.name.eq_ignore_case("endpoint");
        match argument_value(arg).unparenthesized() {
            ast::Expr::StringLiteral { value, .. } if is_connection => connections.push(value),
            ast::Expr::StringLiteral { .. } | ast::Expr::NullLiteral { .. } => {}
            value if is_connection || is_endpoint => reject!(
                value.span(),
                "The {} argument of {}() must be a string literal.",
                name.name.to_lower(),
                path.name_strs().join(".")
            ),
            _ => {}
        }
    }
    (connections.into_iter()).try_for_each(|name| crate::analyzer::connection::check_name(name))
}

/// Checks which service answers the call.
fn service(call: &Arguments<'_>) -> Result<()> {
    for parameter in ["connection_id", "endpoint"] {
        let Some(expr) = call.named(parameter) else {
            continue;
        };
        if string(expr).is_none() {
            reject!(
                call.span,
                "The {parameter} argument of {} must be a string literal.",
                call.function.name()
            );
        }
    }
    let model = call.named("model");
    if model.is_some_and(|model| string(model).is_none()) {
        reject!(
            call.span,
            "The model argument of {} must be a non-null string literal.",
            call.function.name()
        );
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
    let embeddings = call.named("embeddings").and_then(r::Expr::as_literal);
    if embeddings.is_some_and(|value| *value != r::Value::Null) {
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
    fields.iter().find_map(|field| {
        let part = field.ty.array_element().unwrap_or(&field.ty);
        if matches!(part, Type::String | Type::Json) || is_object_ref(part) {
            return None;
        }
        Some(format!(
            "Unsupported type {} for field `{}`. Supported types are STRING or ObjectRef.; An \
             ARRAY of these types is also supported.",
            part.short_type_name(),
            field.name.as_deref().unwrap_or("")
        ))
    })
}

pub(super) fn aggregated(call: &Arguments<'_>) -> Result<Type> {
    match call.named("output_schema").and_then(string) {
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
    let mut fields = match string(schema) {
        None => reject!(
            call.span,
            "The output_schema argument of ai.generate must be a string literal."
        ),
        Some("") => reject!(
            call.span,
            "The output_schema argument of ai.generate must not be empty if set."
        ),
        Some(schema) => output_schema(schema, call.span)?,
    };
    fields.push(StructField::named("full_response", Type::Json));
    fields.push(StructField::named("status", Type::String));
    Ok(Type::Struct(fields.into()))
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
    if let Ok(schema) = &schema
        && let ast::ColumnSchemaKind::Struct(fields) = &schema.kind
        && is_read(schema)
    {
        return output_fields(fields, span);
    }
    reject!(
        span,
        "Failed to parse the option `output_schema`. It must be a valid Google SQL string that \
         specifies the column names and types. For example, to specify a schema with two columns, \
         foo of type STRING and bar of type INT64, the `output_schema` should be `foo STRING, bar \
         INT64`."
    )
}

/// The type called `name`, or how the refusal of a type calls it that no field can have. The
/// names are not those of SQL.
fn named_type(name: &ast::PathExpression) -> Option<std::result::Result<Type, &'static str>> {
    let [name] = &name.names[..] else {
        return None;
    };
    Some(match &*name.name.to_ascii_uppercase() {
        "BOOL" | "BOOLEAN" => Ok(Type::Bool),
        "DOUBLE" | "FLOAT64" => Ok(Type::Float64),
        "INT64" => Ok(Type::Int64),
        "STRING" => Ok(Type::String),
        "BYTES" => Err("BYTES"),
        "DATE" => Err("DATE"),
        "FLOAT" | "FLOAT32" => Err("FLOAT"),
        "INT32" => Err("INT32"),
        "TIMESTAMP" => Err("TIMESTAMP"),
        "UINT32" => Err("UINT32"),
        "UINT64" => Err("UINT64"),
        _ => return None,
    })
}

/// Whether BigQuery can read `schema`, though it may refuse a field of it.
fn is_read(schema: &ast::ColumnSchema) -> bool {
    schema.parameters.is_none()
        && schema.collate.is_none()
        && match &schema.kind {
            ast::ColumnSchemaKind::Simple(name) => named_type(name).is_some(),
            ast::ColumnSchemaKind::Array(element) => {
                !matches!(element.kind, ast::ColumnSchemaKind::Array(_)) && is_read(element)
            }
            ast::ColumnSchemaKind::Struct(fields) => {
                fields.iter().all(|field| is_read(&field.schema))
            }
            _ => false,
        }
}

/// Checks `fields` before those within them, and orders them by their names.
fn output_fields(fields: &[ast::StructColumnField], span: Span) -> Result<Vec<StructField>> {
    let mut names = HashSet::default();
    for field in fields {
        let Some(name) = &field.name else {
            reject!(
                span,
                "Field name in option `output_schema` cannot be empty."
            );
        };
        if !names.insert(name.as_str()) {
            reject!(
                span,
                "Duplicate field in option `output_schema`: {}",
                name.name
            );
        }
        let (schema, kind, supported) = match &field.schema.kind {
            ast::ColumnSchemaKind::Array(element) => {
                (&**element, "array element", "STRING, and STRUCT")
            }
            _ => (&field.schema, "field", "STRING, ARRAY, and STRUCT"),
        };
        if let ast::ColumnSchemaKind::Simple(name) = &schema.kind
            && let Some(Err(ty)) = named_type(name)
        {
            reject!(
                span,
                "Unsupported {kind} type: TYPE_{ty}. Only INT64, FLOAT64, BOOL, {supported} are \
                 supported."
            );
        }
    }
    let mut result = Vec::with_capacity(fields.len());
    for field in fields {
        let name = field.name.as_ref().expect("a checked name");
        let ty = output_type(&field.schema, span)?;
        result.push(StructField::named(name.as_str(), ty));
    }
    stable_sort::sort_by(&mut result, |left, right| left.name.cmp(&right.name));
    Ok(result)
}

fn output_type(schema: &ast::ColumnSchema, span: Span) -> Result<Type> {
    Ok(match &schema.kind {
        ast::ColumnSchemaKind::Simple(name) => {
            let known = named_type(name).and_then(std::result::Result::ok);
            known.expect("a checked type")
        }
        ast::ColumnSchemaKind::Array(element) => Type::Array(Arc::new(output_type(element, span)?)),
        ast::ColumnSchemaKind::Struct(fields) => Type::Struct(output_fields(fields, span)?.into()),
        _ => unreachable!("only these are read"),
    })
}
