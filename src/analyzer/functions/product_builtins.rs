use crate::ascii::EqIgnoreCase as _;
use crate::stable_sort;
use std::collections::HashSet;
use std::sync::Arc;

use super::slot::BuiltinArgumentType as A;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction as B;
use crate::resolved as r;
use crate::types::{StructField, Type};

use super::constraint::remove_wrapping_casts;
use super::matcher::input_argument_type;
use super::slot::SlotKind;

fn invalid(span: Span, message: impl Into<String>) -> Error {
    Error::invalid_clause_argument(Some(span), message)
}

fn literal(expr: &r::Expr) -> Option<&r::Value> {
    match remove_wrapping_casts(expr) {
        r::Expr::Literal { value, .. } => Some(value),
        _ => None,
    }
}

fn string(expr: &r::Expr) -> Option<&str> {
    match literal(expr) {
        Some(r::Value::String(value)) => Some(value),
        _ => None,
    }
}

fn integer(expr: &r::Expr) -> Option<i64> {
    match literal(expr) {
        Some(r::Value::Int64(value)) => Some(*value),
        _ => None,
    }
}

fn concrete(slot: A) -> Type {
    let SlotKind::Concrete(ty) = slot.kind() else {
        unreachable!("product result uses a concrete registered type")
    };
    ty
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VectorKind {
    Dense,
    Int64,
    String,
}

fn vector_kind(ty: &Type) -> Option<VectorKind> {
    let Type::Array(element) = ty else {
        return None;
    };
    if element.is_numeric() {
        return Some(VectorKind::Dense);
    }
    let Type::Struct(fields) = element.as_ref() else {
        return None;
    };
    if fields.len() != 2 || !fields[1].ty.is_numeric() {
        return None;
    }
    match fields[0].ty {
        Type::Int64 => Some(VectorKind::Int64),
        Type::String => Some(VectorKind::String),
        _ => None,
    }
}

pub(super) fn check(builtin: B, args: &[r::Expr], span: Span) -> Result<()> {
    let name = builtin.name().to_ascii_uppercase();
    let expected_input = match builtin {
        B::MlLabelEncoder
        | B::MlOneHotEncoder
        | B::MlBagOfWords
        | B::MlMultiHotEncoder
        | B::MlTfIdf
        | B::TfIdf => {
            let [signature] = builtin.signatures() else {
                unreachable!("each ML encoder registers one signature");
            };
            let SlotKind::Concrete(input) = signature.params[0].slot.kind() else {
                unreachable!("each ML encoder declares a concrete input type");
            };
            Some(input)
        }
        _ => None,
    };
    if let Some(expected) = expected_input {
        let written = input_argument_type(&args[0]);
        if written != expected {
            return Err(invalid(
                span,
                format!(
                    "The 1st argument of {name} should be {}, but is {}",
                    expected.short_type_name(),
                    written.short_type_name()
                ),
            ));
        }
    }
    let constant_subject = match builtin {
        B::MlMaxAbsScaler | B::MlMinMaxScaler | B::MlStandardScaler => Some("input"),
        B::MlQuantileBucketize => Some("first argument"),
        B::MlBagOfWords
        | B::MlImputer
        | B::MlLabelEncoder
        | B::MlMultiHotEncoder
        | B::MlOneHotEncoder
        | B::MlRobustScaler => Some("1st argument"),
        _ => None,
    };
    if let Some(subject) = constant_subject
        && matches!(
            args[0],
            r::Expr::Literal {
                has_explicit_type: false,
                ..
            }
        )
    {
        return Err(invalid(
            span,
            format!("The {subject} of {name} cannot be a constant"),
        ));
    }
    match builtin {
        B::MlBucketize => {
            if !matches!(args[1].ty(), Type::Array(element) if element.is_numeric()) {
                return Err(invalid(
                    span,
                    "Argument 2 to ML.BUCKETIZE should be numerical array",
                ));
            }
        }
        B::MlLpNorm => {
            if vector_kind(&input_argument_type(&args[0])).is_none() {
                return Err(invalid(
                    span,
                    "The 1st input of ML.LP_NORM should be ARRAY<NUMERICAL>, ARRAY<STRUCT<INT64, NUMERICAL>> or ARRAY<STRUCT<STRING, NUMERICAL>> type.",
                ));
            }
        }
        B::MlDistance => {
            let first = vector_kind(args[0].ty());
            if first.is_none() || first != vector_kind(args[1].ty()) {
                return Err(invalid(
                    span,
                    "Argument 1 and argument 2 to ML.DISTANCE should be both ARRAY<NUMERICAL> types or both ARRAY<STRUCT<INT64, NUMERICAL>> types or both ARRAY<STRUCT<STRING, NUMERICAL>> types.",
                ));
            }
        }
        B::MlImputer => {
            if let Some(strategy) = string(&args[1]) {
                if !matches!(strategy, "mean" | "median" | "most_frequent") {
                    return Err(invalid(
                        span,
                        format!(
                            "The strategy of ML.IMPUTER should be among 'mean', 'median' and 'most_frequent', but is {strategy}"
                        ),
                    ));
                }
                if args[0].ty() == &Type::String && matches!(strategy, "mean" | "median") {
                    return Err(invalid(
                        span,
                        "The 'mean' and 'median' of ML.IMPUTER can only be used with numerical input, but is used with STRING",
                    ));
                }
            }
        }
        B::MlBagOfWords | B::MlLabelEncoder | B::MlMultiHotEncoder | B::MlOneHotEncoder => {
            let count_slot = if builtin == B::MlOneHotEncoder { 2 } else { 1 };
            if builtin == B::MlOneHotEncoder
                && let Some(drop) = args.get(1).and_then(string)
                && !matches!(drop, "none" | "most_frequent")
            {
                return Err(invalid(
                    span,
                    format!(
                        "ML.ONE_HOT_ENCODER's 2nd argument can only be 'none' or 'most_frequent', but is {drop}"
                    ),
                ));
            }
            for (slot, minimum) in [(count_slot, 1), (count_slot + 1, 0)] {
                if let Some(value) = args.get(slot).and_then(integer)
                    && value < minimum
                {
                    let ordinal = ["1st", "2nd", "3rd", "4th"][slot];
                    return Err(invalid(
                        span,
                        format!(
                            "{name}'s {ordinal} argument should be >= {minimum}, but is {value}"
                        ),
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn expansion(builtin: B, args: &[r::Expr], span: Span) -> Result<Type> {
    let name = builtin.name().to_ascii_uppercase();
    let Type::Struct(fields) = args[0].ty() else {
        unreachable!("the signature requires STRUCT")
    };
    let cross = builtin == B::MlFeatureCross;
    if (cross && !(2..=10).contains(&fields.len())) || (!cross && !(1..=10).contains(&fields.len()))
    {
        let message = if cross {
            "Argument 1 STRUCT to ML.FEATURE_CROSS must have at least 2 and at most 10 fields"
        } else {
            "Argument 1 STRUCT to ML.POLYNOMIAL_EXPAND should contain more than 0 and less than 10 fields"
        };
        return Err(invalid(span, message));
    }
    let mut names = HashSet::new();
    for (index, field) in fields.iter().enumerate() {
        if field.name.as_deref().unwrap_or("").is_empty() {
            return Err(invalid(
                span,
                format!(
                    "Field {index} in the argument 1 STRUCT to {name} should be explicitly assigned a name"
                ),
            ));
        }
        if cross
            && !matches!(
                field.ty,
                Type::String | Type::Bool | Type::Date | Type::Datetime
            )
        {
            return Err(invalid(
                span,
                format!(
                    "{} type of field {index} in the argument 1 STRUCT to ML.FEATURE_CROSS is not supported. Currently the function supports STRING, BOOL, DATE, DATETIME types. For other types, please CAST to STRING first",
                    field.ty
                ),
            ));
        }
        if !cross && !field.ty.is_numeric() {
            return Err(invalid(
                span,
                format!(
                    "Field {index} in the argument 1 STRUCT to ML.POLYNOMIAL_EXPAND should be of numerical type"
                ),
            ));
        }
        if !names.insert(field.name.as_deref().unwrap_or("").to_ascii_lowercase()) {
            return Err(invalid(
                span,
                format!(
                    "Duplicate field '{}' is not allowed in the argument 1 STRUCT to {name}",
                    field.name.as_deref().unwrap_or("")
                ),
            ));
        }
    }
    let degree = match args.get(1) {
        None => 2,
        Some(expr) => integer(expr).ok_or_else(|| {
            Error::unsupported(format!(
                "{name} with a degree whose value is unavailable during analysis"
            ))
        })?,
    };
    assert!(
        (2..=4).contains(&degree),
        "degree constraints run before result construction"
    );
    fn visit(
        fields: &[StructField],
        cross: bool,
        degree: usize,
        start: usize,
        path: &mut Vec<String>,
        out: &mut Vec<StructField>,
    ) {
        for index in start..fields.len() {
            path.push(fields[index].name.clone().expect("validated field name"));
            if !cross || path.len() > 1 {
                out.push(StructField::named(
                    path.join("_"),
                    if cross { Type::String } else { Type::Float64 },
                ));
            }
            if path.len() < degree {
                visit(fields, cross, degree, index + usize::from(cross), path, out);
            }
            path.pop();
        }
    }
    let mut output = Vec::new();
    visit(
        fields,
        cross,
        degree as usize,
        0,
        &mut Vec::new(),
        &mut output,
    );
    Ok(Type::Struct(output.into()))
}

fn object_ref(ty: &Type) -> bool {
    let Type::Struct(fields) = ty else {
        return false;
    };
    fields.len() == 4
        && fields[0].ty == Type::String
        && fields[1].ty == Type::String
        && fields[2].ty == Type::String
        && fields[3].ty == Type::Json
}

fn named_object_ref(ty: &Type) -> bool {
    let Type::Struct(fields) = ty else {
        return false;
    };
    object_ref(ty)
        && fields
            .iter()
            .zip(["uri", "version", "authorizer", "details"])
            .all(|(field, name)| {
                field
                    .name
                    .as_ref()
                    .is_some_and(|actual| actual.eq_ignore_case(name))
            })
}

fn prompt(builtin: B, expr: &r::Expr, span: Span) -> Result<()> {
    match expr.ty() {
        ty if object_ref(ty) => Ok(()),
        Type::String => Ok(()),
        Type::Struct(fields) => {
            for field in fields.iter() {
                let allowed = field.ty == Type::String
                    || named_object_ref(&field.ty)
                    || matches!(&field.ty, Type::Array(element) if element.as_ref() == &Type::String || named_object_ref(element));
                if !allowed {
                    return Err(invalid(
                        span,
                        format!(
                            "Unsupported type {} for field `{}`. Supported types are STRING or ObjectRef.; An ARRAY of these types is also supported.",
                            field.ty.short_type_name(),
                            field.name.as_deref().unwrap_or("")
                        ),
                    ));
                }
            }
            Ok(())
        }
        _ => Err(invalid(
            span,
            format!(
                "The first argument to {} must be a string or a struct.",
                builtin.name()
            ),
        )),
    }
}

fn output_schema(image: &str, span: Span) -> Result<Vec<StructField>> {
    const PARSE_MESSAGE: &str = "Failed to parse the option `output_schema`. It must be a valid Google SQL string that specifies the column names and types. For example, to specify a schema with two columns, foo of type STRING and bar of type INT64, the `output_schema` should be `foo STRING, bar INT64`.";
    if image.is_empty() {
        return Err(invalid(
            span,
            "The output_schema argument of ai.generate must not be empty if set.",
        ));
    }
    if crate::parse_type(image).is_ok_and(|ty| matches!(ty.kind, ast::TypeKind::Struct(_))) {
        return Err(invalid(
            span,
            "Field name in option `output_schema` cannot be empty.",
        ));
    }
    let synthetic = format!("CREATE TEMP TABLE ai_result ({image})");
    let parsed = crate::parse(&synthetic).map_err(|_| invalid(span, PARSE_MESSAGE))?;
    let ast::StatementKind::CreateTable(table) = parsed.kind else {
        return Err(invalid(span, PARSE_MESSAGE));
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
        return Err(invalid(span, PARSE_MESSAGE));
    }
    fn convert(schema: &ast::ColumnSchema, depth: usize, span: Span) -> Result<Type> {
        if depth > 64 {
            return Err(Error::unsupported(
                "AI output_schema nesting exceeds the frontend resource budget",
            ));
        }
        if schema.parameters.is_some()
            || schema.collate.is_some()
            || schema.info.is_some()
            || schema.attributes.as_ref().is_some_and(|attributes| {
                attributes
                    .attributes
                    .iter()
                    .any(|attribute| !matches!(attribute, ast::ColumnAttribute::NotNull(_)))
            })
        {
            return Err(invalid(span, PARSE_MESSAGE));
        }
        match &schema.kind {
            ast::ColumnSchemaKind::Simple(path) => {
                let ty = crate::analyzer::types::resolve_type_path(
                    path,
                    span,
                    &crate::SimpleCatalog::new(),
                    crate::product::type_name::TypeNames::BuiltinOnly,
                )
                .map_err(|_| invalid(span, PARSE_MESSAGE))?;
                match ty {
                    Type::Int64 | Type::Float64 | Type::Bool | Type::String => Ok(ty),
                    Type::Bytes | Type::Date | Type::Timestamp => Err(invalid(
                        span,
                        format!(
                            "Unsupported field type: TYPE_{}. Only INT64, FLOAT64, BOOL, STRING, ARRAY, and STRUCT are supported.",
                            ty.to_string().to_ascii_uppercase()
                        ),
                    )),
                    _ => Err(invalid(span, PARSE_MESSAGE)),
                }
            }
            ast::ColumnSchemaKind::Array(element) => {
                let element = convert(element, depth + 1, span)?;
                if matches!(element, Type::Array(_)) {
                    return Err(invalid(span, PARSE_MESSAGE));
                }
                Ok(Type::Array(Arc::new(element)))
            }
            ast::ColumnSchemaKind::Struct(fields) => {
                let mut output = Vec::new();
                for field in fields {
                    let name = field.name.as_ref().map_or("", |name| name.name.as_str());
                    if name.is_empty() {
                        return Err(invalid(
                            span,
                            "Field name in option `output_schema` cannot be empty.",
                        ));
                    }
                    output.push(StructField::named(
                        name,
                        convert(&field.schema, depth + 1, span)?,
                    ));
                }
                order_fields(&mut output, span)?;
                Ok(Type::Struct(output.into()))
            }
            _ => Err(invalid(span, PARSE_MESSAGE)),
        }
    }
    fn order_fields(fields: &mut [StructField], span: Span) -> Result<()> {
        let mut names = HashSet::new();
        for field in fields.iter() {
            if !names.insert(field.name.clone()) {
                return Err(invalid(
                    span,
                    format!(
                        "Duplicate field in option `output_schema`: {}",
                        field.name.as_deref().unwrap_or("")
                    ),
                ));
            }
        }
        stable_sort::sort_by(fields, |left, right| left.name.cmp(&right.name));
        Ok(())
    }
    let mut fields = Vec::new();
    for element in table
        .elements
        .ok_or_else(|| invalid(span, PARSE_MESSAGE))?
        .elements
    {
        let ast::TableElement::Column(column) = element else {
            return Err(invalid(span, PARSE_MESSAGE));
        };
        fields.push(StructField::named(
            column.name.name,
            convert(&column.schema, 0, span)?,
        ));
    }
    order_fields(&mut fields, span)?;
    fields.push(StructField::named("full_response", Type::Json));
    fields.push(StructField::named("status", Type::String));
    Ok(fields)
}

pub(super) fn result(
    builtin: B,
    args: &[r::Expr],
    names: &[Option<&str>],
    span: Span,
) -> Result<Type> {
    let named = |name: &str| {
        names
            .iter()
            .position(|candidate| *candidate == Some(name))
            .map(|index| &args[index])
    };
    match builtin {
        B::MlFeatureCross | B::MlPolynomialExpand => return expansion(builtin, args, span),
        B::MlNormalizer => {
            let written = input_argument_type(&args[0]);
            let kind = vector_kind(&written).ok_or_else(|| {
                invalid(
                    span,
                    format!(
                        "Argument 1 to ML.NORMALIZER should be of type ARRAY<numerical>, \
                         ARRAY<STRUCT<INT64, numerical>> or ARRAY<STRUCT<STRING, numerical>>, \
                         but is {written}.",
                    ),
                )
            })?;
            return Ok(match kind {
                VectorKind::Dense => concrete(A::ArrayFloat64),
                VectorKind::Int64 => concrete(A::MlSparse),
                VectorKind::String => concrete(A::ArrayIndexValue),
            });
        }
        _ => {}
    }
    if matches!(
        builtin,
        B::AiGenerate
            | B::AiGenerateBool
            | B::AiGenerateDouble
            | B::AiGenerateInt
            | B::AiIf
            | B::AiScore
            | B::AiClassify
    ) {
        prompt(builtin, &args[0], span)?;
    }
    if builtin == B::AiEmbed {
        if !matches!(args[0].ty(), Type::String | Type::Json | Type::Struct(_)) {
            return Err(invalid(
                span,
                "The first argument to ai.embed must be a string or ObjectRef struct.",
            ));
        }
        if named("endpoint").is_some() == named("model").is_some() {
            return Err(invalid(
                span,
                "ai.embed requires exactly one of 'endpoint' or 'model' argument.",
            ));
        }
    }
    if matches!(builtin, B::AiEmbed | B::AiSimilarity) {
        let count = if builtin == B::AiSimilarity { 2 } else { 1 };
        for (index, arg) in args.iter().take(count).enumerate() {
            if matches!(arg.ty(), Type::Struct(_)) {
                if !named_object_ref(arg.ty()) {
                    let field = if builtin == B::AiEmbed {
                        "content"
                    } else if index == 0 {
                        "content1"
                    } else {
                        "content2"
                    };
                    return Err(invalid(
                        span,
                        format!(
                            "Unsupported type {} for field `{field}`. Supported types are STRING or ObjectRef.",
                            arg.ty().short_type_name()
                        ),
                    ));
                }
            } else if builtin == B::AiSimilarity && arg.ty() != &Type::String {
                return Err(invalid(
                    span,
                    format!(
                        "The {} argument to ai.similarity must be a string or ObjectRef struct.",
                        if index == 0 { "first" } else { "second" },
                    ),
                ));
            }
        }
    }
    for parameter in ["connection_id", "endpoint"] {
        if builtin != B::AiCountTokens
            && let Some(expr) = named(parameter)
            && string(expr).is_none()
        {
            return Err(invalid(
                span,
                format!(
                    "The {parameter} argument of {} must be a string literal.",
                    builtin.name()
                ),
            ));
        }
    }
    if matches!(builtin, B::AiIf | B::AiScore | B::AiClassify)
        && let Some(expr) = named("model_params")
        && !matches!(literal(expr), Some(r::Value::Null))
    {
        return Err(invalid(span, "'model_params' parameter is not supported."));
    }
    if builtin == B::AiClassify {
        let valid = match args[1].ty() {
            Type::Array(element) if element.as_ref() == &Type::String => true,
            Type::Array(element) => {
                matches!(element.as_ref(), Type::Struct(fields) if fields.len() == 2 && fields.iter().all(|field| field.ty == Type::String))
            }
            _ => false,
        };
        if !valid {
            return Err(invalid(
                span,
                "The categories argument to ai.classify must be an array of string or array of struct with two string fields for label and description.",
            ));
        }
    }
    if matches!(builtin, B::AiIf | B::AiClassify) {
        if let Some(expr) = named("examples")
            && !matches!(literal(expr), Some(r::Value::Null))
        {
            let expected_label = if builtin == B::AiIf {
                Type::Bool
            } else {
                Type::String
            };
            let valid = matches!(expr.ty(), Type::Array(element) if matches!(element.as_ref(), Type::Struct(fields) if fields.len() == 2 && (fields[0].ty == Type::String || object_ref(&fields[0].ty)) && fields[1].ty == expected_label));
            if !valid {
                return Err(invalid(
                    span,
                    format!(
                        "The examples argument to {} must be an array of struct with two fields for content values and labels. The content values can be string or objectref.",
                        builtin.name()
                    ),
                ));
            }
        }
        if let Some(expr) = named("embeddings")
            && !matches!(literal(expr), Some(r::Value::Null))
            && matches!(expr, r::Expr::Literal { .. })
        {
            return Err(invalid(
                span,
                format!(
                    "The embeddings argument of {} cannot be literal.",
                    builtin.name()
                ),
            ));
        }
    }
    if builtin == B::AiTranslate
        && let Some(expr) = named("return_details")
        && !matches!(expr, r::Expr::Literal { .. })
    {
        return Err(invalid(
            span,
            "The return_details argument of AI.TRANSLATE must be a bool literal.",
        ));
    }
    Ok(match builtin {
        B::AiAgg => {
            if named("output_schema").is_some() {
                return Err(Error::unsupported(
                    "AI.AGG customized output schemas are unavailable in the measured BigQuery service",
                ));
            }
            Type::String
        }
        B::AiGenerate => match named("output_schema") {
            None => concrete(A::AiGenerateString),
            Some(expr) if matches!(literal(expr), Some(r::Value::Null)) => {
                concrete(A::AiGenerateString)
            }
            Some(expr) => Type::Struct(
                output_schema(
                    string(expr).ok_or_else(|| {
                        Error::unsupported(
                            "AI.GENERATE output_schema value unavailable during analysis",
                        )
                    })?,
                    span,
                )?
                .into(),
            ),
        },
        B::AiGenerateBool => concrete(A::AiGenerateBool),
        B::AiGenerateDouble => concrete(A::AiGenerateFloat64),
        B::AiGenerateInt => concrete(A::AiGenerateInt64),
        B::AiIf => Type::Bool,
        B::AiScore | B::AiSimilarity => Type::Float64,
        B::AiCountTokens => concrete(A::AiTokenCount),
        B::AiEmbed => concrete(A::AiEmbedding),
        B::AiClassify => match named("output_mode") {
            None => Type::String,
            Some(expr) if matches!(literal(expr), Some(r::Value::Null)) => {
                return Err(invalid(
                    span,
                    "output_mode must be specified for multi-label AI.CLASSIFY.",
                ));
            }
            Some(expr) => match string(expr) {
                Some("single") => Type::String,
                Some("multi") => concrete(A::ArrayString),
                _ => {
                    return Err(invalid(
                        span,
                        "output_mode must be one of (multi, single) for multi-label AI.CLASSIFY.",
                    ));
                }
            },
        },
        B::AiTranslate => match named("return_details").and_then(literal) {
            Some(r::Value::Bool(true)) => concrete(A::AiTranslateDetails),
            None if named("return_details").is_some() => {
                return Err(Error::unsupported(
                    "AI.TRANSLATE return_details value unavailable during analysis",
                ));
            }
            _ => Type::String,
        },
        _ => unreachable!("only product builtins declare computed results"),
    })
}
