use super::{ResolvedTvfCall, TvfArgumentResolution};
use crate::analyzer::{Analyzer, Scope};
use crate::ast;
use crate::catalog::{Column, TableValuedFunctionSignature};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;

mod external_object_transform;
mod external_query;
mod gap_fill;
mod history;
mod range;
mod vector_search;

/// The arguments of a call, one for each parameter, with what the call passes for it.
#[derive(Clone, Copy)]
struct Arguments<'a> {
    arguments: &'a [r::TvfArgument],
    concrete: &'a [r::ConcreteTvfArgument],
}

impl<'a> Arguments<'a> {
    /// The table passed as the first argument, with its columns.
    fn input(self) -> (&'a r::RelationArgument, &'a [Column]) {
        match (&self.arguments[0], &self.concrete[0]) {
            (r::TvfArgument::Relation(relation), r::ConcreteTvfArgument::Relation(columns)) => {
                (relation, columns)
            }
            _ => unreachable!("the signature requires a relation"),
        }
    }

    fn expr(self, index: usize) -> Option<&'a r::Expr> {
        self.arguments[index].as_expr()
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

fn signature(builtin: B) -> TableValuedFunctionSignature {
    match builtin {
        B::RangeSessionize => range::signature(),
        B::GapFill => gap_fill::signature(),
        B::VectorSearch => vector_search::signature(),
        B::Appends | B::Changes => history::signature(),
        B::ExternalQuery => external_query::signature(),
        B::ExternalObjectTransform => external_object_transform::signature(),
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer::tvf) fn resolve_builtin_tvf(
        &mut self,
        builtin: B,
        tvf: &ast::Tvf,
        scope: &Scope,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<ResolvedTvfCall> {
        if builtin == B::ExternalQuery {
            external_query::check_connection(self, tvf)?;
        }
        let bound = self.resolve_tvf_arguments(
            tvf,
            scope,
            &signature(builtin),
            builtin.name(),
            false,
            implicit_relation,
        )?;
        let call = Arguments {
            arguments: &bound.arguments,
            concrete: &bound.concrete,
        };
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
            Error::invalid_clause_argument(Some(tvf.span), message)
        })?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Builtin(builtin),
            bound,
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
    let call = Arguments {
        arguments: &tvf.argument_list,
        concrete: &tvf.signature.arguments,
    };
    match builtin {
        B::GapFill => gap_fill::check(call),
        B::Appends | B::Changes => history::check(builtin, call, options),
        B::VectorSearch => return vector_search::check(call),
        B::ExternalObjectTransform => return external_object_transform::check(call),
        B::RangeSessionize | B::ExternalQuery => Ok(()),
    }
    .map_err(|reason| Error::bigquery_restriction(None, reason))
}
