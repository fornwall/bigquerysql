use crate::analyzer::types::is_literal;
use crate::ascii::{AsciiCase as _, EqIgnoreCase as _};
use crate::stable_sort;
use std::collections::HashSet;
use std::sync::Arc;

use super::argument_type::BuiltinArgumentType as A;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction as B;
use crate::resolved as r;
use crate::types::{StructField, Type};

use super::constraint::remove_wrapping_casts;
use super::matcher::{Matched, input_argument_type};

fn literal(expr: &r::Expr) -> Option<&r::Value> {
    remove_wrapping_casts(expr).as_literal()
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

/// The rules BigQuery applies to its generative functions after matching a signature.
pub(super) fn check_generative(
    builtin: B,
    matched: &Matched,
    args: &[r::Expr],
    span: Span,
) -> Result<()> {
    if !builtin.name().starts_with("ai.") {
        return Ok(());
    }
    let named = |name: &str| matched.named(args, name);
    let not_null =
        |name: &str| named(name).filter(|value| !matches!(literal(value), Some(r::Value::Null)));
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
    let contents: &[&str] = match builtin {
        B::AiEmbed => &["content"],
        B::AiSimilarity => &["content1", "content2"],
        _ => &[],
    };
    for ((arg, field), ordinal) in args.iter().zip(contents).zip(["first", "second"]) {
        let ty = arg.ty();
        let is_struct = matches!(ty, Type::Struct(_));
        let embeds = builtin == B::AiEmbed;
        if !is_struct && *ty != Type::String && !(embeds && *ty == Type::Json) {
            reject!(
                span,
                "The {ordinal} argument to {} must be a string or ObjectRef struct.",
                builtin.name()
            );
        }
        if embeds && named("endpoint").is_some() == named("model").is_some() {
            reject!(
                span,
                "ai.embed requires exactly one of 'endpoint' or 'model' argument."
            );
        }
        if is_struct && !named_object_ref(ty) {
            reject!(
                span,
                "Unsupported type {} for field `{field}`. Supported types are STRING or ObjectRef.",
                ty.short_type_name()
            );
        }
    }
    for parameter in ["connection_id", "endpoint"] {
        let Some(expr) = named(parameter).filter(|_| builtin != B::AiCountTokens) else {
            continue;
        };
        match string(expr) {
            Some(name) if parameter == "connection_id" => {
                crate::analyzer::connection::check_name(name)?;
            }
            Some(_) => {}
            None => {
                reject!(
                    span,
                    "The {parameter} argument of {} must be a string literal.",
                    builtin.name()
                );
            }
        }
    }
    if matches!(builtin, B::AiIf | B::AiScore | B::AiClassify) && not_null("model_params").is_some()
    {
        reject!(span, "'model_params' parameter is not supported.");
    }
    if let Some(mode) = not_null("optimization_mode")
        && !string(mode).is_some_and(|mode| {
            mode.eq_ignore_case("MINIMIZE_COST") || mode.eq_ignore_case("MAXIMIZE_QUALITY")
        })
    {
        reject!(
            span,
            "optimization_mode must be one of (MINIMIZE_COST, MAXIMIZE_QUALITY)."
        );
    }
    if !named("max_error_ratio").is_none_or(is_literal) {
        reject!(
            span,
            "The max_error_ratio argument to {} must be a double literal.",
            builtin.name()
        );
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
            reject!(
                span,
                "The categories argument to ai.classify must be an array of string or array of \
                 struct with two string fields for label and description."
            );
        }
    }
    if matches!(builtin, B::AiIf | B::AiClassify) {
        if let Some(expr) = not_null("examples") {
            let expected_label = if builtin == B::AiIf {
                Type::Bool
            } else {
                Type::String
            };
            let valid = matches!(expr.ty(), Type::Array(element) if matches!(element.as_ref(), Type::Struct(fields) if fields.len() == 2 && (fields[0].ty == Type::String || fields[0].ty.equivalent(A::ObjectRef.concrete())) && fields[1].ty == expected_label));
            if !valid {
                reject!(
                    span,
                    "The examples argument to {} must be an array of struct with two fields for \
                     content values and labels. The content values can be string or objectref.",
                    builtin.name()
                );
            }
        }
        if matches!(not_null("embeddings"), Some(r::Expr::Literal { .. })) {
            reject!(
                span,
                "The embeddings argument of {} cannot be literal.",
                builtin.name()
            );
        }
    }
    if builtin == B::AiTranslate && !named("return_details").is_none_or(is_literal) {
        reject!(
            span,
            "The return_details argument of AI.TRANSLATE must be a bool literal."
        );
    }
    Ok(())
}

/// The rules BigQuery applies to its machine learning functions after matching a signature.
pub(super) fn check(builtin: B, args: &[r::Expr], span: Span) -> Result<()> {
    let name = || builtin.name().to_upper();
    let exact_input = || {
        let expected = builtin.signatures()[0].params[0].ty.concrete();
        let given = input_argument_type(&args[0]);
        if given == expected {
            return Ok(());
        }
        Err(invalid!(
            span,
            "The 1st argument of {} should be {}, but is {}",
            name(),
            expected.short_type_name(),
            given.short_type_name()
        ))
    };
    let not_constant = |subject: &str| {
        if is_literal(&args[0]) {
            reject!(span, "The {subject} of {} cannot be a constant", name());
        }
        Ok(())
    };
    // The argument at `index` sets how often a value must occur, and the next one the number of
    // values kept.
    let counts = |index: usize| {
        for (index, minimum) in [(index, 1), (index + 1, 0)] {
            if let Some(value) = args.get(index).and_then(integer)
                && value < minimum
            {
                let ordinal = ["1st", "2nd", "3rd", "4th"][index];
                reject!(
                    span,
                    "{}'s {ordinal} argument should be >= {minimum}, but is {value}",
                    name()
                );
            }
        }
        Ok(())
    };
    match builtin {
        B::MlMaxAbsScaler | B::MlMinMaxScaler | B::MlStandardScaler => not_constant("input"),
        B::MlQuantileBucketize => not_constant("first argument"),
        B::MlRobustScaler => {
            not_constant("1st argument")?;
            let Some(r::Expr::Literal {
                value: r::Value::Array(range),
                has_explicit_type: false,
                ..
            }) = args.get(1)
            else {
                return Ok(());
            };
            let problem = match range[..] {
                [] => return Ok(()),
                [r::Value::Int64(min), r::Value::Int64(max)]
                    if min < 1 || min >= max || max > 99 =>
                {
                    format!(
                        "should be 0 < q_min <  q_max < 100, but is q_min: {min}, q_max: {max}."
                    )
                }
                [r::Value::Int64(_), r::Value::Int64(_)] => return Ok(()),
                [_, _] => "can only contain valid non-NULL INT64.".to_owned(),
                _ => format!(
                    "should be a non-null 2-elements ARRAY<INT64>, but its length is {}.",
                    range.len()
                ),
            };
            Err(invalid!(
                span,
                "The quantile_range of ML.ROBUST_SCALER {problem}"
            ))
        }
        B::MlTfIdf | B::TfIdf => exact_input(),
        B::MlBagOfWords | B::MlLabelEncoder | B::MlMultiHotEncoder => {
            exact_input()?;
            not_constant("1st argument")?;
            counts(1)
        }
        B::MlOneHotEncoder => {
            exact_input()?;
            not_constant("1st argument")?;
            match args.get(1).and_then(string) {
                Some(drop) if !matches!(drop, "none" | "most_frequent") => Err(invalid!(
                    span,
                    "ML.ONE_HOT_ENCODER's 2nd argument can only be 'none' or 'most_frequent', but \
                     is {drop}"
                )),
                _ => counts(2),
            }
        }
        B::MlImputer => {
            not_constant("1st argument")?;
            let numeric_input = args[0].ty() != &Type::String;
            match string(&args[1]) {
                Some("mean" | "median") if !numeric_input => Err(invalid!(
                    span,
                    "The 'mean' and 'median' of ML.IMPUTER can only be used with numerical input, \
                     but is used with STRING"
                )),
                None | Some("mean" | "median" | "most_frequent") => Ok(()),
                Some(strategy) => Err(invalid!(
                    span,
                    "The strategy of ML.IMPUTER should be among 'mean', 'median' and \
                     'most_frequent', but is {strategy}"
                )),
            }
        }
        B::MlBucketize if !matches!(args[1].ty(), Type::Array(element) if element.is_numeric()) => {
            Err(invalid!(
                span,
                "Argument 2 to ML.BUCKETIZE should be numerical array"
            ))
        }
        B::MlBucketize if matches!(literal(&args[1]), Some(r::Value::Array(points)) if points.is_empty()) => {
            Err(invalid!(
                span,
                "Argument 2 to ML.BUCKETIZE should be non-empty array"
            ))
        }
        B::MlLpNorm if vector_kind(input_argument_type(&args[0])).is_none() => Err(invalid!(
            span,
            "The 1st input of ML.LP_NORM should be ARRAY<NUMERICAL>, ARRAY<STRUCT<INT64, \
             NUMERICAL>> or ARRAY<STRUCT<STRING, NUMERICAL>> type."
        )),
        B::MlDistance => {
            let first = vector_kind(args[0].ty());
            if first.is_some() && first == vector_kind(args[1].ty()) {
                return Ok(());
            }
            Err(invalid!(
                span,
                "Argument 1 and argument 2 to ML.DISTANCE should be both ARRAY<NUMERICAL> types \
                 or both ARRAY<STRUCT<INT64, NUMERICAL>> types or both ARRAY<STRUCT<STRING, \
                 NUMERICAL>> types."
            ))
        }
        _ => Ok(()),
    }
}

fn expansion(builtin: B, args: &[r::Expr], span: Span) -> Result<Type> {
    let name = builtin.name().to_upper();
    let Type::Struct(fields) = args[0].ty() else {
        unreachable!("the signature requires STRUCT")
    };
    let cross = builtin == B::MlFeatureCross;
    if (cross && !(2..=10).contains(&fields.len())) || (!cross && !(1..=10).contains(&fields.len()))
    {
        let message = if cross {
            "Argument 1 STRUCT to ML.FEATURE_CROSS must have at least 2 and at most 10 fields"
        } else {
            "Argument 1 STRUCT to ML.POLYNOMIAL_EXPAND should contain more than 0 and less than 10 \
             fields"
        };
        reject!(span, "{message}");
    }
    let mut names = HashSet::new();
    for (index, field) in fields.iter().enumerate() {
        if field.name.as_deref().unwrap_or("").is_empty() {
            reject!(
                span,
                "Field {index} in the argument 1 STRUCT to {name} should be explicitly assigned a \
                 name"
            );
        }
        if cross
            && !matches!(
                field.ty,
                Type::String | Type::Bool | Type::Date | Type::Datetime
            )
        {
            reject!(
                span,
                "{} type of field {index} in the argument 1 STRUCT to ML.FEATURE_CROSS is not \
                 supported. Currently the function supports STRING, BOOL, DATE, DATETIME types. \
                 For other types, please CAST to STRING first",
                field.ty
            );
        }
        if !cross && !field.ty.is_numeric() {
            reject!(
                span,
                "Field {index} in the argument 1 STRUCT to ML.POLYNOMIAL_EXPAND should be of \
                 numerical type"
            );
        }
        if !names.insert(field.name.as_deref().unwrap_or("").to_lower()) {
            reject!(
                span,
                "Duplicate field '{}' is not allowed in the argument 1 STRUCT to {name}",
                field.name.as_deref().unwrap_or("")
            );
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

/// Whether `ty` is an `ObjectRef`, by the names and types of its fields.
fn named_object_ref(ty: &Type) -> bool {
    ty.equals(A::ObjectRef.concrete())
}

fn prompt(builtin: B, expr: &r::Expr, span: Span) -> Result<()> {
    match expr.ty() {
        ty if ty.equivalent(A::ObjectRef.concrete()) => Ok(()),
        Type::String => Ok(()),
        Type::Struct(fields) => {
            for field in fields.iter() {
                let allowed = field.ty == Type::String
                    || named_object_ref(&field.ty)
                    || matches!(&field.ty, Type::Array(element) if element.as_ref() == &Type::String || named_object_ref(element));
                if !allowed {
                    reject!(
                        span,
                        "Unsupported type {} for field `{}`. Supported types are STRING or \
                         ObjectRef.; An ARRAY of these types is also supported.",
                        field.ty.short_type_name(),
                        field.name.as_deref().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        _ => Err(invalid!(
            span,
            "The first argument to {} must be a string or a struct.",
            builtin.name()
        )),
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
        let mut names = HashSet::new();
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

pub(super) fn result(builtin: B, matched: &Matched, args: &[r::Expr], span: Span) -> Result<Type> {
    let named = |name: &str| matched.named(args, name);
    let ty = match builtin {
        B::MlFeatureCross | B::MlPolynomialExpand => return expansion(builtin, args, span),
        B::RegexpExtractGroups => return super::regexp_groups::result(args, span),
        B::MlNormalizer => {
            let written = input_argument_type(&args[0]);
            match vector_kind(written) {
                Some(VectorKind::Dense) => A::ArrayFloat64,
                Some(VectorKind::Int64) => A::MlSparse,
                Some(VectorKind::String) => A::ArrayIndexValue,
                None => reject!(
                    span,
                    "Argument 1 to ML.NORMALIZER should be of type ARRAY<numerical>, \
                     ARRAY<STRUCT<INT64, numerical>> or ARRAY<STRUCT<STRING, numerical>>, but is \
                     {written}."
                ),
            }
        }
        B::AiGenerateBool => A::AiGenerateBool,
        B::AiGenerateDouble => A::AiGenerateFloat64,
        B::AiGenerateInt => A::AiGenerateInt64,
        B::AiAgg => {
            return Err(Error::unsupported(
                "AI.AGG with a customized output_schema (BigQuery did not offer it when tested)",
            ));
        }
        B::AiGenerate => match named("output_schema") {
            Some(expr) if !matches!(literal(expr), Some(r::Value::Null)) => {
                let schema = string(expr).ok_or_else(|| {
                    Error::unsupported(
                        "AI.GENERATE output_schema value unavailable during analysis",
                    )
                })?;
                return Ok(Type::Struct(output_schema(schema, span)?.into()));
            }
            _ => A::AiGenerateString,
        },
        B::AiClassify => match named("output_mode").and_then(literal) {
            Some(r::Value::Null) => {
                reject!(
                    span,
                    "output_mode must be specified for multi-label AI.CLASSIFY."
                );
            }
            Some(r::Value::String(mode)) if mode == "single" => A::String,
            Some(r::Value::String(mode)) if mode == "multi" => A::ArrayString,
            _ => {
                reject!(
                    span,
                    "output_mode must be one of (multi, single) for multi-label AI.CLASSIFY."
                );
            }
        },
        B::AiTranslate => match named("return_details").and_then(literal) {
            Some(r::Value::Bool(true)) => A::AiTranslateDetails,
            _ => A::String,
        },
        _ => unreachable!("only BigQuery builtins declare computed results"),
    };
    Ok(ty.concrete().clone())
}
