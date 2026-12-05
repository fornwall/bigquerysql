use super::ddl::{
    CREATE_AS_PRODUCER, ColumnDefinitionList, QueryOutput, QueryProducer, create_modifiers,
    create_statement_options, identifier_vector, written_columns,
};
use super::{Analyzer, WrittenStatement};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::model;
use crate::product::tables_before_analysis::{ReadingStatement, TablesLookedUpFirst};
use crate::resolved as r;

const MODEL_OBJECT_TYPE: &str = "MODEL";

const THE_AS_SELECT_CLAUSE_AND_INPUT_OUTPUT: &str =
    "The AS SELECT clause cannot be used with INPUT and OUTPUT";

impl Analyzer<'_> {
    pub(super) fn resolve_create_model(
        &mut self,
        stmt: &ast::CreateModelStatement,
    ) -> Result<r::Statement> {
        refuse_a_repeated_alias(stmt)?;
        if model::writes_no_training_option(stmt) {
            if model::transform_calls_a_function_or_repeats_a_name(stmt) {
                return Err(a_transform_clause());
            }
            for query in model::queries_of(stmt) {
                self.look_up_tables(&TablesLookedUpFirst {
                    statement: ReadingStatement::Query,
                    query,
                    recursive_self_reference: None,
                })?;
            }
            for graph in model::queries_of(stmt).flat_map(model::graphs_read_by) {
                self.property_graph_named(&super::name_strs(graph), Some(graph.span))?;
            }
            return Err(Error::product_restriction(
                None,
                model::TRAINING_OPTIONS_CANNOT_BE_EMPTY,
            ));
        }
        let (create_scope, create_mode) = create_statement_options(
            create_modifiers!(stmt),
            WrittenStatement::CreateModel.name(),
        )?;
        refuse_the_clause_combinations_create_model_lacks(stmt)?;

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
            let (
                QueryOutput {
                    scan,
                    output_column_list: outputs,
                    ..
                },
                _,
            ) = self.resolve_query_and_output_columns(
                body,
                MODEL_OBJECT_TYPE,
                QueryProducer::Named(CREATE_AS_PRODUCER),
                &model_name,
                None,
                ColumnDefinitionList::Unwanted,
            )?;
            output_column_list = outputs;
            query = Some(scan);
            if stmt.transform.is_some() {
                return Err(a_transform_clause());
            }
        }

        let mut aliased_query_list = Vec::new();
        for aliased in stmt.queries.iter().flat_map(|list| list.queries.iter()) {
            let (
                QueryOutput {
                    scan,
                    output_column_list,
                    ..
                },
                _,
            ) = self.resolve_query_and_output_columns(
                &aliased.query,
                MODEL_OBJECT_TYPE,
                QueryProducer::Named(&aliased.name.name),
                &aliased.name.name,
                None,
                ColumnDefinitionList::Unwanted,
            )?;
            aliased_query_list.push(r::CreateModelAliasedQuery {
                alias: aliased.name.name.clone(),
                query: scan,
                output_column_list,
            });
        }

        Ok(r::Statement::CreateModel(r::CreateModelStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_scope,
            create_mode,
            option_list: self.resolve_options_list(stmt.options.as_ref(), None)?,
            output_column_list,
            query,
            aliased_query_list,
            input_column_definition_list,
            output_column_definition_list,
            is_remote: stmt.is_remote,
            connection,
        }))
    }

    fn resolve_model_columns(
        &mut self,
        list: &ast::TableElementList,
        model_name: &str,
    ) -> Result<Vec<r::ColumnDefinition>> {
        assert!(
            !list.has_constraints(),
            "`parse_input_output_clause` refuses a constraint in either list, so upstream's \
             check that every element is a column definition cannot fail here",
        );
        self.resolve_column_definitions(
            &written_columns(&list.elements),
            model_name,
            WrittenStatement::CreateModel,
            &[],
        )
    }
}

fn refuse_the_clause_combinations_create_model_lacks(
    stmt: &ast::CreateModelStatement,
) -> Result<()> {
    let refuse =
        |span: Span, message: &str| Err(Error::invalid_clause(Some(span), message.to_string()));
    if stmt.is_remote {
        if let (Some(body), Some(_)) = (&stmt.query, &stmt.input_output) {
            return refuse(body.span, THE_AS_SELECT_CLAUSE_AND_INPUT_OUTPUT);
        }
        if let Some(list) = &stmt.queries {
            return refuse(list.span, "The aliased query cannot be used with REMOTE");
        }
        if let Some(transform) = &stmt.transform {
            return refuse(
                transform.span,
                "The TRANSFORM clause cannot be used with REMOTE",
            );
        }
        return Ok(());
    }
    if let Some(clause) = &stmt.with_connection {
        return refuse(
            clause.span,
            "WITH CONNECTION clause can be specified only for remote models",
        );
    }
    if let Some(transform) = &stmt.transform {
        if stmt.queries.is_some() {
            return refuse(
                transform.span,
                "The TRANSFORM clause cannot be used with aliased query list",
            );
        }
        if stmt.query.is_none() {
            return refuse(
                transform.span,
                "The TRANSFORM clause cannot be used without AS SELECT clause",
            );
        }
    }
    if let (Some(body), Some(_)) = (&stmt.query, &stmt.input_output) {
        return refuse(body.span, THE_AS_SELECT_CLAUSE_AND_INPUT_OUTPUT);
    }
    if let (Some(list), Some(_)) = (&stmt.queries, &stmt.input_output) {
        return refuse(
            list.span,
            "The aliased query cannot be used with INPUT and OUTPUT",
        );
    }
    refuse_a_query_modifier(stmt)
}

fn refuse_a_repeated_alias(stmt: &ast::CreateModelStatement) -> Result<()> {
    let mut aliases = NameSet::default();
    for aliased in stmt.queries.iter().flat_map(|list| list.queries.iter()) {
        if !aliases.insert(&aliased.name.name) {
            return Err(Error::duplicate_name(
                Some(aliased.name.span),
                format!(
                    "Duplicate alias {} for aliased query list",
                    aliased.name.name
                ),
            ));
        }
    }
    Ok(())
}

fn refuse_a_query_modifier(stmt: &ast::CreateModelStatement) -> Result<()> {
    for aliased in stmt.queries.iter().flat_map(|list| list.queries.iter()) {
        if aliased.modifiers.is_some() {
            return Err(Error::unsupported(
                "an aliased query modifier on a `CREATE MODEL` query (upstream's \
                 `ResolveCreateModelAliasedQueryList` resolves the query alone, and \
                 `ResolvedCreateModelAliasedQuery` has no field the modifier could reach)",
            ));
        }
    }
    Ok(())
}

fn a_transform_clause() -> Error {
    Error::unsupported(
        "a `TRANSFORM` clause on CREATE MODEL (upstream resolves its select list through \
         `ResolveModelTransformSelectList`, which needs the select-list state machinery to run \
         over a bare list rather than over a `SELECT`, and the analytic groups it keeps are the \
         empty-OVER() ones only; it also asks `ResolveQueryAndOutputColumns` for the body's \
         column definitions, which is where `transform_input_column_list` comes from, so porting \
         it means passing `ColumnDefinitionList::Wanted` there rather than the `Unwanted` this \
         refusal makes unobservable)",
    )
}
