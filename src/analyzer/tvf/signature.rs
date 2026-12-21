use super::*;
use crate::analyzer::is_internal_alias;
use std::fmt::Write as _;

pub(super) enum SignatureMismatch {
    Signature(String),
    Argument { index: usize, reason: String },
    BadArgument { index: usize, message: String },
    Unsupported(&'static str),
}

pub(super) fn wrong_argument_kind(
    sql_name: &str,
    index: usize,
    argument_name: Option<&str>,
    slot: ArgumentSlot,
    expr: &ast::Expr,
) -> Error {
    let mut argument_id = (index + 1).to_string();
    if let Some(name) = argument_name {
        let _ = write!(argument_id, " ('{name}')");
    }
    let requirement = match slot {
        ArgumentSlot::Relation => "must be a relation (i.e. table subquery)",
        ArgumentSlot::Model => "must be a model specified with the MODEL keyword",
        ArgumentSlot::Connection => "must be a connection specified with the CONNECTION keyword",
        ArgumentSlot::Descriptor { .. } => "must be a DESCRIPTOR",
        ArgumentSlot::Scalar => unreachable!("a scalar slot reads any expression as an expression"),
    };
    let mut message =
        format!("Table-valued function {sql_name} argument {argument_id} {requirement}");
    if slot == ArgumentSlot::Relation
        && let ast::Expr::Path(path) = expr
    {
        let table_name = path.to_sql();
        let _ = write!(
            message,
            "; if you meant to refer to table {table_name} then add the TABLE keyword before the \
             table name (i.e. TABLE {table_name})"
        );
    }
    Error::invalid_clause_argument(Some(expr.span()), message)
}

fn relation_argument_types(names: Option<&[NamedColumn]>) -> String {
    let columns: Vec<String> = names
        .unwrap_or_default()
        .iter()
        .map(|named| {
            if is_internal_alias(&named.name) {
                named.column.ty.to_string()
            } else {
                format!("{} {}", named.name, named.column.ty)
            }
        })
        .collect();
    format!("TABLE<{}>", columns.join(", "))
}

pub(super) fn arity_mismatch(
    signature: &TableValuedFunctionSignature,
    found: usize,
    implicit_index: Option<usize>,
) -> Option<SignatureMismatch> {
    let wanted = signature
        .arguments
        .iter()
        .filter(|argument| !argument.optional)
        .count();
    let maximum = signature.arguments.len();
    if (wanted..=maximum).contains(&found) {
        return None;
    }
    let counted = if implicit_index == Some(0) {
        " (including pipe input table)"
    } else {
        ""
    };
    let bound = if wanted > found {
        format!(
            "Signature requires at least {wanted} argument{}",
            plural(wanted)
        )
    } else {
        format!(
            "Signature accepts at most {maximum} argument{}",
            plural(maximum)
        )
    };
    Some(SignatureMismatch::Signature(format!(
        "{bound}, found {found} argument{}{counted}",
        plural(found)
    )))
}

pub(super) fn match_tvf_signature(
    signature: &TableValuedFunctionSignature,
    resolutions: &[&TvfArgumentResolution],
) -> Result<std::result::Result<TvfMatchCost, SignatureMismatch>> {
    let mut cost = TvfMatchCost::default();
    for (index, (resolution, expected)) in resolutions.iter().zip(&signature.arguments).enumerate()
    {
        match (&resolution.argument, &expected.kind) {
            (r::TvfArgument::Omitted, _) if expected.optional => {}
            (r::TvfArgument::Expr(_), TableValuedFunctionArgumentKind::AnyScalar) => {}
            (r::TvfArgument::Expr(expr), TableValuedFunctionArgumentKind::Scalar(ty)) => {
                if !types::implicitly_coerces_to(expr, ty)? {
                    return Ok(Err(SignatureMismatch::Argument {
                        index,
                        reason: unable_to_coerce(
                            &argument_user_facing_name(expr),
                            &ty.short_type_name(),
                        ),
                    }));
                }
                cost.charge(expr, ty);
            }
            (r::TvfArgument::Relation(_), TableValuedFunctionArgumentKind::AnyRelation) => {}
            (
                r::TvfArgument::Relation(_),
                TableValuedFunctionArgumentKind::RelationWithSchema {
                    columns,
                    extra_input_columns_allowed,
                },
            ) => {
                if let Err(mismatch) =
                    match_relation_schema(resolution, columns, *extra_input_columns_allowed, index)
                {
                    return Ok(Err(mismatch));
                }
            }
            (r::TvfArgument::Model(_), TableValuedFunctionArgumentKind::AnyModel)
            | (r::TvfArgument::Connection(_), TableValuedFunctionArgumentKind::AnyConnection)
            | (
                r::TvfArgument::Descriptor(_),
                TableValuedFunctionArgumentKind::AnyDescriptor { .. },
            ) => {}
            _ => {
                return Ok(Err(SignatureMismatch::Argument {
                    index,
                    reason: format!(
                        "expected {}, found {}",
                        slot_user_facing_name(&expected.kind),
                        input_user_facing_name(resolution)
                    ),
                }));
            }
        }
    }
    Ok(Ok(cost))
}

fn slot_user_facing_name(kind: &TableValuedFunctionArgumentKind) -> String {
    match kind {
        TableValuedFunctionArgumentKind::Scalar(ty) => ty.short_type_name(),
        TableValuedFunctionArgumentKind::AnyScalar => "ANY".to_owned(),
        TableValuedFunctionArgumentKind::AnyRelation
        | TableValuedFunctionArgumentKind::RelationWithSchema { .. } => "TABLE".to_owned(),
        TableValuedFunctionArgumentKind::AnyModel => "MODEL".to_owned(),
        TableValuedFunctionArgumentKind::AnyConnection => "CONNECTION".to_owned(),
        TableValuedFunctionArgumentKind::AnyDescriptor { .. } => "DESCRIPTOR".to_owned(),
    }
}

fn input_user_facing_name(resolution: &TvfArgumentResolution) -> String {
    match &resolution.argument {
        r::TvfArgument::Omitted => "NULL".to_owned(),
        r::TvfArgument::Expr(expr) => argument_user_facing_name(expr),
        r::TvfArgument::Relation(_) => {
            relation_argument_types(resolution.relation_names.as_deref())
        }
        r::TvfArgument::Model(_) => "MODEL".to_owned(),
        r::TvfArgument::Connection(_) => "CONNECTION".to_owned(),
        r::TvfArgument::Descriptor(_) => "INT64".to_owned(),
    }
}

pub(super) fn signature_text(
    sql_name: &str,
    signature: &TableValuedFunctionSignature,
    with_argument_names: bool,
) -> String {
    let arguments: Vec<String> = signature
        .arguments
        .iter()
        .map(|argument| {
            let slot = match &argument.kind {
                TableValuedFunctionArgumentKind::RelationWithSchema { columns, .. } => {
                    relation_schema_text(columns)
                }
                TableValuedFunctionArgumentKind::AnyScalar
                    if r::BuiltinTableValuedFunction::lookup(sql_name).is_some() =>
                {
                    "T1".to_owned()
                }
                other => slot_user_facing_name(other),
            };
            let text = match (with_argument_names, argument.name.as_deref()) {
                (true, Some(name)) => format!("{name} => {slot}"),
                _ => slot,
            };
            if argument.optional {
                format!("[{text}]")
            } else {
                text
            }
        })
        .collect();
    format!("{sql_name}({})", arguments.join(", "))
}

/// Renders a relation schema as it appears in signatures and error messages, for
/// example `TABLE<a INT64, b STRING>`.
pub fn relation_schema_text(columns: &[Column]) -> String {
    let listed: Vec<String> = columns
        .iter()
        .map(|column| format!("{} {}", column.name(), column.ty()))
        .collect();
    format!("TABLE<{}>", listed.join(", "))
}

fn input_argument_types_text(
    resolutions: &[&TvfArgumentResolution],
    implicit_index: Option<usize>,
) -> String {
    let listed: Vec<String> = resolutions
        .iter()
        .enumerate()
        .map(|(index, resolution)| {
            let name = input_user_facing_name(resolution);
            if Some(index) == implicit_index {
                format!("{name} (from pipe input)")
            } else {
                name
            }
        })
        .collect();
    listed.join(", ")
}

/// A call being matched to the signatures of its function.
pub(super) struct Call<'a> {
    pub(super) tvf: &'a ast::Tvf,
    pub(super) sql_name: &'a str,
    /// Whether the catalog provides the function, whose calls leave trailing omitted arguments out.
    pub(super) is_catalog_function: bool,
    pub(super) argument_names: &'a [Option<WrittenName<'a>>],
    /// The slot that the input table of a pipe `CALL` fills.
    pub(super) implicit_index: Option<usize>,
}

pub(super) fn tvf_signature_error(
    call: &Call<'_>,
    signatures: &[TableValuedFunctionSignature],
    mismatches: &[SignatureMismatch],
    resolutions: &[&TvfArgumentResolution],
) -> Error {
    let Call {
        tvf,
        sql_name,
        argument_names,
        implicit_index,
        ..
    } = *call;
    let ([signature], [mismatch]) = (signatures, mismatches) else {
        return Error::no_matching_signature(
            Some(tvf.span),
            format!(
                "No matching signature for table valued function : {sql_name}. Supported \
                 Signatures: {}",
                signatures
                    .iter()
                    .map(|signature| signature_text(sql_name, signature, true))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        );
    };
    let reason = match mismatch {
        SignatureMismatch::Unsupported(feature) => return Error::unsupported(*feature),
        SignatureMismatch::BadArgument { index, message } => {
            return Error::no_matching_signature(
                resolutions[*index].span.or(Some(tvf.span)),
                format!(
                    "{message} of {}",
                    signature_text(sql_name, signature, false)
                ),
            );
        }
        SignatureMismatch::Argument { index, reason } => {
            let named = r::BuiltinTableValuedFunction::lookup(sql_name).is_none()
                && tvf_argument_slots(&signature.arguments, argument_names, implicit_index)
                    .iter()
                    .zip(argument_names)
                    .any(|(slot, entry)| slot == index && entry.is_some());
            let name = named
                .then(|| signature.arguments[*index].name.as_deref())
                .flatten();
            at_argument(name, *index, reason)
        }
        SignatureMismatch::Signature(reason) => reason.clone(),
    };
    let mut message = format!(
        "No matching signature for {}",
        crate::analyzer::name_strs(&tvf.name).join(".")
    );
    if resolutions.is_empty() {
        message.push_str(" with no arguments");
    } else {
        message.push_str("\n  Argument types: ");
        message.push_str(&input_argument_types_text(resolutions, implicit_index));
    }
    message.push_str("\n  Signature: ");
    message.push_str(&signature_text(sql_name, signature, true));
    message.push_str("\n    ");
    message.push_str(&reason);
    Error::no_matching_signature(Some(tvf.span), message)
}

#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TvfMatchCost {
    non_literals_coerced: u32,
    non_literals_distance: u32,
    literals_coerced: u32,
    literals_distance: u32,
}

impl TvfMatchCost {
    fn charge(&mut self, argument: &r::Expr, target: &Type) {
        if argument.ty().equals(target) {
            return;
        }
        let untyped =
            types::is_untyped_argument(argument) || types::is_untyped_empty_array(argument);
        let distance = if untyped {
            1
        } else {
            types::coercion_cost(argument.ty(), target)
        };
        if untyped || types::is_literal(argument) {
            self.literals_coerced += 1;
            self.literals_distance += distance;
        } else {
            self.non_literals_coerced += 1;
            self.non_literals_distance += distance;
        }
    }
}
