use super::Parser;
use super::create::CreateHead;
use crate::ascii::AsciiCase as _;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::script::HeadLookback;

const TEMPLATED_RETURNS: &str = "Templated types are not allowed in the RETURNS clause";

impl Parser<'_> {
    pub(super) fn parse_create_table_function(&mut self, head: CreateHead) -> Statement {
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_path_expression();
        let after_name = self.empty_span_after_prev();
        let parameters = (self.at(TokenKind::LParen)).then(|| self.parse_function_parameters());
        let (mut returns, mut scalar_returns) = (None, None);
        if let Some(start) = self.eat_span(kw::RETURNS) {
            match self.parse_type_or_tvf_schema() {
                FunctionParameterType::Table(schema) => returns = Some(schema),
                FunctionParameterType::Simple(ty) => scalar_returns = Some(start.to(ty.span)),
                FunctionParameterType::Templated(ty) => self.fail(ty.span, TEMPLATED_RETURNS),
            }
        }
        let sql_security = self.parse_security_clause(kw::SQL);

        // These clauses come in any order.
        let (mut language, mut with_connection, mut options) = (None, None, None);
        let mut duplicate = None;
        loop {
            let repeated = if self.at(kw::LANGUAGE) {
                let parsed = self.parse_language();
                let at = parsed.span;
                language.replace(parsed).map(|_| ("LANGUAGE", at))
            } else if self.at_pair(kw::WITH, kw::CONNECTION) {
                let parsed = self.parse_with_connection_clause();
                let at = parsed.span;
                with_connection
                    .replace(parsed)
                    .map(|_| ("WITH CONNECTION", at))
            } else if self.eat(kw::OPTIONS) {
                let parsed = self.parse_options_list();
                let at = parsed.span;
                options.replace(parsed).map(|_| ("OPTIONS", at))
            } else {
                break;
            };
            duplicate = duplicate.or(repeated);
        }
        if let Some((clause, at)) = duplicate {
            self.fail(at, format!("Duplicate {clause} clause"));
        }
        let body = self.eat(kw::AS).then(|| {
            if self.at(TokenKind::StringLiteral) {
                return FunctionBody::Code(self.parse_string_literal());
            }
            FunctionBody::Query(Box::new(self.parse_query_after_as()))
        });
        let Some(parameters) = parameters else {
            self.fail(after_name, "Expected (");
            return self.no_statement();
        };
        if let Some(span) = scalar_returns {
            self.fail(span, "Expected keyword TABLE");
        }
        CreateTableFunctionStatement {
            declaration: FunctionDeclaration {
                span: name.span.to(parameters.span),
                name,
                parameters,
            },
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
        .into()
    }

    pub(super) fn parse_create_function(
        &mut self,
        head: CreateHead,
        is_aggregate: bool,
    ) -> Statement {
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_path_expression();
        self.require_or(TokenKind::LParen, &["."]);
        let declaration = self.parse_function_declaration(name);
        let mut returns = None;
        let mut templated_returns = None;
        if self.eat(kw::RETURNS) {
            if self.at(kw::ANY) {
                templated_returns = Some(self.parse_templated_parameter_type().span);
            } else {
                returns = Some(self.parse_type());
            }
        }
        let sql_security = self.parse_security_clause(kw::SQL);
        let determinism = if self.eat_all(&[kw::NOT, kw::DETERMINISTIC]) {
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
        let mut language = self.at(kw::LANGUAGE).then(|| self.parse_language());
        let is_remote = self.eat(kw::REMOTE);
        let connection = self.parse_optional_with_connection_clause();
        if language.is_none() && (is_remote || connection.is_some()) {
            language = self.at(kw::LANGUAGE).then(|| self.parse_language());
        }
        // `OPTIONS` comes before or after the body.
        let mut options = self.parse_optional_options_list();
        let body = self.eat(kw::AS).then(|| self.parse_scalar_function_body());
        if options.is_none() && body.is_some() {
            options = self.parse_optional_options_list();
        }
        if let Some(span) = templated_returns {
            self.fail(span, TEMPLATED_RETURNS);
        }
        CreateFunctionStatement {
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
        .into()
    }

    pub(super) fn parse_create_procedure(&mut self, head: CreateHead) -> Statement {
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_path_expression();
        self.require_or(TokenKind::LParen, &["."]);
        let (parameters, span) = self.parenthesized(|p| {
            p.comma_separated_until(TokenKind::RParen, Self::parse_procedure_parameter)
        });
        let parameters = FunctionParameters { parameters, span };
        let external_security = self.parse_security_clause(kw::EXTERNAL);
        let connection = self.parse_optional_with_connection_clause();
        let options = self.parse_optional_options_list();

        let (mut body, mut language, mut code) = (None, None, None);
        if let Some(begin) = self.eat_span(kw::BEGIN) {
            let parameters_before = self.parameters.len();
            let block = self.parse_begin_end_block(begin, None, HeadLookback::Unknown);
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
            let mut name = self.parse_identifier();
            name.span = start.to(name.span);
            language = Some(name);
            code = self.eat(kw::AS).then(|| self.expect_string_literal());
        } else {
            let clauses = [
                (external_security != SqlSecurity::Unspecified, "EXTERNAL"),
                (connection.is_some(), "WITH"),
                (options.is_some(), "OPTIONS"),
            ];
            self.fail_after_clauses(&clauses, &["BEGIN", "LANGUAGE"]);
        }
        CreateProcedureStatement {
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
        .into()
    }

    fn parse_procedure_parameter(&mut self) -> FunctionParameter {
        let start = self.span();
        let mode = self.eat_choice(&[
            (kw::IN, ProcedureParameterMode::In),
            (kw::OUT, ProcedureParameterMode::Out),
            (kw::INOUT, ProcedureParameterMode::InOut),
        ]);
        let name = self.parse_identifier();
        if self.at([TokenKind::RParen, TokenKind::Comma]) {
            self.fail(
                self.span(),
                "Unexpected end of parameter. Parameters should be in the format \
                 [<parameter mode>] <parameter name> <type>. If IN/OUT/INOUT is intended \
                 to be the name of a parameter, it must be escaped with backticks",
            );
        }
        let ty = self.parse_type_or_tvf_schema();
        FunctionParameter {
            name: Some(name),
            ty,
            alias: None,
            default_value: None,
            is_not_aggregate: false,
            mode: mode.unwrap_or(ProcedureParameterMode::NotSet),
            span: start.to(self.prev_span()),
        }
    }

    /// Parses the body of a scalar or aggregate function, after `AS`.
    fn parse_scalar_function_body(&mut self) -> FunctionBody {
        if self.at(TokenKind::StringLiteral) {
            return FunctionBody::Code(self.parse_string_literal());
        }
        let lparen = self.expect_or(TokenKind::LParen, &["string literal"]);
        if self.at(kw::SELECT) {
            self.fail_unprefixed(
                self.span(),
                "The body of each CREATE FUNCTION statement is an expression, not a query; \
                 to use a query as an expression, the query must be wrapped with additional \
                 parentheses to make it a scalar subquery expression",
            );
        }
        let expression = self.parse_expr(0);
        let rparen = self.expect(TokenKind::RParen);
        FunctionBody::Sql(SqlFunctionBody {
            expression,
            span: lparen.to(rparen),
        })
    }

    fn parse_function_declaration(&mut self, name: PathExpression) -> FunctionDeclaration {
        let parameters = self.parse_function_parameters();
        FunctionDeclaration {
            span: name.span.to(parameters.span),
            name,
            parameters,
        }
    }

    pub(super) fn parse_function_parameters(&mut self) -> FunctionParameters {
        let (parameters, span) = self.parenthesized(|p| {
            p.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_function_parameter)
        });
        FunctionParameters { parameters, span }
    }

    fn parse_function_parameter(&mut self) -> FunctionParameter {
        let start = self.span();
        let name = self.at_parameter_name().then(|| self.parse_identifier());
        let ty = self.parse_type_or_tvf_schema();

        let alias = self.parse_optional_alias_with_required_as();

        let default_start = self.span();
        let default_value = self
            .eat(kw::DEFAULT)
            .then(|| self.parse_default_expression());
        let default_span = default_start.to(self.prev_span());
        let is_not_aggregate = self.eat(kw::NOT);
        if is_not_aggregate {
            self.expect(kw::AGGREGATE);
        }
        if default_value.is_some() && name.is_none() {
            self.fail(
                default_span,
                "Default expression is only allowed for named parameters",
            );
        }

        FunctionParameter {
            name,
            ty,
            alias,
            default_value,
            is_not_aggregate,
            mode: ProcedureParameterMode::NotSet,
            span: start.to(self.prev_span()),
        }
    }

    /// Parses what follows `DEFAULT` in a parameter or typed variable declaration.
    pub(super) fn parse_default_expression(&mut self) -> Expr {
        if self.at_column_list_spec() {
            return self.parse_column_list_spec();
        }
        self.parse_expr(0)
    }

    fn at_parameter_name(&self) -> bool {
        self.at_name_and_type() || self.at_identifier() && self.at_nth(1, kw::ANY)
    }

    fn parse_type_or_tvf_schema(&mut self) -> FunctionParameterType {
        if self.at(kw::ANY) {
            return FunctionParameterType::Templated(self.parse_templated_parameter_type());
        }
        if self.at_tvf_schema() {
            return FunctionParameterType::Table(self.parse_tvf_schema());
        }
        FunctionParameterType::Simple(self.parse_type())
    }

    fn parse_templated_parameter_type(&mut self) -> TemplatedParameterType {
        let start = self.expect(kw::ANY);
        let kind = self.eat_choice(&[
            (kw::PROTO, TemplatedTypeKind::AnyProto),
            (kw::ENUM, TemplatedTypeKind::AnyEnum),
            (kw::STRUCT, TemplatedTypeKind::AnyStruct),
            (kw::ARRAY, TemplatedTypeKind::AnyArray),
        ]);
        let kind = match kind {
            Some(kind) => kind,
            None => {
                let Identifier { name, span } = self.parse_identifier();
                let kinds = [
                    ("table", TemplatedTypeKind::AnyTable),
                    ("type", TemplatedTypeKind::AnyType),
                    ("string", TemplatedTypeKind::AnyString),
                ];
                let named = kinds.iter().find(|(word, _)| name.eq_ignore_case(word));
                if named.is_none() {
                    self.fail(span, "unexpected ANY template type");
                }
                named.map_or(TemplatedTypeKind::AnyType, |&(_, kind)| kind)
            }
        };
        TemplatedParameterType {
            kind,
            span: start.to(self.prev_span()),
        }
    }

    fn at_tvf_schema(&self) -> bool {
        self.at_pair(kw::TABLE, TokenKind::Lt)
    }

    fn parse_tvf_schema(&mut self) -> TvfSchema {
        let start = self.bump();
        self.expect(TokenKind::Lt);
        let columns = self.comma_separated(Self::parse_tvf_schema_column);
        if !self.at_template_close() {
            self.fail_expected(&[",", ">"]);
        }
        let end = self.expect_template_close();
        TvfSchema {
            columns,
            span: start.to(end),
        }
    }

    fn parse_tvf_schema_column(&mut self) -> TvfSchemaColumn {
        let start = self.span();
        TvfSchemaColumn {
            name: self.at_name_and_type().then(|| self.parse_identifier()),
            ty: self.parse_type(),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_language(&mut self) -> Identifier {
        self.bump();
        self.parse_identifier()
    }
}
