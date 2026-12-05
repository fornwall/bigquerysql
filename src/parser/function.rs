use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;
use crate::parser::script::HeadLookback;

#[derive(Default)]
struct TvfDeclarationOptions {
    language: Option<Identifier>,
    with_connection: Option<WithConnectionClause>,
    options: Option<OptionsList>,
}

impl Parser<'_> {
    pub(super) fn parse_create_table_function_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let declaration = self.parse_function_declaration()?;
        let returns = self.parse_returns_tvf_schema()?;
        let sql_security = self.parse_security_clause(kw!("sql"))?;
        let TvfDeclarationOptions {
            language,
            with_connection,
            options,
        } = self.parse_tvf_declaration_options()?;
        let body = self.parse_optional_function_body()?;

        let span = start.to(self.prev_span());
        Ok(CreateTableFunctionStatement {
            declaration,
            returns,
            options,
            language,
            with_connection,
            body,
            scope,
            is_or_replace,
            is_if_not_exists,
            sql_security,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_function_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
        is_aggregate: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let declaration = self.parse_function_declaration()?;
        let (returns, templated_returns) = self.parse_returns_type()?;
        let sql_security = self.parse_security_clause(kw!("sql"))?;
        let determinism = self.parse_determinism_level();
        let (language, is_remote, connection) = self.parse_language_or_remote_with_connection()?;
        let (options, body) = self.parse_unordered_options_body()?;

        if let Some(span) = templated_returns {
            return Err(self.error(
                span,
                "Templated types are not allowed in the RETURNS clause",
            ));
        }

        let span = start.to(self.prev_span());
        Ok(CreateFunctionStatement {
            declaration,
            returns,
            language,
            connection,
            body,
            options,
            scope,
            is_or_replace,
            is_aggregate,
            is_if_not_exists,
            is_remote,
            sql_security,
            determinism,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_procedure_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_path_expression()?;
        if !self.at_lparen() {
            return Err(self.expected_dot_or(Expectation::Token("(")));
        }
        let parameters = self.parse_procedure_parameters()?;
        let external_security = self.parse_security_clause(kw!("external"))?;
        let connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        let (body, language, code) = self.parse_procedure_body()?;

        let span = start.to(self.prev_span());
        Ok(CreateProcedureStatement {
            name,
            parameters,
            options,
            body,
            connection,
            language,
            code,
            scope,
            is_or_replace,
            is_if_not_exists,
            external_security,
            span,
        }
        .into())
    }

    fn parse_procedure_body(
        &mut self,
    ) -> Result<(Option<Script>, Option<Identifier>, Option<Expr>)> {
        if let Some(begin) = self.eat_unreserved_span(kw!("begin")) {
            let block = self.parse_begin_end_block(begin, None, HeadLookback::Absent)?;
            let span = block.span;
            let statements = StatementList {
                statements: vec![block],
                span,
            };
            return Ok((Some(Script { statements, span }), None, None));
        }
        if let Some(language) = self.eat_unreserved_span(kw!("language")) {
            let mut name = self.parse_identifier()?;
            name.span = language.to(name.span);
            let code = if self.eat_reserved(kw!("as")) {
                Some(self.expect_string_literal()?)
            } else {
                None
            };
            return Ok((None, Some(name), code));
        }
        Err(self.unexpected())
    }

    fn parse_parameter_list(
        &mut self,
        items: impl FnOnce(&mut Self) -> Result<Vec<FunctionParameter>>,
    ) -> Result<FunctionParameters> {
        let lparen = self.expect_token(&TokenKind::LParen)?;
        let parameters = items(self)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(FunctionParameters {
            parameters,
            span: lparen.to(rparen),
        })
    }

    fn parse_procedure_parameters(&mut self) -> Result<FunctionParameters> {
        self.parse_parameter_list(|p| {
            p.comma_separated_until(&TokenKind::RParen, Self::parse_procedure_parameter)
        })
    }

    fn parse_procedure_parameter(&mut self) -> Result<FunctionParameter> {
        let start = self.span();
        let mode = if self.eat_reserved(kw!("in")) {
            ProcedureParameterMode::In
        } else if self.eat_unreserved(kw!("out")) {
            ProcedureParameterMode::Out
        } else if self.eat_unreserved(kw!("inout")) {
            ProcedureParameterMode::InOut
        } else {
            ProcedureParameterMode::NotSet
        };
        let name = self.parse_identifier()?;
        if matches!(self.kind(), TokenKind::RParen | TokenKind::Comma) {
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
            mode,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_returns_type(&mut self) -> Result<(Option<Type>, Option<Span>)> {
        if !self.eat_unreserved(kw!("returns")) {
            return Ok((None, None));
        }
        if self.at_reserved(kw!("any")) {
            let templated = self.parse_templated_parameter_type()?;
            return Ok((None, Some(templated.span)));
        }
        Ok((Some(self.parse_type()?), None))
    }

    fn parse_determinism_level(&mut self) -> DeterminismLevel {
        if self.at_reserved(kw!("not")) && self.peek_unreserved(1, kw!("deterministic")) {
            self.bump();
            self.bump();
            return DeterminismLevel::NotDeterministic;
        }
        let levels = [
            (kw!("deterministic"), DeterminismLevel::Deterministic),
            (kw!("immutable"), DeterminismLevel::Immutable),
            (kw!("stable"), DeterminismLevel::Stable),
            (kw!("volatile"), DeterminismLevel::Volatile),
        ];
        for (word, level) in levels {
            if self.eat_unreserved(word) {
                return level;
            }
        }
        DeterminismLevel::Unspecified
    }

    fn parse_language_or_remote_with_connection(
        &mut self,
    ) -> Result<(Option<Identifier>, bool, Option<WithConnectionClause>)> {
        if self.at_unreserved(kw!("language")) {
            let language = self.parse_language()?;
            let (is_remote, connection) = self.parse_remote_with_connection()?;
            return Ok((Some(language), is_remote, connection));
        }
        let (is_remote, connection) = self.parse_remote_with_connection()?;
        if !is_remote && connection.is_none() {
            return Ok((None, false, None));
        }
        let language = self.parse_at_unreserved(kw!("language"), Self::parse_language)?;
        Ok((language, is_remote, connection))
    }

    pub(super) fn parse_remote_with_connection(
        &mut self,
    ) -> Result<(bool, Option<WithConnectionClause>)> {
        let remote = self.eat_unreserved_span(kw!("remote"));
        let connection = self.parse_optional_with_connection_clause()?;
        Ok((remote.is_some(), connection))
    }

    fn parse_unordered_options_body(
        &mut self,
    ) -> Result<(Option<OptionsList>, Option<FunctionBody>)> {
        if self.at_unreserved(kw!("options")) {
            let options = self.parse_optional_options_list()?;
            return Ok((options, self.parse_optional_sql_function_body()?));
        }
        let body = self.parse_optional_sql_function_body()?;
        if body.is_none() {
            return Ok((None, None));
        }
        Ok((self.parse_optional_options_list()?, body))
    }

    fn parse_optional_sql_function_body(&mut self) -> Result<Option<FunctionBody>> {
        if !self.eat_reserved(kw!("as")) {
            return Ok(None);
        }
        if self.at_string_literal() {
            return Ok(Some(FunctionBody::Code(self.parse_string_literal()?)));
        }
        if !self.at_lparen() {
            return Err(self
                .expected_one_of(&[Expectation::Token("("), Expectation::Text("string literal")]));
        }
        let lparen = self.bump();
        if self.at_reserved(kw!("select")) {
            return Err(self.error_unprefixed(
                self.span(),
                "The body of each CREATE FUNCTION statement is an expression, not a query; \
                 to use a query as an expression, the query must be wrapped with additional \
                 parentheses to make it a scalar subquery expression",
            ));
        }
        let expression = self.parse_expr(0)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
        Ok(Some(FunctionBody::Sql(SqlFunctionBody {
            expression,
            span: lparen.to(rparen),
        })))
    }

    fn parse_function_declaration(&mut self) -> Result<FunctionDeclaration> {
        let name = self.parse_path_expression()?;
        let parameters = self.parse_function_parameters()?;
        Ok(FunctionDeclaration {
            span: name.span.to(parameters.span),
            name,
            parameters,
        })
    }

    pub(super) fn parse_function_parameters(&mut self) -> Result<FunctionParameters> {
        self.parse_parameter_list(|p| {
            p.comma_separated_until_naming_closer(
                &TokenKind::RParen,
                Self::parse_function_parameter,
            )
        })
    }

    fn parse_function_parameter(&mut self) -> Result<FunctionParameter> {
        let start = self.span();
        let name = self.parse_if(self.at_parameter_name(), Self::parse_identifier)?;
        let ty = self.parse_type_or_tvf_schema()?;

        let alias = self.parse_optional_alias_with_required_as()?;

        let default_start = self.span();
        let default_value =
            self.parse_at_reserved(kw!("default"), Self::parse_default_expression)?;

        let is_not_aggregate = self.at_reserved(kw!("not"));
        if is_not_aggregate {
            self.bump();
            self.expect_unreserved(kw!("aggregate"))?;
        }

        if let Some(default) = &default_value
            && name.is_none()
        {
            return Err(self.error(
                default_start.to(default.span()),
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

    fn parse_default_expression(&mut self) -> Result<Expr> {
        self.bump();
        if self.at_column_list_spec() {
            return self.parse_column_list_spec();
        }
        self.parse_expr(0)
    }

    fn at_parameter_name(&self) -> bool {
        self.at_identifier() && self.at_type_or_tvf_schema_start(1)
    }

    fn at_type_or_tvf_schema_start(&self, offset: usize) -> bool {
        self.at_type_start(offset) || self.peek_reserved(offset, kw!("any"))
    }

    fn parse_type_or_tvf_schema(&mut self) -> Result<FunctionParameterType> {
        if self.at_reserved(kw!("any")) {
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
        let start = self.bump();
        for (word, kind) in [
            (kw!("proto"), TemplatedTypeKind::AnyProto),
            (kw!("enum"), TemplatedTypeKind::AnyEnum),
            (kw!("struct"), TemplatedTypeKind::AnyStruct),
            (kw!("array"), TemplatedTypeKind::AnyArray),
        ] {
            if self.at_reserved(word) {
                let end = self.bump();
                return Ok(TemplatedParameterType {
                    kind,
                    span: start.to(end),
                });
            }
        }
        let name = self.parse_identifier()?;
        for (word, kind) in [
            ("table", TemplatedTypeKind::AnyTable),
            ("type", TemplatedTypeKind::AnyType),
            ("string", TemplatedTypeKind::AnyString),
        ] {
            if name.name.eq_ignore_ascii_case(word) {
                return Ok(TemplatedParameterType {
                    kind,
                    span: start.to(name.span),
                });
            }
        }
        Err(self.error(name.span, "unexpected ANY template type"))
    }

    fn parse_returns_tvf_schema(&mut self) -> Result<Option<TvfSchema>> {
        let Some(returns) = self.eat_unreserved_span(kw!("returns")) else {
            return Ok(None);
        };
        if self.at_tvf_schema() {
            return Ok(Some(self.parse_tvf_schema()?));
        }
        let ty = self.parse_type()?;
        Err(self.error(returns.to(ty.span), "Expected keyword TABLE"))
    }

    fn at_tvf_schema(&self) -> bool {
        self.at_unreserved(kw!("table")) && self.peek_token(1, &TokenKind::Lt)
    }

    fn parse_tvf_schema(&mut self) -> Result<TvfSchema> {
        let start = self.bump();
        self.expect_token(&TokenKind::Lt)?;
        let columns = self.comma_separated(Self::parse_tvf_schema_column)?;
        let end = self.expect_list_close(ListCloser::Angle)?;
        Ok(TvfSchema {
            columns,
            span: start.to(end),
        })
    }

    fn parse_tvf_schema_column(&mut self) -> Result<TvfSchemaColumn> {
        let name = self.parse_if(self.at_parameter_name(), Self::parse_identifier)?;
        let ty = self.parse_type()?;
        Ok(TvfSchemaColumn {
            span: name.as_ref().map_or(ty.span, |n| n.span).to(ty.span),
            name,
            ty,
        })
    }

    fn parse_tvf_declaration_options(&mut self) -> Result<TvfDeclarationOptions> {
        let mut declared = TvfDeclarationOptions::default();
        let mut duplicate = None;
        loop {
            let (clause, at) = if self.at_unreserved(kw!("language")) {
                let language = self.parse_language()?;
                let at = language.span;
                ("LANGUAGE", declared.language.replace(language).map(|_| at))
            } else if self.at_reserved(kw!("with")) && self.peek_unreserved(1, kw!("connection")) {
                let clause = self.parse_with_connection_clause()?;
                let at = clause.span;
                (
                    "WITH CONNECTION",
                    declared.with_connection.replace(clause).map(|_| at),
                )
            } else if self.eat_unreserved(kw!("options")) {
                let options = self.parse_options_list()?;
                let at = options.span;
                ("OPTIONS", declared.options.replace(options).map(|_| at))
            } else {
                break;
            };
            if let Some(at) = at {
                duplicate.get_or_insert((clause, at));
            }
        }
        if let Some((clause, at)) = duplicate {
            return Err(self.error(at, format!("Duplicate {clause} clause")));
        }
        Ok(declared)
    }

    fn parse_language(&mut self) -> Result<Identifier> {
        self.bump();
        self.parse_identifier()
    }

    fn parse_optional_function_body(&mut self) -> Result<Option<FunctionBody>> {
        if !self.eat_reserved(kw!("as")) {
            return Ok(None);
        }
        if self.at_string_literal() {
            return Ok(Some(FunctionBody::Code(self.parse_string_literal()?)));
        }
        Ok(Some(FunctionBody::Query(Box::new(
            self.parse_query_after_as()?,
        ))))
    }
}
