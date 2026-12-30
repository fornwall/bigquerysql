use super::columns::{column_definitions, reject_generated_columns};
use super::{
    CREATE_AS_PRODUCER, QueryProducer, create_mode_of, identifier_vector, is_temp,
    reject_malformed_created_name,
};
use crate::analyzer::hint_or_option::{
    OPTION_CLAUSE, option_entries, reject_unpositioned_option_names,
};
use crate::analyzer::scope::{NamedColumn, shared_names};
use crate::analyzer::select::{SelectInput, SelectKind};
use crate::analyzer::{Analyzer, Scope, query_stmt};
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::model::{self, Hyperparameter};
use crate::bigquery::model_training::Training;
use crate::bigquery::tables_before_analysis::TableLookup;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};
use std::sync::Arc;

const THE_AS_SELECT_CLAUSE_AND_INPUT_OUTPUT: &str =
    "The AS SELECT clause cannot be used with INPUT and OUTPUT";

impl Analyzer<'_> {
    pub(crate) fn resolve_create_model(
        &mut self,
        stmt: &ast::CreateModelStatement,
    ) -> Result<r::Statement> {
        reject_malformed_model(stmt)?;
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::CreateModel)?;
        if let Some(error) = model::clause_error(stmt) {
            return Err(error);
        }
        let training = Training::of(&option_list);
        if let Err(error) = training.check_options(stmt) {
            for query in model::queries_of(stmt) {
                self.look_up_tables(&TableLookup::of(Node::Query(query)))?;
            }
            for graph in model::queries_of(stmt).flat_map(model::graphs_read_by) {
                self.property_graph_named(&graph.name_strs(), Some(graph.span))?;
            }
            if stmt.is_remote {
                self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;
            }
            return Err(error);
        }
        let create_mode = create_mode_of!(stmt, "CREATE MODEL")?;
        let is_temp = is_temp(stmt.span, stmt.scope, "CREATE MODEL")?;
        reject_unsupported_model_clauses(stmt)?;

        let model_name = stmt.name.to_sql();
        let (input_column_definition_list, output_column_definition_list) = match &stmt.input_output
        {
            None => (Vec::new(), Vec::new()),
            Some(clause) => (
                self.resolve_model_columns(&clause.input, &model_name)?,
                self.resolve_model_columns(&clause.output, &model_name)?,
            ),
        };

        let connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;

        let mut query = (stmt.query.as_ref())
            .map(|query| self.resolve_model_query(query, CREATE_AS_PRODUCER))
            .transpose()?;
        if let Some(transform) = &stmt.transform {
            query = query
                .map(|query| self.resolve_transform(transform, query))
                .transpose()?;
        }

        let mut aliased_query_list = Vec::new();
        for aliased in stmt.queries.iter().flat_map(|list| list.iter()) {
            aliased_query_list.push(r::CreateModelAliasedQuery {
                alias: aliased.name.name.to_string(),
                query: self.resolve_model_query(&aliased.query, &aliased.name.name)?,
            });
        }

        let trains_with = aliased_query_list
            .iter()
            .find(|aliased| aliased.alias == "training_data")
            .map(|aliased| &aliased.query)
            .or(query.as_ref());
        let trains_with = trains_with.map_or_default(|query| &query.output_columns[..]);
        if (query.is_some() || !aliased_query_list.is_empty())
            && let Err(error) = (training.check_columns(trains_with, stmt.transform.as_ref()))
                .and_then(|()| training.check_training())
        {
            self.deferred_errors.defer(Before::Names, error);
        }

        Ok(r::Statement::CreateModel(r::CreateModelStmt {
            name_path: identifier_vector(&stmt.name),
            is_temp,
            create_mode,
            option_list,
            query,
            aliased_query_list,
            input_column_definition_list,
            output_column_definition_list,
            is_remote: stmt.is_remote,
            connection,
        }))
    }

    /// Resolves what hyperparameter tuning is to try for an option, if its value calls for that, to
    /// the bounds of the range, as a STRUCT, or to the ARRAY of candidates.
    pub(crate) fn resolve_search_space(
        &mut self,
        entry: &ast::OptionsEntry,
    ) -> Result<Option<r::Expr>> {
        let ast::Expr::FunctionCall(ast::FunctionCall {
            name, args, span, ..
        }) = entry.value.unparenthesized()
        else {
            return Ok(None);
        };
        let function = match &*name.names {
            [function] => function.name.to_ascii_uppercase(),
            _ => return Ok(None),
        };
        if !matches!(function.as_str(), "HPARAM_RANGE" | "HPARAM_CANDIDATES") {
            return Ok(None);
        }
        let Some(hyperparameter) = Hyperparameter::of_option(&entry.name.name) else {
            reject!(
                entry.name.span,
                "Function {function} is not supported for the option"
            );
        };
        let is_range = function == "HPARAM_RANGE";
        let (arity, signatures) = if is_range {
            (2, "HPARAM_RANGE(INT64, INT64); HPARAM_RANGE(FLOAT, FLOAT)")
        } else {
            (
                1,
                "HPARAM_CANDIDATES(ARRAY<INT64>); HPARAM_CANDIDATES(ARRAY<FLOAT>); \
                 HPARAM_CANDIDATES(ARRAY<STRING>))",
            )
        };
        if args.len() != arity {
            reject!(
                *span,
                "No matching signature for function {function}. Supported signatures: {signatures}"
            );
        }
        let mut values = Vec::with_capacity(arity);
        for arg in args {
            let value = self.resolve_expr_in(OPTION_CLAUSE, arg, &Scope::default())?;
            let (is_supported, supported) = match (hyperparameter, value.ty()) {
                (Hyperparameter::Integer, ty) if is_range => {
                    (hyperparameter.takes(ty), "type: INT64")
                }
                (_, ty) if is_range => (Hyperparameter::Number.takes(ty), "type: INT64; FLOAT64"),
                (_, Type::Array(element)) => {
                    (hyperparameter.takes(element), hyperparameter.candidates())
                }
                _ => (false, hyperparameter.candidates()),
            };
            if !is_supported {
                reject!(
                    arg.span(),
                    "No matching signature for function {function} for type: {}. Supported input \
                     {supported}",
                    value.ty()
                );
            }
            let refused = match value.as_literal() {
                Some(r::Value::Array(candidates)) if candidates.is_empty() => {
                    Some("empty input ARRAY")
                }
                Some(r::Value::Array(candidates)) if candidates.contains(&r::Value::Null) => {
                    Some("NULL element in the input ARRAY")
                }
                _ => None,
            };
            if let Some(refused) = refused {
                reject!(
                    arg.span(),
                    "Function {function} is not supported for {refused}"
                );
            }
            values.push(value);
        }
        Ok(Some(if is_range {
            let fields = values
                .iter()
                .map(|value| StructField::unnamed(value.ty().clone()));
            r::Expr::MakeStruct {
                ty: Type::Struct(Arc::new(fields.collect())),
                fields: values,
            }
        } else {
            values.swap_remove(0)
        }))
    }

    fn resolve_model_query(&mut self, query: &ast::Query, producer: &str) -> Result<r::QueryStmt> {
        self.resolve_stored_query(query, "MODEL", QueryProducer::Named(producer), true)
    }

    /// Computes the columns of a TRANSFORM clause from the output of the training query.
    fn resolve_transform(
        &mut self,
        transform: &ast::TransformClause,
        query: r::QueryStmt,
    ) -> Result<r::QueryStmt> {
        let columns = query.output_columns.into_iter();
        let columns = columns.map(|output| NamedColumn::explicit(output.name, output.column));
        let scope = self.scope_of(shared_names(columns));
        let input = SelectInput {
            kind: SelectKind::ModelTransform,
            scan: query.query,
            scope: &scope,
            query_alias: "$model",
            force_output_columns: false,
            privacy: None,
        };
        let (scan, names) = self.resolve_select_over(&transform.list.0, None, input)?;
        Ok(query_stmt(scan, &names))
    }

    fn resolve_model_columns(
        &mut self,
        list: &ast::TableElementList,
        model_name: &str,
    ) -> Result<Vec<r::ColumnDefinition>> {
        assert!(
            !list.has_constraints(),
            "the parser rejects constraints in INPUT and OUTPUT",
        );
        let columns = column_definitions(list);
        let resolved = self.resolve_column_definitions(
            &columns,
            model_name,
            "CREATE MODEL",
            OptionTarget::Column,
            &[],
        )?;
        reject_generated_columns(&columns, "INPUT and OUTPUT of a model")?;
        Ok(resolved)
    }
}

/// Rejects the names of the options and of the model, ahead of the values of the options.
pub(crate) fn reject_malformed_model(stmt: &ast::CreateModelStatement) -> Result<()> {
    let options = option_entries(stmt.options.as_ref());
    reject_unpositioned_option_names(OptionTarget::CreateModel, options)?;
    reject_malformed_created_name("model", &stmt.name, stmt.scope)
}

fn reject_unsupported_model_clauses(stmt: &ast::CreateModelStatement) -> Result<()> {
    let query = stmt.query.as_ref().map(|body| body.span);
    let queries = stmt.queries.as_ref().map(|list| list.span);
    let transform = stmt.transform.as_ref().map(|clause| clause.span);
    let connection = stmt.with_connection.as_ref().map(|clause| clause.span);
    let has_types = stmt.input_output.is_some();
    let query_and_types = (
        query.filter(|_| has_types),
        THE_AS_SELECT_CLAUSE_AND_INPUT_OUTPUT,
    );
    let refused = if stmt.is_remote {
        &[
            query_and_types,
            (queries, "The aliased query cannot be used with REMOTE"),
            (transform, "The TRANSFORM clause cannot be used with REMOTE"),
        ][..]
    } else {
        &[
            (
                connection,
                "WITH CONNECTION clause can be specified only for remote models",
            ),
            (
                transform.filter(|_| query.is_none()),
                "The TRANSFORM clause cannot be used without AS SELECT clause",
            ),
            query_and_types,
            (
                queries.filter(|_| has_types),
                "The aliased query cannot be used with INPUT and OUTPUT",
            ),
        ]
    };
    if let Some((span, message)) = refused.iter().find(|(span, _)| span.is_some()) {
        reject!(*span, "{}", *message);
    }
    let mut queries = stmt.queries.iter().flatten();
    if queries.any(|aliased| aliased.modifiers.is_some()) {
        return Err(Error::unsupported(
            "a modifier such as `WITH DEPTH` on an aliased query of `CREATE MODEL` (GoogleSQL \
             resolves the query without it)",
        ));
    }
    Ok(())
}
