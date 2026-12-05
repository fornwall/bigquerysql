use super::Parser;
use crate::ast::*;
use crate::ast::{BreakKeyword, ContinueKeyword};
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeadLookback {
    Installed,
    Absent,
}

impl Parser<'_> {
    pub(super) fn parse_script(&mut self) -> Result<Script> {
        if self.at_eof() && self.nothing_consumed() {
            let at_end = self.end_of_input_span();
            return Ok(Script {
                statements: StatementList {
                    statements: Vec::new(),
                    span: at_end,
                },
                span: at_end,
            });
        }

        let mut statements = Vec::new();
        let mut end;
        loop {
            self.unlookbacked_stmt_head = None;
            let statement = self.parse_script_statement()?;
            end = statement.span;
            statements.push(statement);
            if !self.at_token(&TokenKind::Semicolon) {
                break;
            }
            end = self.bump();
            if self.at_eof() {
                break;
            }
        }
        let span = statements[0].span.to(end);
        Ok(Script {
            statements: StatementList { statements, span },
            span,
        })
    }

    pub(super) fn parse_statement_list(
        &mut self,
        ends: &[KeywordId],
        head: HeadLookback,
    ) -> Result<StatementList> {
        self.recurse(|p| {
            if head == HeadLookback::Installed {
                p.override_script_label_lookback();
            }
            let empty_at = p.empty_span_after_prev();
            let mut statements = Vec::new();
            let mut end = empty_at;
            loop {
                if ends.iter().any(|&kw| p.at_word(kw)) {
                    break;
                }
                if !statements.is_empty() && p.at_block_end() {
                    break;
                }
                if p.at_eof() {
                    return Err(p.unexpected());
                }
                p.unlookbacked_stmt_head =
                    (statements.is_empty() && head == HeadLookback::Absent).then_some(p.mark());
                let statement = p.parse_script_statement()?;
                statements.push(statement);
                end = p.expect_token(&TokenKind::Semicolon)?;
            }
            let span = match statements.first() {
                Some(first) => first.span.to(end),
                None => empty_at,
            };
            Ok(StatementList { statements, span })
        })
    }

    pub(super) fn parse_script_statement(&mut self) -> Result<Statement> {
        if self.at_word(kw!("begin")) {
            self.override_lookback_at_cursor();
        }
        let label_span = self.span();
        if let Some(name) = self.take_script_label() {
            return self.parse_labelled_statement(name, label_span);
        }
        if self.at_word(kw!("if")) {
            return self.parse_if_statement();
        }
        if self.at_word(kw!("case")) {
            return self.parse_case_statement();
        }
        if self.at_word(kw!("loop")) || self.at_word(kw!("while")) {
            return self.parse_while_statement(None);
        }
        if self.at_word(kw!("repeat")) {
            return self.parse_repeat_statement(None);
        }
        if self.at_word(kw!("for")) {
            return self.parse_for_in_statement(None);
        }
        if self.at_word(kw!("declare")) {
            return self.parse_variable_declaration();
        }
        if self.at_word(kw!("break")) || self.at_word(kw!("leave")) {
            let keyword = if self.at_word(kw!("break")) {
                BreakKeyword::Break
            } else {
                BreakKeyword::Leave
            };
            return self.parse_break_or_continue(|label, span| {
                StatementKind::Break(Box::new(BreakStatement {
                    keyword,
                    label,
                    span,
                }))
            });
        }
        if self.at_word(kw!("continue")) || self.at_word(kw!("iterate")) {
            let keyword = if self.at_word(kw!("continue")) {
                ContinueKeyword::Continue
            } else {
                ContinueKeyword::Iterate
            };
            return self.parse_break_or_continue(|label, span| {
                StatementKind::Continue(Box::new(ContinueStatement {
                    keyword,
                    label,
                    span,
                }))
            });
        }
        if self.at_word(kw!("return")) {
            return self.parse_return_statement();
        }
        if self.at_word(kw!("raise")) {
            return self.parse_raise_statement();
        }
        if self.at_word(kw!("begin")) && self.begin_opens_block() {
            let start = self.bump();
            return self.parse_begin_end_block(start, None, HeadLookback::Installed);
        }
        self.parse_statement()
    }

    pub(super) fn valid_previous_token_to_sql_statement(&self, at: usize) -> bool {
        self.unlookbacked_stmt_head != Some(at)
    }

    fn parse_labelled_statement(&mut self, name: String, start: Span) -> Result<Statement> {
        let label = Label {
            span: start,
            name: Identifier { name, span: start },
        };
        self.expect_token(&TokenKind::Colon)?;
        if self.at_word(kw!("begin")) {
            self.override_lookback_at_cursor();
        }

        let mut statement = if self.at_word(kw!("loop")) || self.at_word(kw!("while")) {
            self.parse_while_statement(Some(label))?
        } else if self.at_word(kw!("repeat")) {
            self.parse_repeat_statement(Some(label))?
        } else if self.at_word(kw!("for")) {
            self.parse_for_in_statement(Some(label))?
        } else {
            self.parse_labelled_begin_end_block(label)?
        };
        let label = match &statement.kind {
            StatementKind::BeginEndBlock(block) => block.label.as_ref(),
            StatementKind::While(loop_) => loop_.label.as_ref(),
            StatementKind::Repeat(loop_) => loop_.label.as_ref(),
            StatementKind::ForIn(loop_) => loop_.label.as_ref(),
            _ => unreachable!("only a labellable statement was parsed"),
        };
        let label = label.expect("a labelled statement retains its label");

        let closing = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        let end = match closing {
            Some(closing) if !closing.name.eq_ignore_ascii_case(&label.name.name) => {
                return Err(self.error_unprefixed(
                    closing.span,
                    format!(
                        "Mismatched end label; expected {}, got {}",
                        label.name.name, closing.name,
                    ),
                ));
            }
            Some(closing) => closing.span,
            None => statement.span,
        };
        statement.span = start.to(end);
        self.set_statement_span(&mut statement);
        Ok(statement)
    }

    fn parse_variable_declaration(&mut self) -> Result<Statement> {
        let start = self.bump();
        let first = self.parse_identifier()?;
        let names = self.continue_identifier_list(first)?;

        let ty = if self.at_reserved(kw!("default")) {
            None
        } else {
            Some(self.parse_type()?)
        };
        let default = if self.eat_reserved(kw!("default")) {
            Some(if ty.is_some() && self.at_column_list_spec() {
                self.parse_column_list_spec()?
            } else {
                self.parse_expr(0)?
            })
        } else {
            None
        };

        let end = match (&default, &ty) {
            (Some(expr), _) => expr.span(),
            (None, Some(ty)) => ty.span,
            (None, None) => unreachable!("one of the two arms always parsed something"),
        };
        let span = start.to(end);
        Ok(VariableDeclaration {
            names,
            ty,
            default,
            span,
        }
        .into())
    }

    fn parse_break_or_continue(
        &mut self,
        build: impl FnOnce(Option<Label>, Span) -> StatementKind,
    ) -> Result<Statement> {
        let start = self.bump();
        let label = self.parse_optional_label()?;
        let span = start.to_end_of(&label);
        Ok(Statement {
            kind: build(label, span),
            span,
        })
    }

    fn parse_optional_label(&mut self) -> Result<Option<Label>> {
        if !self.at_identifier() {
            return Ok(None);
        }
        let name = self.parse_identifier()?;
        Ok(Some(Label {
            span: name.span,
            name,
        }))
    }

    fn parse_return_statement(&mut self) -> Result<Statement> {
        let span = self.bump();
        Ok(ReturnStatement { span }.into())
    }

    fn parse_raise_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        if !self.eat_reserved(kw!("using")) {
            return Ok(RaiseStatement {
                message: None,
                span: start,
            }
            .into());
        }
        self.expect_word(kw!("message"))?;
        self.expect_token(&TokenKind::Eq)?;
        let message = self.parse_expr(0)?;
        let span = start.to(message.span());
        Ok(RaiseStatement {
            message: Some(message),
            span,
        }
        .into())
    }

    fn set_statement_span(&self, statement: &mut Statement) {
        match &mut statement.kind {
            StatementKind::BeginEndBlock(s) => s.span = statement.span,
            StatementKind::While(s) => s.span = statement.span,
            StatementKind::Repeat(s) => s.span = statement.span,
            StatementKind::ForIn(s) => s.span = statement.span,
            _ => unreachable!("only a labellable statement is relabelled"),
        }
    }
}

impl Parser<'_> {
    pub(super) fn parse_assert_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let expr = self.parse_expr(0)?;
        let mut end = expr.span();

        let description = if self.eat_reserved(kw!("as")) {
            let description = self.expect_string_literal()?;
            end = description.span();
            Some(description)
        } else {
            None
        };

        let span = start.to(end);
        Ok(AssertStatement {
            expr,
            description,
            span,
        }
        .into())
    }

    pub(super) fn parse_call_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let name = self.parse_path_expression()?;

        if !self.eat_token(&TokenKind::LParen) {
            return Err(self.expected_dot_or(Expectation::Token("(")));
        }
        let args =
            self.comma_separated_until_naming_closer(&TokenKind::RParen, Self::parse_tvf_argument)?;
        let end = self.expect_token(&TokenKind::RParen)?;

        let span = start.to(end);
        Ok(CallStatement { name, args, span }.into())
    }

    pub(super) fn parse_execute_immediate_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect_unreserved(kw!("immediate"))?;
        let sql = self.parse_expr(0)?;
        let mut end = sql.span();

        let into_clause = if let Some(into_start) = self.eat_reserved_span(kw!("into")) {
            let first = self.parse_identifier()?;
            let identifiers = self.continue_identifier_list(first)?;
            let span = into_start.to(identifiers.span);
            end = span;
            Some(ExecuteIntoClause { identifiers, span })
        } else {
            None
        };

        let using_clause = if self.eat_reserved(kw!("using")) {
            let args = self.comma_separated(Self::parse_execute_using_argument)?;
            let span = super::list::list_span(&args, |a| a.span);
            end = span;
            Some(ExecuteUsingClause { args, span })
        } else {
            None
        };

        let span = start.to(end);
        Ok(ExecuteImmediateStatement {
            sql,
            into_clause,
            using_clause,
            span,
        }
        .into())
    }

    fn parse_execute_using_argument(&mut self) -> Result<ExecuteUsingArgument> {
        let expr = self.parse_expr(0)?;
        let alias = if self.eat_reserved(kw!("as")) {
            let name = self.parse_identifier()?;
            Some(Alias {
                span: name.span,
                name,
            })
        } else {
            None
        };
        let span = expr.span().to_end_of(&alias);
        Ok(ExecuteUsingArgument { expr, alias, span })
    }
}
