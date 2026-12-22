use super::columns::{column_definitions, reject_generated_columns};
use super::{
    CREATE_AS_PRODUCER, QueryOutput, QueryProducer, create_mode_of, identifier_vector, is_temp,
};
use crate::analyzer::hint_or_option::{
    OPTION_CLAUSE, option_entries, reject_unpositioned_option_names,
};
use crate::analyzer::scope::{NamedColumn, shared_names};
use crate::analyzer::select::{SelectInput, SelectKind};
use crate::analyzer::{Analyzer, Scope, output_columns};
use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::model::{self, Hyperparameter};
use crate::bigquery::option_setting::invalid_option_value;
use crate::bigquery::tables_before_analysis::TableLookup;
use crate::error::{Error, Result, Span};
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
        let options = option_entries(stmt.options.as_ref());
        reject_unpositioned_option_names(OptionTarget::CreateModel, options)?;
        self.reject_created_name("model", &stmt.name, stmt.scope)?;
        let option_list = (options.iter())
            .map(|entry| self.resolve_model_option(entry))
            .collect::<Result<Vec<_>>>()?;
        if let Some(transform) = &stmt.transform {
            model::check_transform(transform)?;
        }
        reject_repeated_alias(stmt)?;
        if let Some(error) = model::training_error(stmt, &option_list) {
            for query in model::queries_of(stmt) {
                self.look_up_tables(&TableLookup {
                    view_kind: None,
                    query,
                    recursive_view: None,
                })?;
            }
            for graph in model::queries_of(stmt).flat_map(model::graphs_read_by) {
                self.property_graph_named(&graph.name_strs(), Some(graph.span))?;
            }
            reject!("{error}");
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

        let mut query = None;
        let mut output_column_list = Vec::new();
        if let Some(body) = &stmt.query {
            let mut output = self.resolve_model_query(body, CREATE_AS_PRODUCER)?;
            if let Some(transform) = &stmt.transform {
                output = self.resolve_transform(transform, output)?;
            }
            output_column_list = output.output_column_list;
            query = Some(output.scan);
        }

        let mut aliased_query_list = Vec::new();
        for aliased in stmt.queries.iter().flat_map(|list| list.iter()) {
            let output = self.resolve_model_query(&aliased.query, &aliased.name.name)?;
            aliased_query_list.push(r::CreateModelAliasedQuery {
                alias: aliased.name.name.clone(),
                query: output.scan,
                output_column_list: output.output_column_list,
            });
        }

        Ok(r::Statement::CreateModel(r::CreateModelStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            is_temp,
            create_mode,
            option_list,
            output_column_list,
            query,
            aliased_query_list,
            input_column_definition_list,
            output_column_definition_list,
            is_remote: stmt.is_remote,
            connection,
        }))
    }

    fn resolve_model_option(&mut self, entry: &ast::OptionsEntry) -> Result<r::ResolvedOption> {
        let name = &entry.name;
        if let ast::Expr::FunctionCall {
            name: function,
            args,
            span,
            ..
        } = entry.value.unparenthesized()
            && let [function] = &*function.names
        {
            let function = function.name.to_ascii_uppercase();
            if let "HPARAM_RANGE" | "HPARAM_CANDIDATES" = function.as_str() {
                return Ok(r::ResolvedOption {
                    qualifier: None,
                    name: name.name.clone(),
                    value: self.resolve_search_space(name, &function, args, *span)?,
                    assignment_op: entry.op,
                });
            }
        }
        let option = self.resolve_request_option(entry, OptionTarget::CreateModel)?;
        if name.name.eq_ignore_case("model_type")
            && let Some(r::Value::String(written)) = self.value_set("model_type", &option.value)?
            && !model::is_model_type(&written)
        {
            let message = invalid_option_value(&written, "model_type", "OPTIONS()");
            reject!(name.span, "{message}");
        }
        Ok(option)
    }

    /// Resolves what hyperparameter tuning is to try for `option` to the bounds of the range, as
    /// a STRUCT, or to the ARRAY of candidates.
    fn resolve_search_space(
        &mut self,
        option: &ast::Identifier,
        function: &str,
        args: &[ast::Expr],
        call: Span,
    ) -> Result<r::Expr> {
        let Some(hyperparameter) = Hyperparameter::of_option(&option.name) else {
            reject!(
                option.span,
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
                call,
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
            values.push(value);
        }
        Ok(if is_range {
            let fields = values
                .iter()
                .map(|value| StructField::unnamed(value.ty().clone()));
            r::Expr::MakeStruct {
                ty: Type::Struct(Arc::new(fields.collect())),
                fields: values,
            }
        } else {
            values.swap_remove(0)
        })
    }

    fn resolve_model_query(&mut self, query: &ast::Query, producer: &str) -> Result<QueryOutput> {
        let producer = QueryProducer::Named(producer);
        self.resolve_query_and_output_columns(query, "MODEL", producer, None, None)
            .map(|(output, _)| output)
    }

    /// Computes the columns of a TRANSFORM clause from the output of the training query.
    fn resolve_transform(
        &mut self,
        transform: &ast::TransformClause,
        query: QueryOutput,
    ) -> Result<QueryOutput> {
        let columns = query.output_column_list.into_iter();
        let columns = columns.map(|output| NamedColumn::explicit(output.name, output.column));
        let scope = self.scope_of(shared_names(columns));
        let select = ast::Select::over_list(transform.select_list.clone(), transform.span);
        let input = SelectInput {
            kind: SelectKind::ModelTransform,
            scan: query.scan,
            scope: &scope,
            query_alias: "$model",
            force_output_columns: false,
            privacy: None,
        };
        let (scan, names) = self.resolve_select_over(&select, None, input)?;
        Ok(QueryOutput {
            scan,
            output_column_list: output_columns(&names),
            is_value_table: false,
        })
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

fn reject_repeated_alias(stmt: &ast::CreateModelStatement) -> Result<()> {
    let mut aliases = NameSet::default();
    for aliased in stmt.queries.iter().flat_map(|list| list.iter()) {
        if !aliases.insert(&aliased.name.name) {
            reject!(
                aliased.name.span,
                "Duplicate alias {} for aliased query list",
                aliased.name.name
            );
        }
    }
    Ok(())
}
