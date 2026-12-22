use super::ResolvedTvfCall;
use crate::analyzer::{Analyzer, Scope, SharedNames};
use crate::ast;
use crate::catalog::TableValuedFunctionArgument;
use crate::error::Result;
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;

mod external_object_transform;
mod external_query;
mod gap_fill;
mod history;
mod range;
mod vector_search;

/// The arguments of a call, one for each that the function declares.
#[derive(Clone, Copy)]
struct Arguments<'a>(&'a [r::TvfArgument]);

impl<'a> Arguments<'a> {
    /// The table passed as the first argument.
    fn input(self) -> &'a r::RelationArgument {
        self.0[0]
            .as_relation()
            .expect("the signature requires a relation")
    }

    fn expr(self, index: usize) -> Option<&'a r::Expr> {
        self.0[index].as_expr()
    }

    fn literal(self, index: usize) -> Option<&'a r::Value> {
        self.expr(index)?.as_literal()
    }

    fn string(self, index: usize) -> Option<&'a str> {
        match self.literal(index)? {
            r::Value::String(value) => Some(value),
            _ => None,
        }
    }
}

pub(super) fn declared(builtin: B) -> Vec<TableValuedFunctionArgument> {
    match builtin {
        B::RangeSessionize => range::declared(),
        B::GapFill => gap_fill::declared(),
        B::VectorSearch => vector_search::declared(),
        B::Appends | B::Changes => history::declared(),
        B::ExternalQuery => external_query::declared(),
        B::ExternalObjectTransform => external_object_transform::declared(),
    }
}

impl Analyzer<'_> {
    pub(crate) fn resolve_builtin_tvf(
        &mut self,
        builtin: B,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<ResolvedTvfCall> {
        if builtin == B::ExternalQuery {
            external_query::check_connection(self, tvf)?;
        }
        let declared = declared(builtin);
        let arguments = self.resolve_tvf_arguments(tvf, scope, &declared, builtin.name(), input)?;
        let call = Arguments(&arguments);
        let result_schema = match builtin {
            B::RangeSessionize => range::resolve(call),
            B::GapFill => gap_fill::resolve(call),
            B::VectorSearch => vector_search::resolve(call, tvf.args.len()),
            B::ExternalObjectTransform => external_object_transform::resolve(call),
            B::Appends | B::Changes => Ok(history::resolve(self, builtin, call)?),
            B::ExternalQuery => Ok(external_query::resolve(self, call)?),
        }
        .map_err(|reason| {
            let message = super::invalid_tvf_message_because(builtin.name(), &reason);
            invalid!(tvf.span, "{message}")
        })?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Builtin(builtin),
            arguments,
            result_schema,
        })
    }
}

/// Refuses what BigQuery refuses in a call of one of its own functions once it plans the
/// statement, which is after resolving it, and for a stored body when a statement reads it.
pub(crate) fn check_planned_builtin_tvf(
    tvf: &r::TvfScan,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let r::TableValuedFunctionIdentity::Builtin(builtin) = tvf.tvf else {
        return Ok(());
    };
    let call = Arguments(&tvf.argument_list);
    match builtin {
        B::GapFill => gap_fill::check(call),
        B::Appends | B::Changes => history::check(builtin, call, options),
        B::VectorSearch => return vector_search::check(call),
        B::ExternalObjectTransform => return external_object_transform::check(call),
        B::RangeSessionize | B::ExternalQuery => Ok(()),
    }
    .map_err(|reason| invalid!("{reason}"))
}
