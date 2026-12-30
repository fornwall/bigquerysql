//! The results of BigQuery's own table functions, such as `GAP_FILL` and `ML.PREDICT`, and what
//! they refuse.

use super::{ResolvedTvfCall, invalid_tvf};
use crate::analyzer::{Analyzer, Scope, SharedNames};
use crate::ascii::{AsciiCase as _, NameSet};
use crate::ast;
use crate::bigquery::table_function::{self, columns};
use crate::catalog::{Column, PropertyGraph, TableValuedFunctionArgument};
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::resolved::TableValuedFunctionIdentity as Identity;

mod external_object_transform;
mod external_query;
mod gap_fill;
mod graph_expand;
mod history;
mod model;
mod object_list;
mod range_sessionize;
mod settings;
mod table;
mod time_series;
mod vector_search;

/// A call whose arguments match those that its function declares.
#[derive(Clone, Copy)]
struct Call<'a> {
    name: &'static str,
    declared: &'a [TableValuedFunctionArgument],
    arguments: &'a [r::TvfArgument],
}

impl Analyzer<'_> {
    pub(super) fn resolve_builtin_tvf(
        &mut self,
        signature: &'static str,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<ResolvedTvfCall> {
        let name = table_function::name(signature);
        let declared = table_function::declared(signature);
        let graph = match name {
            _ if declared.is_empty() => return Err(unsupported(name)),
            "EXTERNAL_QUERY" => {
                external_query::check_connection(self, tvf)?;
                None
            }
            "GRAPH_EXPAND" => self.graph_to_expand(tvf)?,
            _ => None,
        };
        let arguments = self.resolve_tvf_arguments(tvf, scope, &declared, name, input)?;
        let call = Call {
            name,
            declared: &declared,
            arguments: &arguments,
        };
        let (identity, result_schema) = self
            .builtin_tvf_result(call, graph.as_deref())
            .map_err(|error| invalid_tvf(tvf, error))?;
        Ok(ResolvedTvfCall {
            identity,
            arguments,
            result_schema,
        })
    }

    fn builtin_tvf_result(
        &self,
        call: Call<'_>,
        graph: Option<&PropertyGraph>,
    ) -> Result<(Identity, Vec<Column>)> {
        let columns = match call.name {
            "APPENDS" | "CHANGES" => history::resolve(call)?,
            "EXTERNAL_OBJECT_TRANSFORM" => external_object_transform::resolve(call)?,
            "EXTERNAL_QUERY" => external_query::resolve(self, call)?,
            "GAP_FILL" => return gap_fill::resolve(call),
            "GRAPH_EXPAND" => return graph_expand::resolve(call, graph),
            "RANGE_SESSIONIZE" => return range_sessionize::resolve(call),
            "VECTOR_SEARCH" => vector_search::resolve(call)?,
            _ => match call.arguments.first() {
                Some(r::TvfArgument::Model(model)) => model::result(call, model)?,
                _ => table::result(call)?,
            },
        };
        Ok((Identity::Builtin(call.name), columns))
    }
}

/// Refuses what BigQuery refuses in a call of one of its own functions only once it plans the
/// statement, which is after resolving it, and for a stored body when a statement reads it.
pub(crate) fn check_planned_builtin_tvf(
    tvf: &r::TvfScan,
    options: &crate::AnalyzeOptions,
) -> Result<()> {
    let Some(name) = tvf.tvf.builtin_name() else {
        return Ok(());
    };
    let signature = table_function::signature(name).expect("a function by its name");
    let call = Call {
        name,
        declared: &table_function::declared(signature),
        arguments: &tvf.argument_list,
    };
    match (name, &tvf.tvf) {
        (_, Identity::GapFill(columns)) => gap_fill::check(columns, call),
        ("APPENDS" | "CHANGES", _) => history::check(call, options),
        ("EXTERNAL_OBJECT_TRANSFORM", _) => external_object_transform::check(call),
        ("OBJ.LIST", _) => object_list::check(call),
        ("VECTOR_SEARCH", _) => vector_search::check(call),
        _ => table::check_planned(call),
    }
}

fn unsupported(name: &str) -> Error {
    Error::unsupported(format!("table function {name}"))
}

impl<'a> Call<'a> {
    /// The argument with this name, unless the call leaves it out or passes NULL.
    fn argument(self, name: &str) -> Option<&'a r::Expr> {
        let is_named =
            |declared: &TableValuedFunctionArgument| declared.name.as_deref() == Some(name);
        let index = self.declared.iter().position(is_named)?;
        let value = self.arguments[index].as_expr()?;
        (!value.is_null_literal()).then_some(value)
    }

    fn string(self, name: &str) -> Option<&'a str> {
        match self.argument(name)?.as_literal()? {
            r::Value::String(value) => Some(value),
            _ => None,
        }
    }

    fn integer(self, name: &str) -> Option<i64> {
        match self.argument(name)?.as_literal()? {
            r::Value::Int64(value) => Some(*value),
            _ => None,
        }
    }

    /// The argument at `index`, if it is an expression.
    fn expr(self, index: usize) -> Option<&'a r::Expr> {
        self.arguments[index].as_expr()
    }

    fn literal(self, index: usize) -> Option<&'a r::Value> {
        self.expr(index)?.as_literal()
    }

    fn relations(self) -> impl Iterator<Item = &'a r::RelationArgument> {
        let arguments = self.arguments.iter();
        arguments.filter_map(r::TvfArgument::as_relation)
    }

    /// The first table that the call passes.
    fn relation(self) -> &'a r::RelationArgument {
        let table = self.relations().next();
        table.expect("the signature requires a table")
    }

    /// The columns of the tables that the call passes.
    fn tables(self) -> impl Iterator<Item = &'a [Column]> {
        self.relations().map(|table| &table.schema[..])
    }

    fn table(self) -> &'a [Column] {
        &self.relation().schema
    }

    /// The columns that a result has below `key`, with those that `named` gives for a part such as
    /// `$ids`. The part `$input` stands for the columns of the first table that no column before it
    /// hides.
    fn result(self, key: &str, named: impl Fn(&str) -> Vec<Column>) -> Option<Vec<Column>> {
        let text = table_function::result(self.name, key)?;
        let mut result = Vec::new();
        for part in text.split("; ") {
            if part == "$input" {
                let own = result.len();
                for column in self.tables().next().into_iter().flatten() {
                    if column_named(&result[..own], &column.name).is_none() {
                        result.push(column.clone());
                    }
                }
            } else if part.starts_with('$') {
                result.extend(named(part));
            } else {
                result.extend(columns(part));
            }
        }
        Some(result)
    }

    /// The number of arguments that the call has.
    fn passed(self) -> usize {
        let arguments = self.arguments.iter();
        arguments.filter(|argument| !argument.is_omitted()).count()
    }

    /// The name without its prefix, as errors about a model or its input give it.
    fn short_name(self) -> &'static str {
        self.name.split_once('.').expect("a prefix").1
    }

    fn duplicate_column(self) -> Option<&'a str> {
        self.tables().find_map(|table| {
            let mut seen = NameSet::default();
            let mut names = table.iter().map(|column| &*column.name);
            names.find(|name| !name.is_empty() && !seen.insert(name))
        })
    }

    fn reject_duplicate_columns(self, function: &str) -> Result<()> {
        self.duplicate_column().map_or(Ok(()), |name| {
            reject!("Duplicate columns are not allowed in the input data to {function}: {name}")
        })
    }

    /// Like [`Call::reject_duplicate_columns`], for functions that describe each column.
    fn reject_duplicate_expanded_columns(self) -> Result<()> {
        self.duplicate_column().map_or(Ok(()), |name| {
            reject!(
                "Duplicate expanded column '{name}' was found in the input data of {}.",
                self.name
            )
        })
    }
}

fn column_named<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    columns
        .iter()
        .find(|column| column.name.eq_ignore_case(name))
}
