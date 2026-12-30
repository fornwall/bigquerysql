use super::{create_mode_of, identifier_vector, is_temp};
use crate::analyzer::procedure_options::strict_mode_is_off;
use crate::analyzer::{
    Analyzer, QUERY_PRODUCER, Scope, aggregate, functions, is_internal_alias, project_scan, types,
};
use crate::ascii::AsciiCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::post_resolver::TemporaryObjects;
use crate::bigquery::routine_language::{
    SQL, UNDECLARED, checks_library_while_resolving, is_spark_language,
};
use crate::bigquery::type_name::TypeNames;
use crate::catalog::{
    Column, ProcedureBody, TableValuedFunctionArgument, TableValuedFunctionArgumentKind,
    TableValuedFunctionResult, TableValuedFunctionSignature, checked,
};
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

const ANY_STRING_ARGUMENT: &str = "Templated arguments with ANY STRING are not supported";

#[derive(Clone)]
pub(crate) struct FunctionArgument {
    pub(crate) name: String,
    pub(crate) kind: TableValuedFunctionArgumentKind,
    pub(crate) mode: ast::ProcedureParameterMode,
    pub(crate) argument_kind: r::ArgumentKind,
}

/// The resolved body of a SQL table function.
pub(crate) struct TableFunctionBody {
    pub(crate) query: r::Scan,
    /// The columns of `query` that supply those of `schema`.
    pub(crate) output: Vec<r::OutputColumn>,
    /// `None` if a column has no name.
    pub(crate) schema: Option<Vec<Column>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclarationKind {
    ScalarFunction,
    TableFunction,
    Procedure,
}

/// The language a CREATE FUNCTION is written in, rejecting a body and
/// LANGUAGE clause that do not agree.
fn scalar_function_language(
    stmt: &ast::CreateFunctionStatement,
    sql_body: Option<&ast::SqlFunctionBody>,
) -> Result<String> {
    let language = stmt.language.as_ref();
    if language.is_none() && sql_body.is_none() {
        reject!(
            stmt.span,
            "Function must specify LANGUAGE or have a SQL body in parentheses"
        );
    }
    if language.is_some()
        && let Some(sql) = sql_body
    {
        if matches!(
            sql.expression.unparenthesized(),
            ast::Expr::StringLiteral { .. }
        ) {
            reject!(
                sql.span,
                "Function body should not be enclosed in ( ) for non-SQL functions"
            );
        }
        reject!(
            stmt.span,
            "Function cannot specify a LANGUAGE and include a SQL body"
        );
    }
    let Some(language) = language else {
        return Ok("SQL".to_string());
    };
    if stmt.returns.is_none() {
        reject!(stmt.span, "Non-SQL functions must specify a return type");
    }
    if language.name.eq_ignore_case("SQL") {
        reject!(
            language.span,
            "To write SQL functions, omit the LANGUAGE clause and write the function body using \
             'AS (expression)'"
        );
    }
    Ok(language.name.to_string())
}

/// The language a CREATE TABLE FUNCTION is written in, rejecting a body and
/// LANGUAGE clause that do not agree.
fn table_function_language(
    stmt: &ast::CreateTableFunctionStatement,
    has_query_body: bool,
) -> Result<String> {
    let Some(language) = &stmt.language else {
        if matches!(stmt.body, Some(ast::FunctionBody::Code(_))) {
            reject!(
                stmt.span,
                "Function cannot specify a literal string body without a LANGUAGE"
            );
        }
        return Ok(if has_query_body { SQL } else { UNDECLARED }.to_string());
    };
    if language.name.eq_ignore_case("SQL") {
        reject!(
            language.span,
            "To write SQL table-valued functions, omit the LANGUAGE clause and write the function \
             body using 'AS SELECT ...'"
        );
    }
    if has_query_body {
        reject!(
            stmt.span,
            "Function cannot specify a LANGUAGE and include a SQL body"
        );
    }
    if !language.name.eq_ignore_case("REMOTE") && stmt.returns.is_none() {
        reject!(
            stmt.span,
            "TVF whose language is {} must specify a return type; only REMOTE TVF and SQL TVF can \
             omit return type",
            language.name
        );
    }
    Ok(language.name.to_string())
}

impl FunctionArgument {
    /// The type of a parameter of a scalar function or procedure, which take no table.
    fn signature_type(&self) -> Option<Type> {
        match &self.kind {
            TableValuedFunctionArgumentKind::Scalar(ty) => Some(ty.clone()),
            TableValuedFunctionArgumentKind::AnyScalar => None,
            other => unreachable!("an earlier check rejects a parameter that takes {other:?}"),
        }
    }
}

fn procedure_arguments(arguments: &[FunctionArgument]) -> Vec<r::ProcedureSignatureArgument> {
    let argument = |argument: &FunctionArgument| r::ProcedureSignatureArgument {
        name: argument.name.clone(),
        mode: argument.mode,
        ty: argument.signature_type(),
    };
    arguments.iter().map(argument).collect()
}

impl Analyzer<'_> {
    pub(crate) fn coerce_to_declared_return_type(
        &mut self,
        body: r::Expr,
        declared: &Type,
        at: Option<Span>,
    ) -> Result<r::Expr> {
        self.coerce_expr_to_type(body, declared, at, &|target, actual| {
            format!(
                "Function declared to return {target} but the function body produces incompatible \
                 type {actual}"
            )
        })
    }

    pub(crate) fn resolve_create_function(
        &mut self,
        stmt: &ast::CreateFunctionStatement,
    ) -> Result<r::Statement> {
        let name = &stmt.declaration.name;
        if stmt.scope == ast::CreateScope::Temporary {
            if name.names.len() > 1 || name.names.iter().any(|id| id.name.contains('.')) {
                reject!(
                    name.span,
                    "Temporary function name contains a period, which is not allowed"
                );
            }
            if !self.analyze_options.in_script_or_session {
                reject!(
                    "CREATE TEMPORARY FUNCTION statements must be followed by an actual query."
                );
            }
        }
        self.preflight_query_snapshot_parameters(stmt.as_node())?;
        let create_mode = create_mode_of!(stmt, "CREATE FUNCTION")?;
        let is_temp = is_temp(stmt.span, stmt.scope, "CREATE FUNCTION")?;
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

        let sql_body = match &stmt.body {
            Some(ast::FunctionBody::Sql(sql)) => Some(sql),
            _ => None,
        };
        let language = scalar_function_language(stmt, sql_body)?;

        if let Some(sql) = sql_body {
            reject_query_parameter_in_body(
                sql.expression.descendants().find_map(query_parameter),
                SQL_FUNCTION,
                &stmt.declaration.name.to_sql(),
            )?;
        }
        let templated = is_templated(&arguments);
        if templated && let Some(sql) = sql_body {
            let mut paths = ast::visit::Node::Expr(&sql.expression).catalog_paths();
            crate::analyzer::table_prefetch::sort_in_path_order(&mut paths, |path| path);
            for path in paths {
                self.find_table(path)?;
            }
        }
        let mut aggregate_expression_list = Vec::new();
        let mut function_expression = None;
        let mut result = declared_return_type.clone();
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
                reject!(
                    sql.span,
                    "Collation {} in return type of user-defined function body is not allowed",
                    functions::collation_debug(&resolved.value_collation())
                );
            }
            function_expression = Some(match &declared_return_type {
                None => {
                    result = Some(resolved.ty().clone());
                    resolved
                }
                Some(declared) => self.coerce_to_declared_return_type(
                    resolved,
                    declared,
                    Some(sql.expression.span()),
                )?,
            });
        }

        let sql_security = stmt.sql_security;
        // `is_temp` accepts no other scope.
        if stmt.scope != ast::CreateScope::Default && sql_security != ast::SqlSecurity::Unspecified
        {
            reject!(
                stmt.span,
                "SQL SECURITY clause is not supported on statements with the TEMP modifier."
            );
        }

        if !stmt.is_aggregate && !is_temp && checks_library_while_resolving(&language) {
            self.reject_mistyped_library(stmt.options.as_ref())?;
        }
        let target = if is_temp {
            OptionTarget::TemporaryFunction
        } else {
            OptionTarget::Function
        };
        let option_list = self.resolve_options_list(stmt.options.as_ref(), target)?;
        if let Some(sql) = sql_body
            && templated
            && !is_temp
        {
            self.defer_temporary_objects(Node::Expr(&sql.expression), "function");
        }

        Ok(r::Statement::CreateFunction(r::CreateFunctionStmt {
            name_path: identifier_vector(&stmt.declaration.name),
            is_temp,
            create_mode,
            has_explicit_return_type,
            signature: r::FunctionSignature {
                arguments: arguments
                    .iter()
                    .map(|argument| r::FunctionSignatureArgument {
                        name: argument.name.clone(),
                        ty: argument.signature_type(),
                        is_not_aggregate: argument.argument_kind == r::ArgumentKind::NotAggregate,
                    })
                    .collect(),
                result,
            },
            is_aggregate: stmt.is_aggregate,
            language,
            code: self.function_code(stmt.body.as_ref()),
            aggregate_expression_list,
            function_expression,
            option_list,
            sql_security,
            determinism_level: stmt.determinism,
        }))
    }

    pub(crate) fn resolve_create_table_function(
        &mut self,
        stmt: &ast::CreateTableFunctionStatement,
    ) -> Result<r::Statement> {
        if is_temp(stmt.span, stmt.scope, "CREATE TABLE FUNCTION")? {
            reject!("CREATE TEMPORARY TABLE FUNCTION statements are not currently supported.");
        }
        self.preflight_query_snapshot_parameters(stmt.as_node())?;
        let create_mode = create_mode_of!(stmt, "CREATE TABLE FUNCTION")?;
        if let Some(connection) = &stmt.with_connection
            && stmt.language.is_none()
        {
            reject!(
                connection.span,
                "WITH CONNECTION clause must be used with LANGUAGE clause"
            );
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

        let query = match &stmt.body {
            Some(ast::FunctionBody::Query(query)) => Some(&**query),
            _ => None,
        };
        let language = table_function_language(stmt, query.is_some())?;

        if let Some(query) = query {
            reject_query_parameter_in_body(
                query.descendants().find_map(query_parameter),
                SQL_FUNCTION,
                &stmt.declaration.name.to_sql(),
            )?;
        }
        let (resolved_query, output_column_list, return_schema) = match query {
            Some(query) if !is_templated(&arguments) => {
                let body = self.resolve_table_function_body(
                    stmt.span,
                    query,
                    &arguments,
                    declared_schema,
                )?;
                if body.schema.is_none() {
                    reject!(
                        query.span,
                        "Table-valued function SQL body without a RETURNS TABLE clause is missing \
                         one or more explicit output column names"
                    );
                }
                (Some(body.query), body.output, body.schema)
            }
            _ => (None, Vec::new(), declared_schema),
        };
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::TableFunction)?;
        if let Some(query) = query
            && is_templated(&arguments)
        {
            self.defer_temporary_objects(query.as_node(), "table function");
        }

        let is_value_table = return_schema
            .as_ref()
            .is_some_and(|schema| is_value_table_schema(schema));
        Ok(r::Statement::CreateTableFunction(
            r::CreateTableFunctionStmt {
                name_path: identifier_vector(&stmt.declaration.name),
                create_mode,
                signature: TableValuedFunctionSignature {
                    arguments: arguments
                        .iter()
                        .map(|a| {
                            TableValuedFunctionArgument::new(a.kind.clone()).with_name(&a.name)
                        })
                        .collect(),
                    result: match return_schema {
                        Some(columns) => TableValuedFunctionResult::RelationWithSchema(columns),
                        None => TableValuedFunctionResult::AnyRelation,
                    },
                },
                has_explicit_return_schema,
                option_list,
                language,
                code: self.function_code(stmt.body.as_ref()),
                query: resolved_query,
                output_column_list,
                is_value_table,
                sql_security: stmt.sql_security,
            },
        ))
    }

    /// Defers the error for the temporary objects that the `body` of `object` names, which is
    /// resolved only where it is called.
    fn defer_temporary_objects(&mut self, body: Node<'_>, object: &str) {
        let mut named = TemporaryObjects::default();
        for path in body.catalog_paths() {
            if self.find_table(path).is_ok_and(|table| table.is_temporary) {
                named.tables.insert(path.name_strs().join("."));
            }
        }
        let calls = body.descendants().filter_map(|node| match node.as_expr() {
            Some(ast::Expr::FunctionCall { name, .. }) => Some(name.name_strs()),
            _ => None,
        });
        for name in calls {
            let function = self.catalog.find_function(&name);
            if function.is_ok_and(|function| function.is_temporary()) {
                named.functions.insert(name.join("."));
            }
        }
        self.deferred_errors
            .defer(Before::Query, named.error(object));
    }

    /// The code of a function in the language it is written in.
    fn function_code(&self, body: Option<&ast::FunctionBody>) -> String {
        let code = match body {
            None => "",
            Some(ast::FunctionBody::Code(code)) => code.string_literal_text(),
            Some(ast::FunctionBody::Query(query)) => &self.src[query.span.start..query.span.end],
            Some(ast::FunctionBody::Sql(sql)) => {
                self.src[sql.span.start + 1..sql.span.end - 1].trim()
            }
        };
        code.to_owned()
    }

    /// Resolves the body of a SQL table function, coerced to the declared schema when there is one.
    pub(crate) fn resolve_table_function_body(
        &mut self,
        at: Span,
        query: &ast::Query,
        arguments: &[FunctionArgument],
        declared_schema: Option<Vec<Column>>,
    ) -> Result<TableFunctionBody> {
        let (scan, scope) = self.with_function_arguments(arguments, |analyzer| {
            analyzer.resolve_query(query, QUERY_PRODUCER)
        })?;
        let body_is_value_table = scope.columns.is_value_table();
        let returns_value_table = body_is_value_table
            || declared_schema
                .as_ref()
                .is_some_and(|schema| is_value_table_schema(schema));
        let output_column_list: Vec<r::OutputColumn> = scope
            .columns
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
            let (query, output) =
                self.coerce_tvf_body_to_return_schema(at, &schema, scan, output_column_list)?;
            return Ok(TableFunctionBody {
                query,
                output,
                schema: Some(schema),
            });
        }
        let named = |output: &r::OutputColumn| {
            let name = if body_is_value_table {
                "".into()
            } else {
                output.name.clone()
            };
            (!is_internal_alias(&name)).then(|| Column::new(name, output.column.ty.clone()))
        };
        Ok(TableFunctionBody {
            schema: output_column_list.iter().map(named).collect(),
            query: scan,
            output: output_column_list,
        })
    }

    pub(crate) fn resolve_create_procedure(
        &mut self,
        stmt: &ast::CreateProcedureStatement,
    ) -> Result<r::Statement> {
        let create_mode = create_mode_of!(stmt, "CREATE PROCEDURE")?;
        if is_temp(stmt.span, stmt.scope, "CREATE PROCEDURE")? {
            reject!(stmt.span, "CREATE TEMP PROCEDURE is not supported");
        }
        let strict_modes = self.resolve_strict_modes(stmt)?;

        let arguments =
            self.resolve_function_parameters(&stmt.parameters, DeclarationKind::Procedure, false)?;

        if stmt.external_security != ast::SqlSecurity::Unspecified && stmt.body.is_some() {
            reject!(
                stmt.span,
                "EXTERNAL SECURITY clause cannot be used with BEGIN END statement"
            );
        }
        if stmt.connection.is_some() {
            return Err(Error::unsupported(
                "`WITH CONNECTION` on CREATE PROCEDURE (connections are not modelled)",
            ));
        }

        let procedure_body = match &stmt.body {
            None => String::new(),
            Some(body) => {
                let parameter = body.parameters.first().cloned();
                reject_query_parameter_in_body(parameter, PROCEDURE, &stmt.name.to_sql())?;
                crate::script::validate_procedure_body(stmt, body)?;
                self.src[body.span.start..body.span.end].to_string()
            }
        };

        if let Some(language) = &stmt.language {
            if language.name.eq_ignore_case("SQL") {
                reject!(
                    language.span,
                    "To write SQL procedure, write the function body using 'BEGIN ... END'"
                );
            }
            if !is_spark_language(&language.name) {
                reject!(
                    language.span,
                    "CREATE PROCEDURE does not support {}",
                    language.name
                );
            }
        }
        let mut option_list =
            self.resolve_procedure_options(stmt.options.as_ref(), strict_modes)?;
        if let Some(body) = &stmt.body
            && !strict_mode_is_off(&option_list)
        {
            let simple = |parameter: &&ast::FunctionParameter| {
                matches!(parameter.ty, ast::FunctionParameterType::Simple(_))
            };
            if let Some(parameter) = stmt.parameters.parameters.iter().find(|p| !simple(p)) {
                let name = parameter
                    .name
                    .as_ref()
                    .expect("`resolve_function_parameters` requires every parameter's name");
                reject!(
                    parameter.span,
                    "ANY TYPE parameter can only be used with procedure having \
                     OPTIONS(strict_mode=false): {}",
                    name.name
                );
            }
            checked(self.catalog.check_procedure_body(&ProcedureBody {
                name_path: &stmt.name.name_strs(),
                arguments: &procedure_arguments(&arguments),
                span: body.span,
                sql: self.src,
            }))?;
        }
        self.reject_procedure_options(stmt, &mut option_list)?;

        Ok(r::Statement::CreateProcedure(r::CreateProcedureStmt {
            name_path: identifier_vector(&stmt.name),
            create_mode,
            signature: r::ProcedureSignature {
                arguments: procedure_arguments(&arguments),
            },
            option_list,
            procedure_body,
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
                reject!(
                    parameter.span,
                    "Parameters in function declarations must include both name and type"
                );
            };
            if let ast::FunctionParameterType::Templated(templated) = &parameter.ty {
                if let Some(alias) = &parameter.alias {
                    reject!(
                        alias.span,
                        "Templated arguments with type aliases are not supported yet"
                    );
                }
                if !matches!(
                    templated.kind,
                    ast::TemplatedTypeKind::AnyType
                        | ast::TemplatedTypeKind::AnyTable
                        | ast::TemplatedTypeKind::AnyString
                ) {
                    reject!(
                        templated.span,
                        "Templated arguments other than ANY TYPE or ANY TABLE in function \
                         declarations are not supported yet"
                    );
                }
            }
            if let Some(alias) = &parameter.alias {
                reject!(
                    alias.span,
                    "Non-templated arguments in function declarations do not support type aliases"
                );
            }
            if kind == DeclarationKind::Procedure
                && parameter.is_table()
                && matches!(
                    parameter.mode,
                    ast::ProcedureParameterMode::Out | ast::ProcedureParameterMode::InOut
                )
            {
                reject!(
                    parameter.span,
                    "Table parameters cannot have OUT or INOUT mode"
                );
            }
            if parameter.is_not_aggregate && !is_aggregate {
                reject!(
                    parameter.span,
                    "Parameters can only be marked NOT AGGREGATE in functions created with CREATE \
                     AGGREGATE FUNCTION"
                );
            }
            if !seen.insert(&name.name) {
                reject!(name.span, "Duplicate argument name {}", name.name);
            }
            if parameter.is_table() {
                if kind == DeclarationKind::ScalarFunction {
                    reject!(
                        parameter.span,
                        "TABLE parameters are not allowed in CREATE FUNCTION statement"
                    );
                }
                if parameter.default_value.is_some() {
                    reject!(
                        parameter.span,
                        "TABLE parameters are not allowed to have default values"
                    );
                }
            } else if let Some(default_value) = &parameter.default_value {
                reject!(
                    default_value.span(),
                    "Function arguments with DEFAULT values are not supported"
                );
            }
            let argument_kind = match &parameter.ty {
                // Ahead of the types it names: `FUNCTION<MissingType -> INT64>` answers this.
                ast::FunctionParameterType::Simple(ty)
                    if matches!(ty.kind, ast::TypeKind::Function { .. }) =>
                {
                    reject!(ty.span, "{function_typed}");
                }
                ast::FunctionParameterType::Simple(ty) => TableValuedFunctionArgumentKind::Scalar(
                    self.resolve_signature_type(ty, type_context, type_names)?,
                ),
                ast::FunctionParameterType::Table(schema) => {
                    TableValuedFunctionArgumentKind::RelationWithSchema(self.resolve_tvf_schema(
                        schema,
                        type_names,
                        "Invalid table argument for table-valued function: each column requires a \
                         name, unless there is exactly one unnamed column, in which case the \
                         function argument is a value table",
                    )?)
                }
                ast::FunctionParameterType::Templated(templated) => match templated.kind {
                    ast::TemplatedTypeKind::AnyTable => {
                        TableValuedFunctionArgumentKind::AnyRelation
                    }
                    ast::TemplatedTypeKind::AnyString if kind != DeclarationKind::Procedure => {
                        reject!(templated.span, "{ANY_STRING_ARGUMENT}");
                    }
                    _ => TableValuedFunctionArgumentKind::AnyScalar,
                },
            };
            arguments.push(FunctionArgument {
                name: name.name.to_string(),
                kind: argument_kind,
                mode: parameter.mode,
                argument_kind: match (is_aggregate, parameter.is_not_aggregate) {
                    (false, _) => r::ArgumentKind::Scalar,
                    (true, false) => r::ArgumentKind::Aggregate,
                    (true, true) => r::ArgumentKind::NotAggregate,
                },
            });
        }
        Ok(arguments)
    }

    pub(crate) fn resolve_drop_function(&self, stmt: &ast::DropStatement) -> Result<r::Statement> {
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
            is_if_exists: stmt.is_if_exists,
            name_path: identifier_vector(&stmt.name),
            argument_types,
        }))
    }

    fn resolve_drop_function_parameter(&self, parameter: &ast::FunctionParameter) -> Result<Type> {
        if let Some(alias) = &parameter.alias {
            reject!(
                alias.span,
                "{}",
                match parameter.ty {
                    ast::FunctionParameterType::Templated(_) => {
                        "Templated arguments with type aliases are not supported yet"
                    }
                    ast::FunctionParameterType::Simple(_)
                    | ast::FunctionParameterType::Table(_) => {
                        "Non-templated arguments in DROP FUNCTION do not support type aliases"
                    }
                }
            );
        }
        if parameter.is_table() {
            return Err(Error::unsupported(
                "a table argument in DROP FUNCTION (BigQuery returns internal error 21631273 for \
                 both `ANY TABLE` and `TABLE<...>` arguments, so there is no behavior to follow)",
            ));
        }
        match &parameter.ty {
            ast::FunctionParameterType::Simple(ty) => {
                self.resolve_signature_type(ty, "function arguments", TypeNames::WithInt64Aliases)
            }
            ast::FunctionParameterType::Templated(templated) => Err(invalid!(
                templated.span,
                "{}",
                match templated.kind {
                    ast::TemplatedTypeKind::AnyString => ANY_STRING_ARGUMENT,
                    ast::TemplatedTypeKind::AnyType => {
                        "Templated arguments in DROP FUNCTION are not supported yet"
                    }
                    _ => {
                        "Templated arguments other than ANY TYPE or ANY TABLE in DROP FUNCTION are \
                         not supported yet"
                    }
                }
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
        types::resolve_signature_type(ty, self.src, context, names)
    }

    fn resolve_tvf_schema(
        &self,
        schema: &ast::TvfSchema,
        names: TypeNames,
        unnamed_column_error: &str,
    ) -> Result<Vec<Column>> {
        let mut columns = Vec::with_capacity(schema.columns.len());
        for column in &schema.columns {
            let ty = self.resolve_signature_type(&column.ty, "table function signatures", names)?;
            let name = column.name.as_ref().map_or("", |name| &name.name);
            columns.push(Column::new(name, ty));
        }
        if columns.len() != 1 && columns.iter().any(|column| column.name.is_empty()) {
            reject!(schema.span, "{unnamed_column_error}");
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

    pub(crate) fn resolve_function_body_expression(
        &mut self,
        arguments: &[FunctionArgument],
        expr: &ast::Expr,
    ) -> Result<r::Expr> {
        self.with_function_arguments(arguments, |analyzer| {
            analyzer.resolve_expr_in(
                "SQL function body for non-AGGREGATE function",
                expr,
                &Scope::default(),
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
            reject!(
                statement,
                "GROUPING function is not supported in SQL function body."
            );
        }
        if body.has_a_pre_aggregate_column {
            reject!(
                expr.span(),
                "Function body with aggregate functions with ORDER BY not currently supported"
            );
        }
        if let Some((name, at)) = aggregate_argument_outside_aggregate(&body.expr) {
            reject!(
                at,
                "Function argument {} cannot be referenced outside aggregate function calls \
                 unless marked as NOT AGGREGATE",
                crate::lexer::keyword::to_identifier_literal(name)
            );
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
                    .filter(|(_, output)| output.name.eq_ignore_case(&column.name));
                let problem = match (matches.next(), matches.next()) {
                    (Some((index, _)), None) => Ok(index),
                    (Some(_), Some(_)) => Err("returned multiple times"),
                    (None, _) => Err("not returned"),
                };
                problem.map_err(|problem| {
                    invalid!(
                        at,
                        "Required column name {} {problem} from SQL body of CREATE TABLE FUNCTION \
                         statement",
                        column.name
                    )
                })?
            };
            let output = &provided[index];
            if output.column.collation.is_specified() {
                let column_name = if required_is_value_table {
                    "value-table column".to_string()
                } else {
                    format!("output column {}", column.name)
                };
                reject!(
                    at,
                    "Collation {} on {column_name} is not allowed when an explicit result schema \
                     is present",
                    functions::collation_debug(&output.column.collation)
                );
            }
            if !types::implicitly_coerces_to(
                &r::Expr::local_column_ref(output.column.clone()),
                &column.ty,
            ) {
                let (column_name, role) = if required_is_value_table {
                    ("Value-table column".to_string(), "the value-table column")
                } else {
                    (format!("Column {}", column.name), "this column")
                };
                return Err(Error::type_mismatch(
                    at,
                    format!(
                        "{column_name} for the output table of a CREATE TABLE FUNCTION statement \
                         has type {}, but the SQL body provides incompatible type {} for {role}",
                        column.ty.short_type_name(),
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
                        || provided[*provided_index].column.ty != column.ty
                });
        if !rearranges {
            return Ok((scan, provided));
        }

        let producer = self.new_subquery_producer();
        let mut computed = Vec::new();
        let mut outputs = Vec::with_capacity(chosen.len());
        for (provided_index, column) in chosen {
            let source = &provided[provided_index].column;
            let renamed = if required_is_value_table {
                &source.name
            } else {
                &column.name
            };
            let reused = source.ty == column.ty && renamed.eq_ignore_case(&source.name);
            let output_column = if reused {
                source.clone()
            } else {
                let expr = types::add_cast_or_convert_literal(
                    r::Expr::local_column_ref(source.clone()),
                    &column.ty,
                    self.fold_env(),
                    None,
                )?;
                computed.push(self.compute_column(&producer, renamed.clone(), expr));
                computed[computed.len() - 1].column.clone()
            };
            let name = if required_is_value_table && !is_internal_alias(&output_column.name) {
                "$value".into()
            } else if !required_is_value_table && provided_is_value_table {
                required[outputs.len()].name.clone()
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
            TableValuedFunctionArgumentKind::AnyScalar
                | TableValuedFunctionArgumentKind::AnyRelation
        )
    })
}

fn query_parameter(node: Node<'_>) -> Option<ast::QueryParameter> {
    let (name, span) = match node.as_expr()? {
        ast::Expr::NamedParameter { name, span } => (Some(name.clone()), *span),
        ast::Expr::PositionalParameter { span, .. } => (None, *span),
        _ => return None,
    };
    Some(ast::QueryParameter { name, span })
}

fn reject_query_parameter_in_body(
    parameter: Option<ast::QueryParameter>,
    routine: &str,
    routine_name: &str,
) -> Result<()> {
    let Some(parameter) = parameter else {
        return Ok(());
    };
    let written = match parameter.name {
        Some(name) => format!("@{}", name.name),
        None => "?".to_owned(),
    };
    reject!(
        parameter.span,
        "Query parameter is not allowed in the body of {routine} '{routine_name}': {written}"
    )
}

pub(crate) fn is_value_table_schema(columns: &[Column]) -> bool {
    matches!(columns, [only] if only.name.is_empty())
}

pub(crate) fn relation_argument<'a>(
    arguments: &'a [FunctionArgument],
    name: &str,
) -> Option<&'a FunctionArgument> {
    arguments.iter().find(|argument| {
        argument.name.eq_ignore_case(name)
            && matches!(
                argument.kind,
                TableValuedFunctionArgumentKind::RelationWithSchema { .. }
            )
    })
}

pub(crate) fn scalar_argument<'a>(
    arguments: &'a [FunctionArgument],
    name: &str,
) -> Option<(&'a str, &'a Type, r::ArgumentKind)> {
    arguments.iter().find_map(|argument| match &argument.kind {
        TableValuedFunctionArgumentKind::Scalar(ty) if argument.name.eq_ignore_case(name) => {
            Some((argument.name.as_str(), ty, argument.argument_kind))
        }
        _ => None,
    })
}
