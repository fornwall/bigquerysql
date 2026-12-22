use super::Parser;
use super::create::CreateHead;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::script::HeadLookback;

impl Parser<'_> {
    pub(super) fn parse_create_table_function(&mut self, head: CreateHead) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        if !self.at(TokenKind::LParen) {
            return Err(self.error(self.empty_span_after_prev(), "Expected ("));
        }
        let declaration = self.parse_function_declaration(name)?;
        let returns = self.parse_after(kw::RETURNS, |p| {
            if p.at_tvf_schema() {
                return p.parse_tvf_schema();
            }
            let returns = p.prev_span();
            let ty = p.parse_type()?;
            Err(p.error(returns.to(ty.span), "Expected keyword TABLE"))
        })?;
        let sql_security = self.parse_security_clause(kw::SQL)?;

        // These clauses come in any order.
        let (mut language, mut with_connection, mut options) = (None, None, None);
        let mut duplicate = None;
        loop {
            let repeated = if self.at(kw::LANGUAGE) {
                let parsed = self.parse_language()?;
                let at = parsed.span;
                language.replace(parsed).map(|_| ("LANGUAGE", at))
            } else if self.at_pair(kw::WITH, kw::CONNECTION) {
                let parsed = self.parse_with_connection_clause()?;
                let at = parsed.span;
                with_connection
                    .replace(parsed)
                    .map(|_| ("WITH CONNECTION", at))
            } else if self.eat(kw::OPTIONS) {
                let parsed = self.parse_options_list()?;
                let at = parsed.span;
                options.replace(parsed).map(|_| ("OPTIONS", at))
            } else {
                break;
            };
            duplicate = duplicate.or(repeated);
        }
        if let Some((clause, at)) = duplicate {
            return Err(self.error(at, format!("Duplicate {clause} clause")));
        }
        let body = self.parse_after(kw::AS, |p| {
            if p.at(TokenKind::StringLiteral) {
                return p.parse_string_literal().map(FunctionBody::Code);
            }
            Ok(FunctionBody::Query(Box::new(p.parse_query_after_as()?)))
        })?;
        Ok(CreateTableFunctionStatement {
            declaration,
            returns,
            options,
            language,
            with_connection,
            body,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            sql_security,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_create_function(
        &mut self,
        head: CreateHead,
        is_aggregate: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        self.require_after_path(TokenKind::LParen)?;
        let declaration = self.parse_function_declaration(name)?;
        let mut returns = None;
        let mut templated_returns = None;
        if self.eat(kw::RETURNS) {
            if self.at(kw::ANY) {
                templated_returns = Some(self.parse_templated_parameter_type()?.span);
            } else {
                returns = Some(self.parse_type()?);
            }
        }
        let sql_security = self.parse_security_clause(kw::SQL)?;
        let determinism = if self.eat_pair(kw::NOT, kw::DETERMINISTIC).is_some() {
            DeterminismLevel::NotDeterministic
        } else {
            self.eat_choice(&[
                (kw::DETERMINISTIC, DeterminismLevel::Deterministic),
                (kw::IMMUTABLE, DeterminismLevel::Immutable),
                (kw::STABLE, DeterminismLevel::Stable),
                (kw::VOLATILE, DeterminismLevel::Volatile),
            ])
            .unwrap_or(DeterminismLevel::Unspecified)
        };
        // `LANGUAGE` comes before or after `REMOTE` and `WITH CONNECTION`.
        let mut language = self.parse_at(kw::LANGUAGE, Self::parse_language)?;
        let is_remote = self.eat(kw::REMOTE);
        let connection = self.parse_optional_with_connection_clause()?;
        if language.is_none() && (is_remote || connection.is_some()) {
            language = self.parse_at(kw::LANGUAGE, Self::parse_language)?;
        }
        // `OPTIONS` comes before or after the body.
        let mut options = self.parse_optional_options_list()?;
        let body = self.parse_after(kw::AS, Self::parse_scalar_function_body)?;
        if options.is_none() && body.is_some() {
            options = self.parse_optional_options_list()?;
        }
        if let Some(span) = templated_returns {
            return Err(self.error(
                span,
                "Templated types are not allowed in the RETURNS clause",
            ));
        }
        Ok(CreateFunctionStatement {
            declaration,
            returns,
            language,
            connection,
            body,
            options,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_aggregate,
            is_if_not_exists,
            is_remote,
            sql_security,
            determinism,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_create_procedure(&mut self, head: CreateHead) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        self.require_after_path(TokenKind::LParen)?;
        let (parameters, span) = self.parenthesized(|p| {
            p.comma_separated_until(TokenKind::RParen, Self::parse_procedure_parameter)
        })?;
        let parameters = FunctionParameters { parameters, span };
        let external_security = self.parse_security_clause(kw::EXTERNAL)?;
        let connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        let (mut body, mut language, mut code) = (None, None, None);
        if let Some(begin) = self.eat_span(kw::BEGIN) {
            let parameters_before = self.parameters.len();
            let block = self.parse_begin_end_block(begin, None, HeadLookback::Unknown)?;
            let span = block.span;
            let statements = StatementList {
                items: vec![block],
                span,
            };
            body = Some(Script {
                statements,
                parameters: self.parameters[parameters_before..].to_vec(),
                span,
            });
        } else if let Some(start) = self.eat_span(kw::LANGUAGE) {
            let mut name = self.parse_identifier()?;
            name.span = start.to(name.span);
            language = Some(name);
            code = self.parse_after(kw::AS, Self::expect_string_literal)?;
        } else {
            return Err(self.unexpected());
        }
        Ok(CreateProcedureStatement {
            name,
            parameters,
            options,
            body,
            connection,
            language,
            code,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            external_security,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_procedure_parameter(&mut self) -> Result<FunctionParameter> {
        let start = self.span();
        let mode = self.eat_choice(&[
            (kw::IN, ProcedureParameterMode::In),
            (kw::OUT, ProcedureParameterMode::Out),
            (kw::INOUT, ProcedureParameterMode::InOut),
        ]);
        let name = self.parse_identifier()?;
        if self.at([TokenKind::RParen, TokenKind::Comma]) {
            return Err(self.error(
                self.span(),
                "Unexpected end of parameter. Parameters should be in the format \
                 [<parameter mode>] <parameter name> <type>. If IN/OUT/INOUT is intended \
                 to be the name of a parameter, it must be escaped with backticks",
            ));
        }
        let ty = self.parse_type_or_tvf_schema()?;
        Ok(FunctionParameter {
            name: Some(name),
            ty,
            alias: None,
            default_value: None,
            is_not_aggregate: false,
            mode: mode.unwrap_or(ProcedureParameterMode::NotSet),
            span: start.to(self.prev_span()),
        })
    }

    /// Parses the body of a scalar or aggregate function, after `AS`.
    fn parse_scalar_function_body(&mut self) -> Result<FunctionBody> {
        if self.at(TokenKind::StringLiteral) {
            return self.parse_string_literal().map(FunctionBody::Code);
        }
        if !self.at(TokenKind::LParen) {
            return Err(self.expected([TokenKind::LParen, TokenKind::StringLiteral]));
        }
        let lparen = self.bump();
        if self.at(kw::SELECT) {
            return Err(self.error_unprefixed(
                self.span(),
                "The body of each CREATE FUNCTION statement is an expression, not a query; \
                 to use a query as an expression, the query must be wrapped with additional \
                 parentheses to make it a scalar subquery expression",
            ));
        }
        let expression = self.parse_expr(0)?;
        let rparen = self.expect(TokenKind::RParen)?;
        Ok(FunctionBody::Sql(SqlFunctionBody {
            expression,
            span: lparen.to(rparen),
        }))
    }

    fn parse_function_declaration(&mut self, name: PathExpression) -> Result<FunctionDeclaration> {
        let parameters = self.parse_function_parameters()?;
        Ok(FunctionDeclaration {
            span: name.span.to(parameters.span),
            name,
            parameters,
        })
    }

    pub(super) fn parse_function_parameters(&mut self) -> Result<FunctionParameters> {
        let (parameters, span) = self.parenthesized(|p| {
            p.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_function_parameter)
        })?;
        Ok(FunctionParameters { parameters, span })
    }

    fn parse_function_parameter(&mut self) -> Result<FunctionParameter> {
        let start = self.span();
        let name = self.parse_if(self.at_parameter_name(), Self::parse_identifier)?;
        let ty = self.parse_type_or_tvf_schema()?;

        let alias = self.parse_optional_alias_with_required_as()?;

        let default_start = self.span();
        let default_value = self.parse_after(kw::DEFAULT, Self::parse_default_expression)?;
        let default_span = default_start.to(self.prev_span());
        let is_not_aggregate = self.eat(kw::NOT);
        if is_not_aggregate {
            self.expect(kw::AGGREGATE)?;
        }
        if default_value.is_some() && name.is_none() {
            return Err(self.error(
                default_span,
                "Default expression is only allowed for named parameters",
            ));
        }

        Ok(FunctionParameter {
            name,
            ty,
            alias,
            default_value,
            is_not_aggregate,
            mode: ProcedureParameterMode::NotSet,
            span: start.to(self.prev_span()),
        })
    }

    /// Parses what follows `DEFAULT` in a parameter or typed variable declaration.
    pub(super) fn parse_default_expression(&mut self) -> Result<Expr> {
        if self.at_column_list_spec() {
            return self.parse_column_list_spec();
        }
        self.parse_expr(0)
    }

    fn at_parameter_name(&self) -> bool {
        self.at_identifier() && (self.at_type_start(1) || self.at_nth(1, kw::ANY))
    }

    fn parse_type_or_tvf_schema(&mut self) -> Result<FunctionParameterType> {
        if self.at(kw::ANY) {
            return Ok(FunctionParameterType::Templated(
                self.parse_templated_parameter_type()?,
            ));
        }
        if self.at_tvf_schema() {
            return Ok(FunctionParameterType::Table(self.parse_tvf_schema()?));
        }
        Ok(FunctionParameterType::Simple(self.parse_type()?))
    }

    fn parse_templated_parameter_type(&mut self) -> Result<TemplatedParameterType> {
        let start = self.expect(kw::ANY)?;
        let kind = self.eat_choice(&[
            (kw::PROTO, TemplatedTypeKind::AnyProto),
            (kw::ENUM, TemplatedTypeKind::AnyEnum),
            (kw::STRUCT, TemplatedTypeKind::AnyStruct),
            (kw::ARRAY, TemplatedTypeKind::AnyArray),
        ]);
        let kind = match kind {
            Some(kind) => kind,
            None => {
                let Identifier { name, span } = self.parse_identifier()?;
                let kinds = [
                    ("table", TemplatedTypeKind::AnyTable),
                    ("type", TemplatedTypeKind::AnyType),
                    ("string", TemplatedTypeKind::AnyString),
                ];
                let named = kinds.iter().find(|(word, _)| name.eq_ignore_case(word));
                let Some(&(_, kind)) = named else {
                    return Err(self.error(span, "unexpected ANY template type"));
                };
                kind
            }
        };
        Ok(TemplatedParameterType {
            kind,
            span: start.to(self.prev_span()),
        })
    }

    fn at_tvf_schema(&self) -> bool {
        self.at_pair(kw::TABLE, TokenKind::Lt)
    }

    fn parse_tvf_schema(&mut self) -> Result<TvfSchema> {
        let start = self.bump();
        self.expect(TokenKind::Lt)?;
        let columns = self.comma_separated(Self::parse_tvf_schema_column)?;
        if !self.at_template_close() {
            return Err(self.expected([TokenKind::Comma, TokenKind::Gt]));
        }
        let end = self.expect_template_close()?;
        Ok(TvfSchema {
            columns,
            span: start.to(end),
        })
    }

    fn parse_tvf_schema_column(&mut self) -> Result<TvfSchemaColumn> {
        let start = self.span();
        Ok(TvfSchemaColumn {
            name: self.parse_if(self.at_parameter_name(), Self::parse_identifier)?,
            ty: self.parse_type()?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_language(&mut self) -> Result<Identifier> {
        self.bump();
        self.parse_identifier()
    }
}
