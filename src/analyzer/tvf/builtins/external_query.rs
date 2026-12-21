use super::super::{is_constant_string, unexpected_argument_type};
use super::BuiltinCall;
use crate::analyzer::Analyzer;
use crate::ast;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            Argument::positional(Type::String),
            Argument::positional(Type::String),
            Argument::positional(Type::String).optional(None),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(in crate::analyzer::tvf) fn check_connection_argument(
    source: &ast::TvfArgument,
    argument: &r::TvfArgument,
) -> Result<()> {
    let is_named_or_literal = matches!(
        &source.value,
        ast::TvfArgumentValue::Expr(expr)
            if matches!(expr.unparenthesized(),
                ast::Expr::StringLiteral { .. }
                | ast::Expr::NamedParameter { .. }
                | ast::Expr::PositionalParameter { .. }
                | ast::Expr::Path(_))
    );
    let Some(expr) = argument
        .as_expr()
        .filter(|expr| is_named_or_literal && is_constant_string(expr))
    else {
        return Err(unexpected_argument_type(source.span));
    };
    if let Some(r::Value::String(connection)) = crate::analyzer::folded_constant(expr).as_deref() {
        if connection.is_empty() {
            return Err(Error::external_query_connection(
                None,
                "Connection name cannot be missing or empty.",
            ));
        }
        if !connection_name_has_supported_form(connection) {
            return Err(Error::external_query_connection(
                None,
                "Connection name should conform to the pattern: \
                 projects/{project_id=*}/locations/{location_id=*}/connections/{connection_id=*}",
            ));
        }
    }
    Ok(())
}

/// Checks the source form of the connection argument, and the parameter or variable it names,
/// before any argument is resolved.
pub(super) fn check_first_argument_syntax(analyzer: &Analyzer<'_>, tvf: &ast::Tvf) -> Result<()> {
    let Some(argument) = tvf.args.first() else {
        return Ok(());
    };
    let ast::TvfArgumentValue::Expr(expr) = &argument.value else {
        return Err(unexpected_argument_type(argument.span));
    };
    let (span, name, reason) = match expr.unparenthesized() {
        ast::Expr::StringLiteral { .. } | ast::Expr::PositionalParameter { .. } => return Ok(()),
        ast::Expr::NamedParameter { name, span } => {
            let (crate::QueryParameters::Named(parameters)
            | crate::QueryParameters::UndeclaredNamed(parameters)) =
                analyzer.analyze_options.query_parameters()
            else {
                return Ok(());
            };
            let reason = match parameters.get(&name.name) {
                Some(Type::String) => return Ok(()),
                Some(_) => "should be of type STRING",
                None => "not found",
            };
            (*span, format!("query parameter `{}`", name.name), reason)
        }
        ast::Expr::Path(path) => {
            let names = crate::analyzer::name_strs(path);
            let constant = match analyzer.catalog.find_constant(&names) {
                Ok((constant, consumed)) if consumed == names.len() => constant,
                _ => return Err(unexpected_argument_type(argument.span)),
            };
            let reason = if *constant.ty() != Type::String {
                "should be of type STRING"
            } else if constant.value() == Some(&r::Value::Null) {
                "value should be non-NULL"
            } else {
                return Ok(());
            };
            (path.span, format!("variable `{}`", names.join(".")), reason)
        }
        _ => return Err(unexpected_argument_type(argument.span)),
    };
    Err(Error::invalid_clause_argument(
        Some(span),
        format!("Unexpected TVF argument, {name} {reason}"),
    ))
}

pub(super) fn resolve(analyzer: &Analyzer<'_>, call: &BuiltinCall<'_>) -> Result<Vec<Column>> {
    let (Some(connection), Some(query)) = (call.expr(0), call.expr(1)) else {
        unreachable!("the signature requires two strings")
    };
    crate::analyzer::catalog_hit(
        analyzer
            .catalog
            .resolve_external_query(connection, query, call.expr(2)),
        None,
    )?
    .ok_or_else(|| {
        Error::unsupported(
            "EXTERNAL_QUERY result schema is unavailable from the catalog's external query \
             provider",
        )
    })
}

fn connection_name_has_supported_form(name: &str) -> bool {
    if !name.contains('/') {
        return name.contains('.');
    }
    let parts: Vec<_> = name.split('/').collect();
    matches!(
        parts.as_slice(),
        ["projects", _, "locations", _, "connections", _]
    )
}
