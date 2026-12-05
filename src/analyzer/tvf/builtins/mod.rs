use crate::ast;
use crate::catalog::{Column, TableValuedFunctionSignature};
use crate::error::Result;
use crate::resolved as r;
use crate::resolved::BuiltinTableValuedFunction as B;

use super::TvfArgumentResolution;
use crate::analyzer::{Analyzer, NamedColumn, Scope};

mod external_object_transform;
mod external_query;
mod gap_fill;
mod history;
mod range;
mod vector_search;

pub(super) fn invalid(tvf: &ast::Tvf, builtin: B, reason: &str) -> crate::error::Error {
    crate::error::Error::invalid_clause_argument(
        Some(tvf.span),
        super::invalid_tvf_sentence_because(builtin.name(), reason),
    )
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

fn resolve(
    builtin: B,
    analyzer: &mut Analyzer<'_>,
    tvf: &ast::Tvf,
    arguments: &[r::TvfArgument],
    concrete: &[r::ConcreteTvfArgument],
    implicit_index: Option<usize>,
) -> Result<(Vec<Column>, Option<r::HistoryBounds>)> {
    let columns = match builtin {
        B::RangeSessionize => range::resolve(tvf, arguments, concrete),
        B::GapFill => gap_fill::resolve(analyzer, tvf, arguments, concrete),
        B::VectorSearch => vector_search::resolve(analyzer, tvf, arguments, concrete),
        B::Appends | B::Changes => {
            let (columns, bounds) =
                history::resolve(analyzer, tvf, arguments, concrete, implicit_index)?;
            return Ok((columns, Some(bounds)));
        }
        B::ExternalQuery => external_query::resolve(analyzer, arguments),
        B::ExternalObjectTransform => {
            external_object_transform::resolve(analyzer, tvf, arguments, concrete)
        }
    }?;
    Ok((columns, None))
}

impl Analyzer<'_> {
    pub(in crate::analyzer::tvf) fn resolve_builtin_tvf(
        &mut self,
        builtin: B,
        tvf: &ast::Tvf,
        scope: &Scope,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.check_postfix_table_operators(tvf.pivot.is_some(), &tvf.postfix)?;
        let hint_list = self.resolve_hint(tvf.hint.as_deref())?;
        if builtin == B::ExternalQuery {
            external_query::check_first_argument_syntax(self, tvf)?;
        }
        let signature = signature(builtin);
        let name = builtin.name();
        let super::arguments::BoundArguments {
            signature,
            concrete,
            arguments,
            implicit_index,
        } = self.resolve_tvf_arguments(
            tvf,
            scope,
            super::arguments::TvfCall {
                signatures: std::slice::from_ref(&signature),
                sql_name: name,
                first_argument_check: (builtin == B::ExternalQuery)
                    .then_some(external_query::check_first_argument),
                omitted: super::arguments::OmittedArguments::KeepEverySlot,
            },
            implicit_relation,
        )?;
        let (result_schema, history_bounds) =
            resolve(builtin, self, tvf, &arguments, &concrete, implicit_index)?;
        let (column_list, names) = self.tvf_output_columns(name, &result_schema);
        let scan = r::Scan::Tvf(Box::new(r::TvfScan {
            hint_list,
            tvf: r::TableValuedFunctionIdentity::Builtin(builtin),
            signature: r::ConcreteTvfSignature {
                arguments: concrete,
                result_schema,
            },
            function_call_signature: signature,
            argument_list: arguments,
            column_index_list: (0..column_list.len()).collect(),
            alias: tvf.alias.as_ref().map(|alias| alias.name.name.clone()),
            node_source: None,
            history_bounds,
            column_list,
        }));
        Ok((scan, names))
    }
}
