use crate::analyzer::Analyzer;
use crate::ast;
use crate::catalog::{
    Column, TableValuedFunctionArgument, TableValuedFunctionResult, TableValuedFunctionSignature,
};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;

pub(super) fn signature() -> TableValuedFunctionSignature {
    TableValuedFunctionSignature {
        arguments: vec![
            TableValuedFunctionArgument::positional(Type::String),
            TableValuedFunctionArgument::positional(Type::String),
            TableValuedFunctionArgument::positional(Type::String).optional(None),
        ],
        result: TableValuedFunctionResult::AnyRelation,
    }
}

pub(super) fn check_first_argument(tvf: &ast::Tvf, argument: &r::TvfArgument) -> Result<()> {
    let written = &tvf.args[0];
    let written_reference = matches!(
        &written.value,
        ast::TvfArgumentValue::Expr(expr)
            if matches!(expr.unparenthesized(),
                ast::Expr::StringLiteral { .. }
                | ast::Expr::NamedParameter { .. }
                | ast::Expr::PositionalParameter { .. }
                | ast::Expr::Path(_))
    );
    let Some(expr) = argument.as_expr().filter(|expr| {
        written_reference
            && *expr.ty() == Type::String
            && matches!(
                expr,
                r::Expr::Literal { .. } | r::Expr::Parameter { .. } | r::Expr::Constant { .. }
            )
    }) else {
        return Err(Error::invalid_clause_argument(
            Some(written.span),
            "Unexpected TVF argument type found, expecting literal, query parameter, or variable \
             of type STRING",
        ));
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

pub(super) fn check_first_argument_syntax(analyzer: &Analyzer<'_>, tvf: &ast::Tvf) -> Result<()> {
    let Some(argument) = tvf.args.first() else {
        return Ok(());
    };
    let valid = match &argument.value {
        ast::TvfArgumentValue::Expr(expr) => match expr.unparenthesized() {
            ast::Expr::StringLiteral { .. } | ast::Expr::PositionalParameter { .. } => true,
            ast::Expr::NamedParameter { name, span } => {
                if let crate::QueryParameters::Named(parameters)
                | crate::QueryParameters::UndeclaredNamed(parameters) =
                    analyzer.analyze_options.query_parameters()
                {
                    let reason = match parameters.get(&name.name) {
                        Some(Type::String) => None,
                        Some(_) => Some("should be of type STRING"),
                        None => Some("not found"),
                    };
                    if let Some(reason) = reason {
                        return Err(Error::invalid_clause_argument(
                            Some(*span),
                            format!(
                                "Unexpected TVF argument, query parameter `{}` {reason}",
                                name.name
                            ),
                        ));
                    }
                }
                true
            }
            ast::Expr::Path(path) => {
                let names = crate::analyzer::name_strs(path);
                match analyzer.catalog.find_constant(&names) {
                    Ok((constant, consumed)) if consumed == names.len() => {
                        let reason = if *constant.ty() != Type::String {
                            Some("should be of type STRING")
                        } else if constant.value() == Some(&r::Value::Null) {
                            Some("value should be non-NULL")
                        } else {
                            None
                        };
                        if let Some(reason) = reason {
                            return Err(Error::invalid_clause_argument(
                                Some(path.span),
                                format!(
                                    "Unexpected TVF argument, variable `{}` {reason}",
                                    names.join(".")
                                ),
                            ));
                        }
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        },
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(Error::invalid_clause_argument(
            Some(argument.span),
            "Unexpected TVF argument type found, expecting literal, query parameter, or variable \
             of type STRING",
        ))
    }
}

pub(super) fn resolve(
    analyzer: &Analyzer<'_>,
    arguments: &[r::TvfArgument],
) -> Result<Vec<Column>> {
    let connection = arguments[0]
        .as_expr()
        .expect("the connection argument matched STRING");
    let query = arguments[1]
        .as_expr()
        .expect("the query argument matched STRING");
    let options = arguments.get(2).and_then(r::TvfArgument::as_expr);
    crate::analyzer::catalog_hit(
        analyzer
            .catalog
            .resolve_external_query(connection, query, options),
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
