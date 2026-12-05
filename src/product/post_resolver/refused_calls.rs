use super::*;
use crate::{BuiltinFunction, Function};

#[derive(Default)]
pub(super) struct CallChecks {
    pub(super) encryption: bool,
    pub(super) text_analysis: bool,
}

impl CallChecks {
    fn observe(&mut self, node: r::visit::Node<'_>) {
        match node.as_expr() {
            Some(r::Expr::FunctionCall {
                function: Function::Builtin(builtin),
                args,
                ..
            }) => {
                self.encryption |= super::encryption::checks_the_call(*builtin, args);
            }
            Some(r::Expr::AnalyticFunctionCall(call)) => {
                self.text_analysis |= call.function == Function::Builtin(BuiltinFunction::TfIdf);
            }
            _ => {}
        }
    }
}

pub(super) fn the_first_refused_function_call(nodes: &Nodes<'_>) -> Result<CallChecks> {
    let mut checks = CallChecks::default();
    let mut the_call_refusal = None;
    let mut the_aggregate_form_refusal = None;
    let mut nearest_neighbor_argument_refusal = None;
    let mut left_in_a_column_default = 0;
    for node in nodes.in_the_statement() {
        checks.observe(node);
        if left_in_a_column_default > 0 {
            left_in_a_column_default -= 1;
        } else if let r::visit::Node::ColumnDefaultValue(_) = node {
            left_in_a_column_default = nodes_a_rule_reads(node).count() - 1;
        } else if the_call_refusal.is_none() {
            the_call_refusal = builtin_call(node).and_then(|call| call.refusal());
        }
        if the_aggregate_form_refusal.is_none() {
            the_aggregate_form_refusal = the_aggregate_form_refusal_of(node);
        }
        if nearest_neighbor_argument_refusal.is_none() {
            nearest_neighbor_argument_refusal = nearest_neighbor_analytic_argument_refusal(node);
        }
        if the_call_refusal.is_some()
            && the_aggregate_form_refusal.is_some()
            && nearest_neighbor_argument_refusal.is_some()
        {
            break;
        }
    }
    if let Some(message) = the_call_refusal {
        return refuse(message);
    }
    if let Some(error) = nearest_neighbor_argument_refusal {
        return Err(error);
    }
    if let Some(message) = the_aggregate_form_refusal {
        return refuse(message);
    }
    Ok(checks)
}

fn nearest_neighbor_analytic_argument_refusal(node: r::visit::Node<'_>) -> Option<Error> {
    let r::Expr::AnalyticFunctionCall(call) = node.as_expr()? else {
        return None;
    };
    if call.function != Function::Builtin(BuiltinFunction::StNearestNeighbors) {
        return None;
    }
    let (index, arg) = call
        .args
        .iter()
        .enumerate()
        .skip(2)
        .find(|(_, arg)| !crate::analyzer::is_constant_expression(arg))?;
    if r::visit::Node::Expr(arg).descendants().any(|node| {
        matches!(
            node.as_expr(),
            Some(r::Expr::SubqueryExpr(_) | r::Expr::WithExpr(_))
        )
    }) {
        return Some(Error::unsupported(
            "an ST_NEAREST_NEIGHBORS analytic argument computed by a subquery or WITH expression",
        ));
    }
    Some(Error::product_restriction(
        None,
        format!(
            "Argument {} to analytic function 'st_nearest_neighbors' has to be a constant.",
            index + 1
        ),
    ))
}

fn the_aggregate_form_refusal_of(node: r::visit::Node<'_>) -> Option<String> {
    let r::Expr::AggregateFunctionCall(call) = node.as_expr()? else {
        return None;
    };
    let Function::Builtin(builtin) = call.function else {
        return None;
    };
    matches!(
        builtin,
        BuiltinFunction::ElementwiseAvg
            | BuiltinFunction::ElementwiseSum
            | BuiltinFunction::StNearestNeighbors
    )
    .then(|| {
        let name = builtin.name();
        debug_assert_eq!(
            name,
            crate::ascii::lower(name).as_str(),
            "BigQuery echoes the name ASCII-lower-cased and `builtin_functions!` already \
             registers it that way, so nothing lower-cases it a second time"
        );
        format!("{name} aggregate function is not supported.")
    })
}

struct BuiltinCall<'a> {
    builtin: BuiltinFunction,
    written_alias: r::WrittenAlias,
    args: &'a [r::Expr],
    error_mode: r::ErrorMode,
    function: &'a Function,
}

impl BuiltinCall<'_> {
    fn refusal(&self) -> Option<String> {
        self.safe_prefix_refusal()
            .or_else(|| self.not_yet_implemented_refusal())
            .or_else(|| self.element_type_refusal())
    }

    fn first_arg_type(&self) -> Option<&Type> {
        self.args.first().map(r::Expr::ty)
    }

    fn safe_prefix_refusal(&self) -> Option<String> {
        if self.error_mode != r::ErrorMode::SafeErrorMode {
            return None;
        }
        if self.builtin.bigquery_allows_safe_prefix()
            && !safe_refused_for_the_matched_overload(self.builtin, self.first_arg_type())
        {
            return None;
        }
        Some(safe_with_function_not_supported(
            &self.written_alias.echoed_name(self.function),
        ))
    }

    fn not_yet_implemented_refusal(&self) -> Option<String> {
        if self.error_mode == r::ErrorMode::DefaultErrorMode
            && matches!(
                self.builtin,
                BuiltinFunction::AeadEnvelopeEncrypt
                    | BuiltinFunction::AeadEnvelopeDecryptString
                    | BuiltinFunction::AeadEnvelopeDecryptBytes
            )
        {
            return Some(format!("Unsupported {} function.", self.builtin.sql_name()));
        }
        matches!(
            self.builtin,
            BuiltinFunction::ArrayIncludes
                | BuiltinFunction::ArrayIncludesAll
                | BuiltinFunction::ArrayIncludesAny
        )
        .then(|| {
            format!(
                "Function {} is not yet implemented.",
                self.builtin.name().to_ascii_uppercase()
            )
        })
    }

    fn element_type_refusal(&self) -> Option<String> {
        match self.builtin {
            BuiltinFunction::ArrayIsDistinct => {
                array_is_distinct_element_type_refusal(self.first_arg_type())
            }
            _ => None,
        }
    }
}

fn builtin_call(node: r::visit::Node<'_>) -> Option<BuiltinCall<'_>> {
    let r::Expr::FunctionCall {
        function,
        written_alias,
        args,
        error_mode,
        ..
    } = node.as_expr()?
    else {
        return None;
    };
    let Function::Builtin(builtin) = function else {
        return None;
    };
    Some(BuiltinCall {
        builtin: *builtin,
        written_alias: *written_alias,
        args,
        error_mode: *error_mode,
        function,
    })
}

fn safe_with_function_not_supported(name: &str) -> String {
    debug_assert_eq!(
        name,
        crate::ascii::lower(name).as_str(),
        "BigQuery echoes the name ASCII-lower-cased, and every spelling reaching here is a \
         registry name that already is: a builtin's canonical name, or an alias \
         `builtin_functions!` asserts lower-case. Nothing lower-cases it a second time, so a \
         mixed-case name here would reach the user as written"
    );
    format!("SAFE with function {name} is not supported.")
}

fn safe_refused_for_the_matched_overload(
    builtin: BuiltinFunction,
    first_arg: Option<&Type>,
) -> bool {
    let Some(first_arg) = first_arg else {
        return false;
    };
    let refused = match builtin {
        BuiltinFunction::Ascii => *first_arg == Type::Bytes,
        BuiltinFunction::Date => matches!(first_arg, Type::Date | Type::String),
        BuiltinFunction::Datetime => matches!(first_arg, Type::Datetime | Type::String),
        BuiltinFunction::Time => *first_arg == Type::Time,
        BuiltinFunction::Timestamp => *first_arg == Type::Timestamp,
        BuiltinFunction::AeadEncrypt
        | BuiltinFunction::AeadDecryptBytes
        | BuiltinFunction::DeterministicEncrypt
        | BuiltinFunction::DeterministicDecryptBytes => matches!(first_arg, Type::Struct(_)),
        BuiltinFunction::JsonExtract
        | BuiltinFunction::JsonExtractArray
        | BuiltinFunction::JsonExtractScalar
        | BuiltinFunction::JsonExtractStringArray
        | BuiltinFunction::JsonQuery
        | BuiltinFunction::JsonQueryArray
        | BuiltinFunction::JsonValue
        | BuiltinFunction::JsonValueArray => *first_arg == Type::String,
        BuiltinFunction::String => {
            matches!(first_arg, Type::Date | Type::Time | Type::Datetime)
        }
        _ => false,
    };
    debug_assert!(
        !refused || builtin.bigquery_allows_safe_prefix(),
        "`{}` reaches this table because the service's verdict splits *within* the name: the \
         overload named by the first argument's type is refused while another overload of the \
         same name is accepted, so the name-keyed verdict in `builtin_functions!` must stay \
         permissive or this table would be unreachable behind it. Dry runs against \
         bigquerytest-503519, 2026-08-13 for ASCII and 2026-08-19 for the rest: \
         `SAFE.ASCII('a')`, `SAFE.JSON_VALUE(JSON '1')`, `SAFE.STRING(TIMESTAMP '2020-01-01 \
         00:00:00')` and `SAFE.STRING(JSON '\"a\"')` are accepted, while `SAFE.ASCII(b'a')`, \
         `SAFE.JSON_VALUE('{{\"a\":1}}', '$.a')` (with its seven JSON siblings, and with an \
         untyped NULL first argument, which binds the STRING overload), `SAFE.STRING(DATE \
         '2020-01-01')`, `SAFE.STRING(TIME '12:00:00')` and `SAFE.STRING(DATETIME '2020-01-01 \
         00:00:00')` each answer `SAFE with function <name> is not supported.`",
        builtin.name()
    );
    refused
}

fn array_is_distinct_element_type_refusal(first_arg: Option<&Type>) -> Option<String> {
    let Some(array @ Type::Array(element)) = first_arg else {
        return None;
    };
    match element.as_ref() {
        Type::Range(_) => Some(format!(
            "Array of element type {} is not supported by ARRAY_IS_DISTINCT",
            element.external_name()
        )),
        Type::Float64 | Type::Struct(_) | Type::Interval => Some(format!(
            "Type {} is not supported by ARRAY_IS_DISTINCT function.",
            array.debug_string()
        )),
        Type::Int32
        | Type::Int64
        | Type::Uint32
        | Type::Uint64
        | Type::Bool
        | Type::Float32
        | Type::String
        | Type::Bytes
        | Type::Date
        | Type::DatePart
        | Type::NormalizeMode
        | Type::Enum(_)
        | Type::Array(_)
        | Type::Proto(_)
        | Type::Timestamp
        | Type::Time
        | Type::Datetime
        | Type::Geography
        | Type::Numeric
        | Type::BigNumeric
        | Type::Json
        | Type::GraphElement(_)
        | Type::Uuid
        | Type::GraphPath(_)
        | Type::Measure(_) => None,
    }
}
