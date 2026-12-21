use super::Parser;
use crate::ascii::EqIgnoreCase as _;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::{Keyword, kw};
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
            let at_end = self.span();
            return Ok(Script {
                statements: StatementList {
                    items: Vec::new(),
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
            if !self.at(TokenKind::Semicolon) {
                break;
            }
            end = self.bump();
            if self.at_eof() {
                break;
            }
        }
        let span = statements[0].span.to(end);
        Ok(Script {
            statements: StatementList {
                items: statements,
                span,
            },
            span,
        })
    }

    pub(super) fn parse_statement_list(
        &mut self,
        ends: &[Keyword],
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
                if p.at(ends) || (!statements.is_empty() && p.at_block_end()) {
                    break;
                }
                if p.at_eof() {
                    return Err(p.unexpected());
                }
                p.statement_start_unknown_to_lexer =
                    (statements.is_empty() && head == HeadLookback::Unknown).then_some(p.mark());
                let statement = p.parse_script_statement()?;
                statements.push(statement);
                end = p.expect(TokenKind::Semicolon)?;
            }
            let span = match statements.first() {
                Some(first) => first.span.to(end),
                None => empty_at,
            };
            Ok(StatementList {
                items: statements,
                span,
            })
        })
    }

    pub(super) fn parse_script_statement(&mut self) -> Result<Statement> {
        if self.at(kw::BEGIN) {
            self.override_lookback(self.mark());
        }
        if self.at(TokenKind::ScriptLabel) {
            return self.parse_labelled_statement();
        }
        match self.kind().keyword() {
            Some(kw::IF) => self.parse_if_statement(),
            Some(kw::CASE) => self.parse_case_statement(),
            Some(kw::LOOP | kw::WHILE) => self.parse_while_statement(None),
            Some(kw::REPEAT) => self.parse_repeat_statement(None),
            Some(kw::FOR) => self.parse_for_in_statement(None),
            Some(kw::DECLARE) => self.parse_variable_declaration(),
            Some(kw::BREAK | kw::LEAVE) => {
                let start = self.span();
                Ok(BreakStatement {
                    keyword: self.expect_choice(&[
                        (kw::BREAK, BreakKeyword::Break),
                        (kw::LEAVE, BreakKeyword::Leave),
                    ])?,
                    label: self.parse_optional_label()?,
                    span: start.to(self.prev_span()),
                }
                .into())
            }
            Some(kw::CONTINUE | kw::ITERATE) => {
                let start = self.span();
                Ok(ContinueStatement {
                    keyword: self.expect_choice(&[
                        (kw::CONTINUE, ContinueKeyword::Continue),
                        (kw::ITERATE, ContinueKeyword::Iterate),
                    ])?,
                    label: self.parse_optional_label()?,
                    span: start.to(self.prev_span()),
                }
                .into())
            }
            Some(kw::RETURN) => Ok(ReturnStatement { span: self.bump() }.into()),
            Some(kw::RAISE) => self.parse_raise_statement(),
            Some(kw::BEGIN) if self.begin_opens_block() => {
                let start = self.bump();
                self.parse_begin_end_block(start, None, HeadLookback::Known)
            }
            _ => self.parse_statement(),
        }
    }

    /// Whether GoogleSQL's lexer knows that a statement starts at token `at`, which decides,
    /// for example, whether `TABLE` there can open a query.
    pub(super) fn valid_previous_token_to_sql_statement(&self, at: usize) -> bool {
        self.statement_start_unknown_to_lexer != Some(at)
    }

    fn parse_labelled_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        let label = Label {
            span: start,
            name: self.identifier_from(start),
        };
        self.expect(TokenKind::Colon)?;
        if self.at(kw::BEGIN) {
            self.override_lookback(self.mark());
        }

        let mut statement = if self.at([kw::LOOP, kw::WHILE]) {
            self.parse_while_statement(Some(label))?
        } else if self.at(kw::REPEAT) {
            self.parse_repeat_statement(Some(label))?
        } else if self.at(kw::FOR) {
            self.parse_for_in_statement(Some(label))?
        } else {
            self.expect(kw::BEGIN)?;
            self.parse_begin_end_block(start, Some(label), HeadLookback::Known)?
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
        let names = self.parse_identifier_list()?;

        let ty = self.parse_if(!self.at(kw::DEFAULT), Self::parse_type)?;
        let default = self.parse_after(kw::DEFAULT, |p| {
            if ty.is_some() {
                p.parse_default_expression()
            } else {
                p.parse_expr(0)
            }
        })?;
        Ok(VariableDeclaration {
            names,
            ty,
            default,
            span: start.to(self.prev_span()),
        }
        .into())
    }

    fn parse_optional_label(&mut self) -> Result<Option<Label>> {
        let name = self.parse_if(self.at_identifier(), Self::parse_identifier)?;
        Ok(name.map(|name| Label {
            span: name.span,
            name,
        }))
    }

    fn parse_raise_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        Ok(RaiseStatement {
            message: self.parse_after(kw::USING, |p| {
                p.expect(kw::MESSAGE)?;
                p.expect(TokenKind::Eq)?;
                p.parse_expr(0)
            })?,
            span: start.to(self.prev_span()),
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
