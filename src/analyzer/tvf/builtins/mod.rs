use super::ResolvedTvfCall;
use crate::analyzer::{Analyzer, Scope, SharedNames};
use crate::ast;
use crate::catalog::{Column, TableValuedFunctionArgument};
use crate::error::{AnalysisKind, Result};
use crate::resolved as r;
use crate::resolved::{BuiltinTableValuedFunction as B, BuiltinTableValuedFunctionCall as Call};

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
        let (call, result_schema) = self
            .resolve_call_of(builtin, Arguments(&arguments), tvf.args.len())
            .map_err(|error| {
                super::invalid_tvf(tvf, builtin.name(), AnalysisKind::Invalid, error)
            })?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Builtin(call),
            arguments,
            result_schema,
        })
    }

    /// The call that `arguments` make, `written` of which the statement has, and the columns of
    /// its result.
    fn resolve_call_of(
        &mut self,
        builtin: B,
        arguments: Arguments<'_>,
        written: usize,
    ) -> Result<(Call, Vec<Column>)> {
        Ok(match builtin {
            B::RangeSessionize => {
                let (call, result) = range::resolve(arguments)?;
                (Call::RangeSessionize(call), result)
            }
            B::GapFill => {
                let (call, result) = gap_fill::resolve(arguments)?;
                (Call::GapFill(call), result)
            }
            B::VectorSearch => {
                let result = vector_search::resolve(arguments, written)?;
                (Call::VectorSearch, result)
            }
            B::ExternalObjectTransform => {
                let result = external_object_transform::resolve(arguments)?;
                (Call::ExternalObjectTransform, result)
            }
            B::Appends => (Call::Appends, history::resolve(self, builtin, arguments)?),
            B::Changes => (Call::Changes, history::resolve(self, builtin, arguments)?),
            B::ExternalQuery => (
                Call::ExternalQuery,
                external_query::resolve(self, arguments)?,
            ),
        })
    }
}

/// Refuses what BigQuery refuses in a call of one of its own functions once it plans the
/// statement, which is after resolving it, and for a stored body when a statement reads it.
pub(crate) fn check_planned_builtin_tvf(
    tvf: &r::TvfScan,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let r::TableValuedFunctionIdentity::Builtin(call) = &tvf.tvf else {
        return Ok(());
    };
    let arguments = Arguments(&tvf.argument_list);
    match call {
        Call::GapFill(call) => gap_fill::check(call, arguments),
        Call::Appends | Call::Changes => history::check(call.function(), arguments, options),
        Call::VectorSearch => vector_search::check(arguments),
        Call::ExternalObjectTransform => external_object_transform::check(arguments),
        Call::RangeSessionize(_) | Call::ExternalQuery => Ok(()),
    }
}
