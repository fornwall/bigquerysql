use super::arguments::BoundArguments;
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

pub(super) use external_query::check_connection_argument;

/// A call whose arguments are matched to the function's signature, one for each parameter.
struct BuiltinCall<'a> {
    builtin: B,
    tvf: &'a ast::Tvf,
    bound: &'a BoundArguments,
}

impl<'a> BuiltinCall<'a> {
    fn error(&self, reason: &str) -> Error {
        Error::invalid_clause_argument(
            Some(self.tvf.span),
            super::invalid_tvf_sentence_because(self.builtin.name(), reason),
        )
    }

    /// The table passed as the first argument, with its columns.
    fn input(&self) -> (&'a r::RelationArgument, &'a [Column]) {
        match (&self.bound.arguments[0], &self.bound.concrete[0]) {
            (r::TvfArgument::Relation(relation), r::ConcreteTvfArgument::Relation(columns)) => {
                (relation, columns)
            }
            _ => unreachable!("the signature requires a relation"),
        }
    }

    fn expr(&self, index: usize) -> Option<&'a r::Expr> {
        self.bound.arguments[index].as_expr()
    }

    fn literal(&self, index: usize) -> Option<&'a r::Value> {
        match self.expr(index)? {
            r::Expr::Literal { value, .. } => Some(value),
            _ => None,
        }
    }

    fn string(&self, index: usize) -> Option<&'a str> {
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
            external_query::check_first_argument_syntax(self, tvf)?;
        }
        let bound = self.resolve_tvf_arguments(
            tvf,
            scope,
            &[signature(builtin)],
            builtin.name(),
            Some(builtin),
            implicit_relation,
        )?;
        let call = BuiltinCall {
            builtin,
            tvf,
            bound: &bound,
        };
        let mut history_bounds = None;
        let result_schema = match builtin {
            B::RangeSessionize => range::resolve(&call).map_err(|reason| call.error(&reason)),
            B::GapFill => gap_fill::resolve(self, &call).map_err(|reason| call.error(&reason)),
            B::VectorSearch => vector_search::resolve(self, &call),
            B::Appends | B::Changes => history::resolve(self, &call).map(|(columns, bounds)| {
                history_bounds = Some(bounds);
                columns
            }),
            B::ExternalQuery => external_query::resolve(self, &call),
            B::ExternalObjectTransform => external_object_transform::resolve(self, &call),
        }?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Builtin(builtin),
            bound,
            result_schema,
            history_bounds,
        })
    }
}
