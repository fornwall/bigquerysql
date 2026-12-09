use super::Parser;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;

/// Whether GoogleSQL's lexer knows where the first statement of a statement list starts:
/// it does not at the start of a procedure's `BEGIN` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeadLookback {
    Known,
    Unknown,
}

impl Parser<'_> {
    pub(super) fn parse_script(&mut self) -> Result<Script> {
        if self.at_eof() && self.at_first_token() {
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
            self.statement_start_unknown_to_lexer = None;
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
            if head == HeadLookback::Known {
                p.override_script_label_lookback();
            }
            let empty_at = p.empty_span_after_prev();
            let mut statements = Vec::new();
            let mut end = empty_at;
            loop {
                if ends.iter().any(|&kw| p.at_keyword(kw)) {
                    break;
                }
                if !statements.is_empty() && p.at_block_end() {
                    break;
                }
                if p.at_eof() {
                    return Err(p.unexpected());
                }
                p.statement_start_unknown_to_lexer =
                    (statements.is_empty() && head == HeadLookback::Unknown).then_some(p.mark());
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
        if self.at_keyword(kw!("begin")) {
            self.override_lookback_at_cursor();
        }
        let label_span = self.span();
        if let Some(name) = self.take_script_label() {
            return self.parse_labelled_statement(name, label_span);
        }
        if self.at_keyword(kw!("if")) {
            return self.parse_if_statement();
        }
        if self.at_keyword(kw!("case")) {
            return self.parse_case_statement();
        }
        if self.at_keyword(kw!("loop")) || self.at_keyword(kw!("while")) {
            return self.parse_while_statement(None);
        }
        if self.at_keyword(kw!("repeat")) {
            return self.parse_repeat_statement(None);
        }
        if self.at_keyword(kw!("for")) {
            return self.parse_for_in_statement(None);
        }
        if self.at_keyword(kw!("declare")) {
            return self.parse_variable_declaration();
        }
        if self.at_keyword(kw!("break")) || self.at_keyword(kw!("leave")) {
            let keyword = if self.at_keyword(kw!("break")) {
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
        if self.at_keyword(kw!("continue")) || self.at_keyword(kw!("iterate")) {
            let keyword = if self.at_keyword(kw!("continue")) {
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
        if self.at_keyword(kw!("return")) {
            return self.parse_return_statement();
        }
        if self.at_keyword(kw!("raise")) {
            return self.parse_raise_statement();
        }
        if self.at_keyword(kw!("begin")) && self.begin_opens_block() {
            let start = self.bump();
            return self.parse_begin_end_block(start, None, HeadLookback::Known);
        }
        self.parse_statement()
    }

    /// Whether GoogleSQL's lexer knows that a statement starts at token `at`, which decides,
    /// for example, whether `TABLE` there can open a query.
    pub(super) fn valid_previous_token_to_sql_statement(&self, at: usize) -> bool {
        self.statement_start_unknown_to_lexer != Some(at)
    }

    fn parse_labelled_statement(&mut self, name: String, start: Span) -> Result<Statement> {
        let label = Label {
            span: start,
            name: Identifier { name, span: start },
        };
        self.expect_token(&TokenKind::Colon)?;
        if self.at_keyword(kw!("begin")) {
            self.override_lookback_at_cursor();
        }

        let mut statement = if self.at_keyword(kw!("loop")) || self.at_keyword(kw!("while")) {
            self.parse_while_statement(Some(label))?
        } else if self.at_keyword(kw!("repeat")) {
            self.parse_repeat_statement(Some(label))?
        } else if self.at_keyword(kw!("for")) {
            self.parse_for_in_statement(Some(label))?
        } else {
            self.parse_labelled_begin_end_block(label)?
        };
        let (label, inner_span) = labelled_parts(&mut statement.kind);
        let label = label.expect("a labelled statement retains its label");

        let closing = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        let end = match closing {
            Some(closing) if !closing.name.eq_ignore_case(&label.name.name) => {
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
        *inner_span = statement.span;
        Ok(statement)
    }

    fn parse_variable_declaration(&mut self) -> Result<Statement> {
        let start = self.bump();
        let first = self.parse_identifier()?;
        let names = self.continue_identifier_list(first)?;

        let ty = if self.at_keyword(kw!("default")) {
            None
        } else {
            Some(self.parse_type()?)
        };
        let default = if self.eat_keyword(kw!("default")) {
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
        let name = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        Ok(name.map(|name| Label {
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
        if !self.eat_keyword(kw!("using")) {
            return Ok(RaiseStatement {
                message: None,
                span: start,
            }
            .into());
        }
        self.expect_keyword(kw!("message"))?;
        self.expect_token(&TokenKind::Eq)?;
        let message = self.parse_expr(0)?;
        let span = start.to(message.span());
        Ok(RaiseStatement {
            message: Some(message),
            span,
        }
        .into())
    }
}

fn labelled_parts(kind: &mut StatementKind) -> (Option<&Label>, &mut Span) {
    match kind {
        StatementKind::BeginEndBlock(s) => (s.label.as_ref(), &mut s.span),
        StatementKind::While(s) => (s.label.as_ref(), &mut s.span),
        StatementKind::Repeat(s) => (s.label.as_ref(), &mut s.span),
        StatementKind::ForIn(s) => (s.label.as_ref(), &mut s.span),
        _ => unreachable!("only a labellable statement was parsed"),
    }
}
