use super::ResolvedTvfCall;
use crate::analyzer::{Analyzer, Scope, SharedNames};
use crate::ast;
use crate::catalog::{Column, TableValuedFunctionArgument};
use crate::error::{AnalysisKind, Result};
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunctionCall as Call;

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

pub(super) fn declared(function: &Call) -> Vec<TableValuedFunctionArgument> {
    match function {
        Call::RangeSessionize(_) => range::declared(),
        Call::GapFill(_) => gap_fill::declared(),
        Call::VectorSearch => vector_search::declared(),
        Call::Appends | Call::Changes => history::declared(),
        Call::ExternalQuery => external_query::declared(),
        Call::ExternalObjectTransform => external_object_transform::declared(),
    }
}

impl Analyzer<'_> {
    pub(crate) fn resolve_builtin_tvf(
        &mut self,
        mut call: Call,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<ResolvedTvfCall> {
        if matches!(call, Call::ExternalQuery) {
            external_query::check_connection(self, tvf)?;
        }
        let name = call.name();
        let arguments = self.resolve_tvf_arguments(tvf, scope, &declared(&call), name, input)?;
        let result_schema = self
            .resolve_call_of(&mut call, Arguments(&arguments), tvf.args.len())
            .map_err(|error| super::invalid_tvf(tvf, name, AnalysisKind::Invalid, error))?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Builtin(call),
            arguments,
            result_schema,
        })
    }

    /// Finds the columns that `arguments`, `written` of which the statement has, name in `call`,
    /// and returns those of its result.
    fn resolve_call_of(
        &mut self,
        call: &mut Call,
        arguments: Arguments<'_>,
        written: usize,
    ) -> Result<Vec<Column>> {
        match call {
            Call::RangeSessionize(call) => range::resolve(call, arguments),
            Call::GapFill(call) => gap_fill::resolve(call, arguments),
            Call::VectorSearch => vector_search::resolve(arguments, written),
            Call::ExternalObjectTransform => external_object_transform::resolve(arguments),
            Call::Appends | Call::Changes => history::resolve(self, call, arguments),
            Call::ExternalQuery => external_query::resolve(self, arguments),
        }
    }
}

/// Refuses what BigQuery refuses in a call of one of its own functions only once it plans the
/// statement, which is after resolving it, and for a stored body when a statement reads it.
pub(crate) fn check_planned_builtin_tvf(
    tvf: &r::TvfScan,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let call = match &tvf.tvf {
        r::TableValuedFunctionIdentity::Builtin(call) => call,
        r::TableValuedFunctionIdentity::Prefixed(name) => {
            return super::prefixed::check_planned(name, &tvf.argument_list);
        }
        _ => return Ok(()),
    };
    let arguments = Arguments(&tvf.argument_list);
    match call {
        Call::GapFill(call) => gap_fill::check(call, arguments),
        Call::Appends | Call::Changes => history::check(call, arguments, options),
        Call::VectorSearch => vector_search::check(arguments),
        Call::ExternalObjectTransform => external_object_transform::check(arguments),
        Call::RangeSessionize(_) | Call::ExternalQuery => Ok(()),
    }
}
