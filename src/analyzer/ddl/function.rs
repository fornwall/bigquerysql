use super::{create_mode, create_scope, identifier_vector, resolved_enum};
use crate::analyzer::{
    Analyzer, QUERY_PRODUCER, Scope, aggregate, functions, is_internal_alias, project_scan,
    select::select_as, types,
};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::ast::visit::Visitable;
use crate::bigquery::TEMPORARY_FUNCTION_NAME_CONTAINS_A_PERIOD;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::bigquery::routine_language::{
    EMPTY_DEFINITION_BODY, JAVASCRIPT, a_procedure_language_runs_on_an_engine,
    checks_library_while_resolving, procedure_does_not_support,
};
use crate::bigquery::type_name::TypeNames;
use crate::catalog::{
    Column, TableValuedFunctionArgument, TableValuedFunctionResult, TableValuedFunctionSignature,
};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

#[derive(Clone)]
pub(in crate::analyzer) struct FunctionArgument {
    pub(in crate::analyzer) name: String,
    pub(in crate::analyzer) kind: r::ProcedureArgumentKind,
    pub(in crate::analyzer) mode: r::ProcedureArgumentMode,
    pub(in crate::analyzer) argument_kind: r::ArgumentKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclarationKind {
    ScalarFunction,
    TableFunction,
    Procedure,
}

/// The language a CREATE FUNCTION is written in, rejecting a body and
/// LANGUAGE clause that do not agree.
fn scalar_function_language(stmt: &ast::CreateFunctionStatement) -> Result<String> {
    let language = stmt.language.as_ref();
    let sql_body = match &stmt.body {
        Some(ast::FunctionBody::Sql(sql)) => Some(sql),
        Some(ast::FunctionBody::Query(_)) => {
            return Err(Error::unsupported(
                "a query body on CREATE FUNCTION (the grammar admits one only for the table \
                 form)",
            ));
        }
        Some(ast::FunctionBody::Code(_)) | None => None,
    };
    if language.is_none() && sql_body.is_none() {
        return Err(Error::invalid_clause(
            Some(stmt.span),
            "Function must specify LANGUAGE or have a SQL body in parentheses",
        ));
    }
    if language.is_some()
        && let Some(sql) = sql_body
    {
        if matches!(
            sql.expression.unparenthesized(),
            ast::Expr::StringLiteral { .. }
        ) {
            return Err(Error::invalid_clause(
                Some(sql.span),
                "Function body should not be enclosed in ( ) for non-SQL functions",
            ));
        }
        return Err(Error::invalid_clause(
            Some(stmt.span),
            "Function cannot specify a LANGUAGE and include a SQL body",
        ));
    }
    let Some(language) = language else {
        return Ok("SQL".to_string());
    };
    if stmt.returns.is_none() {
        return Err(Error::invalid_clause(
            Some(stmt.span),
            "Non-SQL functions must specify a return type",
        ));
    }
    if language.name.eq_ignore_case("SQL") {
        return Err(Error::invalid_clause(
            Some(language.span),
            "To write SQL functions, omit the LANGUAGE clause and write the function body \
             using 'AS (expression)'",
        ));
    }
    Ok(language.name.clone())
}

/// The language a CREATE TABLE FUNCTION is written in, rejecting a body and
/// LANGUAGE clause that do not agree.
fn table_function_language(
    stmt: &ast::CreateTableFunctionStatement,
    has_query_body: bool,
) -> Result<String> {
    let Some(language) = &stmt.language else {
        if matches!(stmt.body, Some(ast::FunctionBody::Code(_))) {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "Function cannot specify a literal string body without a LANGUAGE",
            ));
        }
        return Ok(if has_query_body { "SQL" } else { "UNDECLARED" }.to_string());
    };
    if language.name.eq_ignore_case("SQL") {
        return Err(Error::invalid_clause(
            Some(language.span),
            "To write SQL table-valued functions, omit the LANGUAGE clause and write the \
             function body using 'AS SELECT ...'",
        ));
    }
    if has_query_body {
        return Err(Error::invalid_clause(
            Some(stmt.span),
            "Function cannot specify a LANGUAGE and include a SQL body",
        ));
    }
    if !language.name.eq_ignore_case("REMOTE") && stmt.returns.is_none() {
        return Err(Error::invalid_clause(
            Some(stmt.span),
            format!(
                "TVF whose language is {} must specify a return type; only REMOTE TVF and SQL \
                 TVF can omit return type",
                language.name
            ),
        ));
    }
    Ok(language.name.clone())
}

fn table_signature_argument(argument: &FunctionArgument) -> TableValuedFunctionArgument {
    let signature_argument = match &argument.kind {
        r::ProcedureArgumentKind::Scalar(ty) => TableValuedFunctionArgument::positional(ty.clone()),
        r::ProcedureArgumentKind::Relation(columns) => {
            TableValuedFunctionArgument::relation_with_schema(columns.clone(), true)
        }
        r::ProcedureArgumentKind::AnyType => TableValuedFunctionArgument::any_scalar(),
        r::ProcedureArgumentKind::AnyTable => TableValuedFunctionArgument::any_relation(),
    };
    signature_argument.with_name(argument.name.clone())
}

fn scalar_signature_argument(argument: &FunctionArgument) -> r::ScalarFunctionSignatureArgument {
    r::ScalarFunctionSignatureArgument {
        name: argument.name.clone(),
        is_not_aggregate: argument.argument_kind == r::ArgumentKind::NotAggregate,
        ty: match &argument.kind {
            r::ProcedureArgumentKind::Scalar(ty) => {
                r::ScalarFunctionSignatureType::Concrete(ty.clone())
            }
            r::ProcedureArgumentKind::AnyType => r::ScalarFunctionSignatureType::AnyType,
            r::ProcedureArgumentKind::AnyTable | r::ProcedureArgumentKind::Relation(_) => {
                unreachable!("a relation argument is rejected before a scalar signature is built")
            }
        },
    }
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn coerce_to_declared_return_type(
        &mut self,
        body: r::Expr,
        declared: &Type,
        at: Option<Span>,
    ) -> Result<r::Expr> {
        self.coerce_expr_to_type(
            body,
            declared,
            types::CoercionMode::ImplicitCoercion,
            at,
            AnalysisKind::TypeMismatch,
            &|target, actual| {
                format!(
                    "Function declared to return {target} but the function body produces \
                     incompatible type {actual}"
                )
            },
        )
    }

    pub(in crate::analyzer) fn resolve_create_function(
        &mut self,
        stmt: &ast::CreateFunctionStatement,
    ) -> Result<r::Statement> {
        let name = &stmt.declaration.name;
        if stmt.scope == ast::CreateScope::Temporary
            && (name.names.len() > 1 || name.names.iter().any(|id| id.name.contains('.')))
        {
            return Err(Error::product_restriction(
                Some(name.span),
                TEMPORARY_FUNCTION_NAME_CONTAINS_A_PERIOD,
            ));
        }
        self.preflight_query_snapshot_parameters(stmt.as_node(), &stmt.declaration.parameters)?;
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            "CREATE FUNCTION",
        )?;
        let create_scope = create_scope(stmt.span, stmt.scope, "CREATE FUNCTION")?;
        if stmt.is_remote || stmt.connection.is_some() {
            return Err(Error::unsupported(
                "`REMOTE` / `WITH CONNECTION` on CREATE FUNCTION (connections are not modelled)",
            ));
        }

        let arguments = self.resolve_function_parameters(
            &stmt.declaration.parameters,
            DeclarationKind::ScalarFunction,
            stmt.is_aggregate,
        )?;

        let has_explicit_return_type = stmt.returns.is_some();
        let declared_return_type = stmt
            .returns
            .as_ref()
            .map(|ty| {
                self.resolve_signature_type(ty, "function signatures", TypeNames::WithInt64Aliases)
            })
            .transpose()?;

        let (sql_body, code_literal) = match &stmt.body {
            Some(ast::FunctionBody::Sql(sql)) => (Some(sql), None),
            Some(ast::FunctionBody::Code(code)) => (None, Some(code)),
            Some(ast::FunctionBody::Query(_)) | None => (None, None),
        };
        let language_string = scalar_function_language(stmt)?;

        if let Some(sql) = sql_body {
            reject_query_parameter_in_body(
                ast::visit::Node::Expr(&sql.expression),
                SQL_FUNCTION,
                &stmt.declaration.name.to_sql(),
            )?;
        }
        let templated = is_templated(&arguments);
        if templated && let Some(sql) = sql_body {
            let mut paths = sql.expression.catalog_table_paths();
            crate::analyzer::table_prefetch::sort_in_path_order(&mut paths);
            for path in paths {
                self.find_table(path)?;
            }
        }
        let mut aggregate_expression_list = Vec::new();
        let mut function_expression = None;
        let mut return_type = declared_return_type
            .clone()
            .unwrap_or_else(|| Type::Struct(Vec::new().into()));
        if let Some(sql) = sql_body
            && !templated
        {
            let resolved = if stmt.is_aggregate {
                let body = self.resolve_aggregate_function_body_expression(
                    &arguments,
                    &sql.expression,
                    stmt.span,
                )?;
                aggregate_expression_list = body.aggregate_expression_list;
                body.expr
            } else {
                self.resolve_function_body_expression(&arguments, &sql.expression)?
            };
            if resolved.value_collation().is_specified() {
                return Err(Error::invalid_clause_argument(
                    Some(sql.span),
                    format!(
                        "Collation {} in return type of user-defined function body is not allowed",
                        functions::collation_debug(&resolved.value_collation()),
                    ),
                ));
            }
            function_expression = Some(match &declared_return_type {
                None => {
                    return_type = resolved.ty().clone();
                    resolved
                }
                Some(declared) => self.coerce_to_declared_return_type(
                    resolved,
                    declared,
                    Some(sql.expression.span()),
                )?,
            });
        }

        let code = match (sql_body, code_literal) {
            (Some(sql), _) => self.src[sql.span.start + 1..sql.span.end - 1]
                .trim()
                .to_string(),
            (None, Some(code)) => string_literal_value(code)?,
            (None, None) => String::new(),
        };

        let sql_security = sql_security(stmt.sql_security);
        reject_scoped_sql_security(stmt.scope, sql_security, stmt.span)?;

        if !stmt.is_aggregate
            && create_scope != r::CreateScope::CreateTemp
            && checks_library_while_resolving(&language_string)
        {
            self.reject_mistyped_library(stmt.options.as_ref())?;
            if code_literal.is_none() && language_string == JAVASCRIPT {
                self.deferred_errors
                    .defer(ErrorPriority::RoutineBody, EMPTY_DEFINITION_BODY);
            }
        }
        let option_list =
            self.resolve_routine_options_list(stmt.options.as_ref(), OptionTarget::Function)?;

        let signature_result = if templated && declared_return_type.is_none() {
            r::ScalarFunctionSignatureType::AnyType
        } else {
            r::ScalarFunctionSignatureType::Concrete(return_type.clone())
        };
        Ok(r::Statement::CreateFunction(r::CreateFunctionStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.declaration.name),
            create_scope,
            create_mode,
            has_explicit_return_type,
            return_type,
            signature: r::ScalarFunctionSignature {
                arguments: arguments.iter().map(scalar_signature_argument).collect(),
                result: signature_result,
            },
            is_aggregate: stmt.is_aggregate,
            language: language_string,
            code,
            aggregate_expression_list,
            function_expression,
            option_list,
            sql_security,
            determinism_level: resolved_enum!(stmt.determinism, DeterminismLevel => DeterminismLevel {
                Unspecified, Deterministic, NotDeterministic, Immutable, Stable, Volatile
            }),
        }))
    }

    pub(in crate::analyzer) fn resolve_create_table_function(
        &mut self,
        stmt: &ast::CreateTableFunctionStatement,
    ) -> Result<r::Statement> {
        self.preflight_query_snapshot_parameters(stmt.as_node(), &stmt.declaration.parameters)?;
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            "CREATE TABLE FUNCTION",
        )?;
        let create_scope = create_scope(stmt.span, stmt.scope, "CREATE TABLE FUNCTION")?;
        if let Some(connection) = &stmt.with_connection
            && stmt.language.is_none()
        {
            return Err(Error::invalid_clause(
                Some(connection.span),
                "WITH CONNECTION clause must be used with LANGUAGE clause",
            ));
        }
        if stmt.with_connection.is_some() {
            return Err(Error::unsupported(
                "`WITH CONNECTION` on CREATE TABLE FUNCTION (connections are not modelled)",
            ));
        }

        let arguments = self.resolve_function_parameters(
            &stmt.declaration.parameters,
            DeclarationKind::TableFunction,
            false,
        )?;

        let has_explicit_return_schema = stmt.returns.is_some();
        let declared_schema = stmt
            .returns
            .as_ref()
            .map(|schema| {
                self.resolve_tvf_schema(
                    schema,
                    TypeNames::WithInt64Aliases,
                    "Invalid table-valued function output schema: each column requires a name, \
                     unless there is exactly one unnamed column, in which case the function \
                     returns a value table",
                )
            })
            .transpose()?;

        let (query, code_literal) = match &stmt.body {
            Some(ast::FunctionBody::Query(query)) => (Some(query.as_ref()), None),
            Some(ast::FunctionBody::Code(code)) => (None, Some(code)),
            None => (None, None),
            Some(ast::FunctionBody::Sql(_)) => {
                unreachable!("a table function body is Code or Query")
            }
        };
        let language_string = table_function_language(stmt, query.is_some())?;

        let code = match (query, code_literal) {
            (_, Some(code)) => string_literal_value(code)?,
            (Some(query), None) => self.src[query.span.start..query.span.end].to_string(),
            (None, None) => String::new(),
        };

        if let Some(query) = query {
            reject_query_parameter_in_body(
                ast::visit::Node::Query(query),
                SQL_FUNCTION,
                &stmt.declaration.name.to_sql(),
            )?;
        }
        let (resolved_query, output_column_list, return_schema) = match query {
            Some(query) if !is_templated(&arguments) => {
                let (query, outputs, schema) = self.resolve_table_function_body(
                    stmt.span,
                    query,
                    &arguments,
                    declared_schema,
                )?;
                (Some(query), outputs, Some(schema))
            }
            _ => (None, Vec::new(), declared_schema),
        };

        let sql_security = sql_security(stmt.sql_security);
        reject_scoped_sql_security(stmt.scope, sql_security, stmt.span)?;

        let option_list =
            self.resolve_routine_options_list(stmt.options.as_ref(), OptionTarget::TableFunction)?;

        let is_value_table = return_schema
            .as_ref()
            .is_some_and(|schema| is_value_table_schema(schema));
        Ok(r::Statement::CreateTableFunction(
            r::CreateTableFunctionStmt {
                hint_list: Vec::new(),
                name_path: identifier_vector(&stmt.declaration.name),
                create_scope,
                create_mode,
                argument_name_list: arguments.iter().map(|a| a.name.clone()).collect(),
                signature: TableValuedFunctionSignature {
                    arguments: arguments.iter().map(table_signature_argument).collect(),
                    result: match return_schema {
                        Some(columns) => TableValuedFunctionResult::RelationWithSchema(columns),
                        None => TableValuedFunctionResult::AnyRelation,
                    },
                },
                has_explicit_return_schema,
                option_list,
                language: language_string,
                code,
                query: resolved_query,
                output_column_list,
                is_value_table,
                sql_security,
            },
        ))
    }

    /// Resolves the query, output columns and schema of a SQL table function's body, coerced to
    /// the declared schema when there is one.
    fn resolve_table_function_body(
        &mut self,
        at: Span,
        query: &ast::Query,
        arguments: &[FunctionArgument],
        declared_schema: Option<Vec<Column>>,
    ) -> Result<(r::Scan, Vec<r::OutputColumn>, Vec<Column>)> {
        let (scan, namelist) = self.with_function_arguments(arguments, |analyzer| {
            analyzer.resolve_query(query, QUERY_PRODUCER)
        })?;
        let body_is_value_table = select_as::is_value_table(&namelist);
        let returns_value_table = body_is_value_table
            || declared_schema
                .as_ref()
                .is_some_and(|schema| is_value_table_schema(schema));
        let output_column_list: Vec<r::OutputColumn> = namelist
            .iter()
            .map(|named| r::OutputColumn {
                name: if returns_value_table && !is_internal_alias(&named.name) {
                    "$value".into()
                } else {
                    named.name.clone()
                },
                column: named.column.clone(),
            })
            .collect();
        if let Some(schema) = declared_schema {
            let (query, output_column_list) =
                self.coerce_tvf_body_to_return_schema(at, &schema, scan, output_column_list)?;
            return Ok((query, output_column_list, schema));
        }
        let mut schema = Vec::with_capacity(output_column_list.len());
        if body_is_value_table {
            schema.push(Column::new("", output_column_list[0].column.ty.clone()));
        } else {
            for output in &output_column_list {
                if is_internal_alias(&output.name) {
                    return Err(Error::invalid_clause(
                        Some(query.span),
                        "Table-valued function SQL body without a RETURNS TABLE clause is \
                         missing one or more explicit output column names",
                    ));
                }
                schema.push(Column::new(output.name.clone(), output.column.ty.clone()));
            }
        }
        Ok((scan, output_column_list, schema))
    }

    pub(in crate::analyzer) fn resolve_create_procedure(
        &mut self,
        stmt: &ast::CreateProcedureStatement,
    ) -> Result<r::Statement> {
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            "CREATE PROCEDURE",
        )?;
        let create_scope = create_scope(stmt.span, stmt.scope, "CREATE PROCEDURE")?;
        if create_scope == r::CreateScope::CreateTemp {
            return Err(Error::product_restriction(
                Some(stmt.span),
                crate::bigquery::CREATE_TEMP_PROCEDURE_IS_NOT_SUPPORTED,
            ));
        }

        let arguments =
            self.resolve_function_parameters(&stmt.parameters, DeclarationKind::Procedure, false)?;

        let external_security = sql_security(stmt.external_security);
        if external_security != r::SqlSecurity::Unspecified && stmt.body.is_some() {
            return Err(Error::invalid_clause(
                Some(stmt.span),
                "EXTERNAL SECURITY clause cannot be used with BEGIN END statement",
            ));
        }
        if stmt.connection.is_some() {
            return Err(Error::unsupported(
                "`WITH CONNECTION` on CREATE PROCEDURE (connections are not modelled)",
            ));
        }

        let procedure_body = match &stmt.body {
            None => String::new(),
            Some(body) => {
                reject_query_parameter_in_body(body.as_node(), PROCEDURE, &stmt.name.to_sql())?;
                crate::script::validate_procedure_body(stmt, body)?;
                self.src[body.span.start..body.span.end].to_string()
            }
        };

        let mut language_string = String::new();
        if let Some(language) = &stmt.language {
            if language.name.eq_ignore_case("SQL") {
                return Err(Error::invalid_clause(
                    Some(language.span),
                    "To write SQL procedure, write the function body using 'BEGIN ... END'",
                ));
            }
            if !a_procedure_language_runs_on_an_engine(&language.name) {
                return Err(Error::product_restriction(
                    Some(language.span),
                    procedure_does_not_support(&language.name),
                ));
            }
            language_string.clone_from(&language.name);
        }
        let code = match &stmt.code {
            Some(code) => string_literal_value(code)?,
            None => String::new(),
        };

        let mut option_list =
            self.resolve_procedure_options(stmt.options.as_ref(), stmt.body.is_some())?;
        if stmt.body.is_some() && !crate::bigquery::procedure_strict_mode_is_off(&option_list) {
            let simple = |parameter: &&ast::FunctionParameter| {
                matches!(parameter.ty, ast::FunctionParameterType::Simple(_))
            };
            if let Some(parameter) = stmt.parameters.parameters.iter().find(|p| !simple(p)) {
                let name = parameter
                    .name
                    .as_ref()
                    .expect("`resolve_function_parameters` requires every parameter's name");
                return Err(Error::product_restriction(
                    Some(parameter.span),
                    format!(
                        "{}{}",
                        crate::bigquery::ANY_TYPE_PROCEDURE_PARAMETER_NEEDS_LOOSE_STRICT_MODE,
                        name.name
                    ),
                ));
            }
        }
        if !self.analyze_options.deferred_procedure_options() {
            self.reject_procedure_options(stmt, &code, &mut option_list)?;
        }

        Ok(r::Statement::CreateProcedure(r::CreateProcedureStmt {
            hint_list: Vec::new(),
            name_path: identifier_vector(&stmt.name),
            create_scope,
            create_mode,
            argument_name_list: arguments.iter().map(|a| a.name.clone()).collect(),
            signature: r::ProcedureSignature {
                arguments: arguments
                    .iter()
                    .map(|a| r::ProcedureSignatureArgument {
                        name: a.name.clone(),
                        mode: a.mode,
                        kind: a.kind.clone(),
                    })
                    .collect(),
            },
            option_list,
            procedure_body,
            language: language_string,
            code,
            external_security,
        }))
    }

    fn resolve_function_parameters(
        &self,
        parameters: &ast::FunctionParameters,
        kind: DeclarationKind,
        is_aggregate: bool,
    ) -> Result<Vec<FunctionArgument>> {
        let (type_context, type_names, function_typed) = match kind {
            DeclarationKind::ScalarFunction => (
                "function arguments",
                TypeNames::WithInt64Aliases,
                "Function-typed arguments in UDFs are not supported",
            ),
            DeclarationKind::TableFunction => (
                "table function signatures",
                TypeNames::WithInt64Aliases,
                "Function-typed arguments in UDFs are not supported",
            ),
            DeclarationKind::Procedure => (
                "function arguments",
                TypeNames::BuiltinOnly,
                "Function-typed arguments are not supported in procedures",
            ),
        };
        let mut seen = NameSet::default();
        let mut arguments = Vec::with_capacity(parameters.parameters.len());
        for parameter in &parameters.parameters {
            let Some(name) = &parameter.name else {
                return Err(Error::invalid_clause(
                    Some(parameter.span),
                    "Parameters in function declarations must include both name and type",
                ));
            };
            if let ast::FunctionParameterType::Templated(templated) = &parameter.ty {
                if let Some(alias) = &parameter.alias {
                    return Err(Error::invalid_clause(
                        Some(alias.span),
                        "Templated arguments with type aliases are not supported yet",
                    ));
                }
                if !matches!(
                    templated.kind,
                    ast::TemplatedTypeKind::AnyType | ast::TemplatedTypeKind::AnyTable
                ) {
                    return Err(Error::feature_not_enabled(
                        Some(templated.span),
                        "Templated arguments other than ANY TYPE or ANY TABLE in function \
                         declarations are not supported yet",
                    ));
                }
            }
            if let Some(alias) = &parameter.alias {
                return Err(Error::invalid_clause(
                    Some(alias.span),
                    "Non-templated arguments in function declarations do not support type aliases",
                ));
            }
            if kind == DeclarationKind::Procedure
                && is_table_parameter(parameter)
                && matches!(
                    parameter.mode,
                    ast::ProcedureParameterMode::Out | ast::ProcedureParameterMode::InOut
                )
            {
                return Err(Error::invalid_clause(
                    Some(parameter.span),
                    "Table parameters cannot have OUT or INOUT mode",
                ));
            }
            if parameter.is_not_aggregate && !is_aggregate {
                return Err(Error::invalid_clause(
                    Some(parameter.span),
                    "Parameters can only be marked NOT AGGREGATE in functions created with \
                     CREATE AGGREGATE FUNCTION",
                ));
            }
            if !seen.insert(&name.name) {
                return Err(Error::duplicate_name(
                    Some(name.span),
                    format!("Duplicate argument name {}", name.name),
                ));
            }
            if is_table_parameter(parameter) {
                if kind == DeclarationKind::ScalarFunction {
                    return Err(Error::invalid_clause(
                        Some(parameter.span),
                        "TABLE parameters are not allowed in CREATE FUNCTION statement",
                    ));
                }
                if parameter.default_value.is_some() {
                    return Err(Error::invalid_clause(
                        Some(parameter.span),
                        "TABLE parameters are not allowed to have default values",
                    ));
                }
            } else if let Some(default_value) = &parameter.default_value {
                return Err(Error::feature_not_enabled(
                    Some(default_value.span()),
                    "Function arguments with DEFAULT values are not supported",
                ));
            }
            let argument_kind = match &parameter.ty {
                // Ahead of the types it names: `FUNCTION<MissingType -> INT64>` answers this.
                ast::FunctionParameterType::Simple(ty)
                    if matches!(ty.kind, ast::TypeKind::Function { .. }) =>
                {
                    return Err(Error::feature_not_enabled(Some(ty.span), function_typed));
                }
                ast::FunctionParameterType::Simple(ty) => r::ProcedureArgumentKind::Scalar(
                    self.resolve_signature_type(ty, type_context, type_names)?,
                ),
                ast::FunctionParameterType::Table(schema) => {
                    r::ProcedureArgumentKind::Relation(self.resolve_tvf_schema(
                        schema,
                        type_names,
                        "Invalid table argument for table-valued function: each column requires a \
                         name, unless there is exactly one unnamed column, in which case the \
                         function argument is a value table",
                    )?)
                }
                ast::FunctionParameterType::Templated(templated) => match templated.kind {
                    ast::TemplatedTypeKind::AnyTable => r::ProcedureArgumentKind::AnyTable,
                    _ => r::ProcedureArgumentKind::AnyType,
                },
            };
            arguments.push(FunctionArgument {
                name: name.name.clone(),
                kind: argument_kind,
                mode: resolved_enum!(parameter.mode, ProcedureParameterMode => ProcedureArgumentMode {
                    NotSet, In, Out, InOut
                }),
                argument_kind: match (is_aggregate, parameter.is_not_aggregate) {
                    (false, _) => r::ArgumentKind::Scalar,
                    (true, false) => r::ArgumentKind::Aggregate,
                    (true, true) => r::ArgumentKind::NotAggregate,
                },
            });
        }
        Ok(arguments)
    }

    pub(in crate::analyzer) fn resolve_drop_function(
        &mut self,
        stmt: &ast::DropObjectStatement,
    ) -> Result<r::Statement> {
        let argument_types = stmt
            .parameters
            .as_ref()
            .map(|parameters| {
                let parameters = parameters.parameters.iter();
                parameters
                    .map(|parameter| self.resolve_drop_function_parameter(parameter))
                    .collect::<Result<Vec<Type>>>()
            })
            .transpose()?;
        Ok(r::Statement::DropFunction(r::DropFunctionStmt {
            hint_list: Vec::new(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            argument_types,
        }))
    }

    pub(in crate::analyzer) fn resolve_drop_table_function(
        &mut self,
        stmt: &ast::DropObjectStatement,
    ) -> Result<r::Statement> {
        if let Some(parameters) = &stmt.parameters {
            return Err(Error::parse(
                self.src,
                parameters.span,
                "Parameters are not supported for DROP TABLE FUNCTION because table functions \
                 don't support overloading",
            ));
        }
        Ok(r::Statement::DropTableFunction(r::DropTableFunctionStmt {
            hint_list: Vec::new(),
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
        }))
    }

    fn resolve_drop_function_parameter(&self, parameter: &ast::FunctionParameter) -> Result<Type> {
        if let Some(alias) = &parameter.alias {
            return Err(Error::invalid_clause(
                Some(alias.span),
                match parameter.ty {
                    ast::FunctionParameterType::Templated(_) => {
                        "Templated arguments with type aliases are not supported yet"
                    }
                    ast::FunctionParameterType::Simple(_)
                    | ast::FunctionParameterType::Table(_) => {
                        "Non-templated arguments in DROP FUNCTION do not support type aliases"
                    }
                },
            ));
        }
        if is_table_parameter(parameter) {
            return Err(Error::unsupported(
                "a table argument in DROP FUNCTION (BigQuery returns internal error 21631273 for \
                 both `ANY TABLE` and `TABLE<...>` arguments, so there is no behavior to follow)",
            ));
        }
        match &parameter.ty {
            ast::FunctionParameterType::Simple(ty) => {
                self.resolve_signature_type(ty, "function arguments", TypeNames::WithInt64Aliases)
            }
            ast::FunctionParameterType::Templated(templated) => Err(Error::feature_not_enabled(
                Some(templated.span),
                match templated.kind {
                    ast::TemplatedTypeKind::AnyString => {
                        "Templated arguments with ANY STRING are not supported"
                    }
                    ast::TemplatedTypeKind::AnyType => {
                        "Templated arguments in DROP FUNCTION are not supported yet"
                    }
                    _ => {
                        "Templated arguments other than ANY TYPE or ANY TABLE in DROP FUNCTION \
                         are not supported yet"
                    }
                },
            )),
            ast::FunctionParameterType::Table(_) => {
                unreachable!("a table parameter returned above")
            }
        }
    }

    fn resolve_signature_type(
        &self,
        ty: &ast::Type,
        context: &str,
        names: TypeNames,
    ) -> Result<Type> {
        types::resolve_signature_type(ty, self.catalog, self.src, context, names)
    }

    fn resolve_tvf_schema(
        &self,
        schema: &ast::TvfSchema,
        names: TypeNames,
        unnamed_column_error: &str,
    ) -> Result<Vec<Column>> {
        let mut columns = Vec::with_capacity(schema.columns.len());
        let mut seen = NameSet::default();
        for column in &schema.columns {
            let ty = self.resolve_signature_type(&column.ty, "table function signatures", names)?;
            let name = column.name.as_ref().map_or("", |name| &name.name);
            if column.name.is_some() && !seen.insert(name) {
                return Err(Error::unsupported(
                    "a table function signature that names one column twice",
                ));
            }
            columns.push(Column::new(name, ty));
        }
        if columns.len() != 1 && columns.iter().any(|column| column.name().is_empty()) {
            return Err(Error::invalid_clause(
                Some(schema.span),
                unnamed_column_error,
            ));
        }
        Ok(columns)
    }

    fn with_function_arguments<T>(
        &mut self,
        arguments: &[FunctionArgument],
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let saved = std::mem::replace(&mut self.function_arguments, arguments.to_vec());
        let out = f(self);
        self.function_arguments = saved;
        out
    }

    pub(in crate::analyzer) fn resolve_function_body_expression(
        &mut self,
        arguments: &[FunctionArgument],
        expr: &ast::Expr,
    ) -> Result<r::Expr> {
        self.with_function_arguments(arguments, |analyzer| {
            analyzer.resolve_expr_in_clause(
                "SQL function body for non-AGGREGATE function",
                expr,
                &Scope::empty(),
            )
        })
    }

    fn resolve_aggregate_function_body_expression(
        &mut self,
        arguments: &[FunctionArgument],
        expr: &ast::Expr,
        statement: Span,
    ) -> Result<aggregate::AggregateFunctionBody> {
        let body = self.with_function_arguments(arguments, |analyzer| {
            analyzer.resolve_aggregate_function_body("SQL function body", expr)
        })?;
        if body.has_grouping_call {
            return Err(Error::invalid_clause(
                Some(statement),
                "GROUPING function is not supported in SQL function body.",
            ));
        }
        if body.has_a_pre_aggregate_column {
            return Err(Error::feature_not_enabled(
                Some(expr.span()),
                "Function body with aggregate functions with ORDER BY not currently supported",
            ));
        }
        if let Some((name, at)) = aggregate_argument_outside_aggregate(&body.expr) {
            return Err(Error::invalid_clause(
                at,
                format!(
                    "Function argument {} cannot be referenced outside aggregate function calls \
                     unless marked as NOT AGGREGATE",
                    crate::lexer::keyword::to_identifier_literal(name)
                ),
            ));
        }
        Ok(body)
    }

    fn coerce_tvf_body_to_return_schema(
        &mut self,
        at: Span,
        required: &[Column],
        scan: r::Scan,
        provided: Vec<r::OutputColumn>,
    ) -> Result<(r::Scan, Vec<r::OutputColumn>)> {
        let required_is_value_table = is_value_table_schema(required);
        let provided_is_value_table = matches!(&provided[..], [only] if &*only.name == "$value");

        let mut chosen = Vec::with_capacity(required.len());
        for column in required {
            let index = if required_is_value_table || provided_is_value_table {
                0
            } else {
                let mut matches = provided
                    .iter()
                    .enumerate()
                    .filter(|(_, output)| output.name.eq_ignore_case(column.name()));
                let problem = match (matches.next(), matches.next()) {
                    (Some((index, _)), None) => Ok(index),
                    (Some(_), Some(_)) => Err("returned multiple times"),
                    (None, _) => Err("not returned"),
                };
                problem.map_err(|problem| {
                    Error::invalid_clause(
                        Some(at),
                        format!(
                            "Required column name {} {problem} from SQL body of CREATE TABLE \
                             FUNCTION statement",
                            column.name()
                        ),
                    )
                })?
            };
            let output = &provided[index];
            if output.column.collation.is_specified() {
                let column_name = if required_is_value_table {
                    "value-table column".to_string()
                } else {
                    format!("output column {}", column.name())
                };
                return Err(Error::invalid_clause_argument(
                    Some(at),
                    format!(
                        "Collation {} on {column_name} is not allowed when an explicit result \
                         schema is present",
                        functions::collation_debug(&output.column.collation),
                    ),
                ));
            }
            if !types::implicitly_coerces_to(
                &r::Expr::local_column_ref(output.column.clone()),
                column.ty(),
            )? {
                let (column_name, role) = if required_is_value_table {
                    ("Value-table column".to_string(), "the value-table column")
                } else {
                    (format!("Column {}", column.name()), "this column")
                };
                return Err(Error::type_mismatch(
                    Some(at),
                    format!(
                        "{column_name} for the output table of a CREATE TABLE FUNCTION statement \
                         has type {}, but the SQL body provides incompatible type {} for {role}",
                        column.ty().short_type_name(),
                        output.column.ty.short_type_name(),
                    ),
                ));
            }
            chosen.push((index, column));
        }

        let rearranges = required.len() != provided.len()
            || (!required_is_value_table && provided_is_value_table)
            || chosen
                .iter()
                .enumerate()
                .any(|(required_index, (provided_index, column))| {
                    required_index != *provided_index
                        || provided[*provided_index].column.ty != *column.ty()
                });
        if !rearranges {
            return Ok((scan, provided));
        }

        let producer = self.new_subquery_producer();
        let mut computed = Vec::new();
        let mut outputs = Vec::with_capacity(chosen.len());
        for (provided_index, column) in chosen {
            let source = &provided[provided_index].column;
            let renamed = if !required_is_value_table {
                column.name()
            } else {
                source.name.as_ref()
            };
            let reused = source.ty == *column.ty() && renamed.eq_ignore_case(&source.name);
            let output_column = if reused {
                source.clone()
            } else {
                let expr = types::add_cast_or_convert_literal(
                    r::Expr::local_column_ref(source.clone()),
                    column.ty(),
                    self.fold_env(),
                    None,
                )?;
                let output_column = self.new_column_for_expr(producer.clone(), renamed, &expr);
                computed.push(r::ComputedColumn {
                    column: output_column.clone(),
                    expr,
                });
                output_column
            };
            let name = if required_is_value_table && !is_internal_alias(&output_column.name) {
                "$value".into()
            } else if !required_is_value_table && provided_is_value_table {
                required[outputs.len()].name().into()
            } else {
                output_column.name.clone()
            };
            outputs.push(r::OutputColumn {
                name,
                column: output_column,
            });
        }
        let column_list = outputs.iter().map(|o| o.column.clone()).collect();
        Ok((project_scan(scan, computed, column_list), outputs))
    }
}

fn reject_scoped_sql_security(
    scope: ast::CreateScope,
    sql_security: r::SqlSecurity,
    span: Span,
) -> Result<()> {
    if scope == ast::CreateScope::Default || sql_security == r::SqlSecurity::Unspecified {
        return Ok(());
    }
    // `create_scope` accepts no other scope.
    Err(Error::invalid_clause(
        Some(span),
        "SQL SECURITY clause is not supported on statements with the TEMP modifier.",
    ))
}

fn aggregate_argument_outside_aggregate(expr: &r::Expr) -> Option<(&str, Option<Span>)> {
    crate::resolved::visit::Node::Expr(expr)
        .descendants()
        .find_map(|node| match node {
            crate::resolved::visit::Node::Expr(r::Expr::ArgumentRef {
                name,
                argument_kind: r::ArgumentKind::Aggregate,
                parse_location,
                ..
            }) => Some((name.as_str(), *parse_location)),
            _ => None,
        })
}

const SQL_FUNCTION: &str = "SQL function";

const PROCEDURE: &str = "procedure";

fn is_templated(arguments: &[FunctionArgument]) -> bool {
    arguments.iter().any(|argument| {
        matches!(
            argument.kind,
            r::ProcedureArgumentKind::AnyType | r::ProcedureArgumentKind::AnyTable
        )
    })
}

fn reject_query_parameter_in_body(
    root: ast::visit::Node<'_>,
    routine: &str,
    name: &str,
) -> Result<()> {
    let parameter = root.descendants().find_map(|node| match node.as_expr() {
        Some(ast::Expr::NamedParameter { name, span }) => Some((*span, format!("@{}", name.name))),
        Some(ast::Expr::PositionalParameter { span, .. }) => Some((*span, "?".to_string())),
        _ => None,
    });
    match parameter {
        Some((span, parameter)) => Err(Error::invalid_clause_argument(
            Some(span),
            format!(
                "Query parameter is not allowed in the body of {routine} '{name}': {parameter}"
            ),
        )),
        None => Ok(()),
    }
}

pub(in crate::analyzer) fn is_value_table_schema(columns: &[Column]) -> bool {
    matches!(columns, [only] if only.name().is_empty())
}

fn string_literal_value(expr: &ast::Expr) -> Result<String> {
    match expr {
        ast::Expr::StringLiteral { value, .. } => Ok(value.clone()),
        _ => Err(Error::unsupported(
            "a non-literal function code body (the grammar admits only a string literal)",
        )),
    }
}

pub(in crate::analyzer) fn is_table_parameter(parameter: &ast::FunctionParameter) -> bool {
    match &parameter.ty {
        ast::FunctionParameterType::Table(_) => true,
        ast::FunctionParameterType::Templated(templated) => {
            templated.kind == ast::TemplatedTypeKind::AnyTable
        }
        ast::FunctionParameterType::Simple(_) => false,
    }
}

pub(super) fn sql_security(security: ast::SqlSecurity) -> r::SqlSecurity {
    resolved_enum!(security, SqlSecurity => SqlSecurity { Unspecified, Definer, Invoker })
}

pub(in crate::analyzer) fn relation_argument<'a>(
    arguments: &'a [FunctionArgument],
    name: &str,
) -> Option<&'a FunctionArgument> {
    arguments.iter().find(|argument| {
        argument.name.eq_ignore_case(name)
            && matches!(argument.kind, r::ProcedureArgumentKind::Relation(_))
    })
}

pub(in crate::analyzer) fn scalar_argument<'a>(
    arguments: &'a [FunctionArgument],
    name: &str,
) -> Option<(&'a str, &'a Type, r::ArgumentKind)> {
    arguments.iter().find_map(|argument| match &argument.kind {
        r::ProcedureArgumentKind::Scalar(ty) if argument.name.eq_ignore_case(name) => {
            Some((argument.name.as_str(), ty, argument.argument_kind))
        }
        _ => None,
    })
}
