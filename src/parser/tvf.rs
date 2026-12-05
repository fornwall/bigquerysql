use super::Parser;
use super::table_op::{OperandTail, WithOffsetSupport};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::list::ListCloser;

#[derive(Clone, Copy)]
enum TvfTail {
    TablePrimary,
    AliasOnly,
    Bare,
}

impl Parser<'_> {
    pub(super) fn parse_tvf(&mut self, name: PathExpression) -> Result<Tvf> {
        self.recurse(|p| p.parse_tvf_at(name, TvfTail::TablePrimary))
    }

    pub(super) fn parse_graph_call_tvf(&mut self) -> Result<Tvf> {
        self.parse_required_tvf(TvfTail::Bare)
    }

    pub(super) fn parse_pipe_call_tvf(&mut self) -> Result<Tvf> {
        self.parse_required_tvf(TvfTail::AliasOnly)
    }

    pub(super) fn parse_table_primary_tvf(&mut self) -> Result<Tvf> {
        self.parse_required_tvf(TvfTail::TablePrimary)
    }

    fn parse_required_tvf(&mut self, tail_kind: TvfTail) -> Result<Tvf> {
        let (name, named_by_path) = if let Some(kw) = self.eat_reserved_span(kw!("if")) {
            (self.path_from(kw), false)
        } else {
            let first = self.parse_identifier()?;
            (self.continue_path_expression(first)?, true)
        };
        if !self.at_lparen() {
            return Err(if named_by_path {
                self.expected_dot_or(Expectation::Token("("))
            } else {
                self.expected_one_of(&[Expectation::Token("(")])
            });
        }
        self.recurse(|p| p.parse_tvf_at(name, tail_kind))
    }

    fn parse_tvf_at(&mut self, name: PathExpression, tail_kind: TvfTail) -> Result<Tvf> {
        self.expect_token(&TokenKind::LParen)?;
        let args =
            self.comma_separated_until_naming_closer(&TokenKind::RParen, Self::parse_tvf_argument)?;
        let span = name.span.to(self.expect_token(&TokenKind::RParen)?);
        self.parse_tvf_tail(name, args, span, tail_kind)
    }

    fn parse_tvf_tail(
        &mut self,
        name: PathExpression,
        args: Vec<TvfArgument>,
        span: Span,
        tail_kind: TvfTail,
    ) -> Result<Tvf> {
        let hint = self.parse_optional_hint()?.map(Box::new);

        let tail = match tail_kind {
            TvfTail::TablePrimary => {
                self.parse_operand_alias_and_pivot(WithOffsetSupport::Forbidden)?
            }
            TvfTail::AliasOnly => {
                let alias = self.parse_optional_alias()?;
                let end = alias.as_ref().map(|a| a.span);
                OperandTail {
                    alias,
                    with_offset: None,
                    pivot: None,
                    end,
                }
            }
            TvfTail::Bare => OperandTail {
                alias: None,
                with_offset: None,
                pivot: None,
                end: None,
            },
        };

        Ok(Tvf {
            name,
            args,
            span: span.to_end_of(&hint).to_opt(tail.end),
            hint,
            alias: tail.alias,
            pivot: tail.pivot,
            postfix: Vec::new(),
            is_lateral: false,
        })
    }

    pub(super) fn parse_tvf_argument(&mut self) -> Result<TvfArgument> {
        let value = self.parse_tvf_argument_value()?;
        Ok(TvfArgument {
            span: value.span(),
            value,
        })
    }

    fn parse_tvf_argument_value(&mut self) -> Result<TvfArgumentValue> {
        for (kw, name) in [(kw!("select"), "SELECT"), (kw!("with"), "WITH")] {
            if self.at_reserved(kw) {
                return Err(self.error(
                    self.span(),
                    format!(
                        "Each subquery argument for table-valued function calls must be \
                         enclosed in parentheses. To fix this, replace {name}... with \
                         ({name}...)"
                    ),
                ));
            }
        }
        if self.at_lparen() {
            self.reject_parenthesized_tvf_argument()?;
        }
        if self.at_unreserved(kw!("descriptor")) && self.peek_token(1, &TokenKind::LParen) {
            return Ok(TvfArgumentValue::Descriptor(self.parse_descriptor()?));
        }
        if self.at_keyword_path(kw!("table")) {
            return Ok(TvfArgumentValue::Table(self.parse_table_clause()?));
        }
        if self.at_keyword_path_arg(kw!("model")) {
            let start = self.bump();
            let path = self.parse_path_expression()?;
            return Ok(TvfArgumentValue::Model(ModelClause {
                span: start.to(path.span),
                path,
            }));
        }
        if self.at_keyword_path(kw!("graph")) {
            let start = self.bump();
            let path = self.parse_path_expression()?;
            return Ok(TvfArgumentValue::Graph(GraphClause {
                span: start.to(path.span),
                path,
            }));
        }
        if self.connection_clause_at(0) {
            let clause = self.parse_connection_clause_with_properties()?;
            return Ok(TvfArgumentValue::Connection(clause));
        }
        self.parse_tvf_expression_argument()
    }

    fn parse_tvf_expression_argument(&mut self) -> Result<TvfArgumentValue> {
        if self.at_column_list_spec() {
            return Ok(TvfArgumentValue::Expr(self.parse_column_list_spec()?));
        }
        if self.at_input_table_argument() {
            return Ok(TvfArgumentValue::Expr(self.parse_input_table_argument()));
        }
        if self.at_named_argument()
            && self.peek_unreserved(2, kw!("table"))
            && self.peek_identifier(3)
        {
            return Ok(TvfArgumentValue::Expr(self.parse_named_table_argument()?));
        }
        if self.at_named_argument() {
            return Ok(TvfArgumentValue::Expr(self.parse_named_argument()?));
        }
        Ok(TvfArgumentValue::Expr(self.parse_expr(0)?))
    }

    fn parse_named_table_argument(&mut self) -> Result<Expr> {
        let name = self.parse_identifier()?;
        self.expect_token(&TokenKind::FatArrow)?;
        let table = self.parse_table_clause()?;
        let span = table.span;
        let value = Expr::ExpressionSubquery {
            modifier: SubqueryModifier::Scalar,
            hint: None,
            query: Box::new(Query::bare(QueryBody::Table(table), span)),
            span,
        };
        Ok(Expr::NamedArgument {
            span: name.span.to(span),
            name,
            value: Box::new(value),
        })
    }

    pub(in crate::parser) fn at_input_table_argument(&self) -> bool {
        self.at_unreserved(kw!("input")) && self.peek_unreserved(1, kw!("table"))
    }

    pub(in crate::parser) fn parse_input_table_argument(&mut self) -> Expr {
        let start = self.bump();
        let end = self.bump();
        Expr::InputTableArgument {
            span: start.to(end),
        }
    }

    fn reject_parenthesized_tvf_argument(&mut self) -> Result<()> {
        enum Wrapped {
            Model,
            Connection,
            Named,
        }
        let wrapped = if self.peek_unreserved(1, kw!("model")) && self.peek_identifier(2) {
            Wrapped::Model
        } else if self.connection_clause_at(1) {
            Wrapped::Connection
        } else if self.peek_identifier(1) && self.peek_token(2, &TokenKind::FatArrow) {
            Wrapped::Named
        } else {
            return Ok(());
        };

        let open = self.bump();
        match wrapped {
            Wrapped::Model => {
                self.bump();
                self.parse_path_expression()?;
            }
            Wrapped::Connection => {
                self.parse_connection_clause_with_properties()?;
            }
            Wrapped::Named => {
                self.parse_named_argument()?;
            }
        }
        self.expect_token(&TokenKind::RParen)?;
        let (what, form) = match wrapped {
            Wrapped::Model => ("Model", "MODEL path"),
            Wrapped::Connection => ("Connection", "CONNECTION path"),
            Wrapped::Named => ("Named", "name => value"),
        };
        Err(self.error(
            open,
            format!(
                "{what} arguments for table-valued function calls written as \"{form}\" must not \
                 be enclosed in parentheses. To fix this, replace ({form}) with {form}"
            ),
        ))
    }

    pub(super) fn parse_table_clause(&mut self) -> Result<TableClause> {
        let start = self.bump();
        let name = self.parse_path_expression()?;
        let source = if self.at_lparen() {
            TableClauseSource::Tvf(Box::new(self.parse_tvf(name)?))
        } else {
            TableClauseSource::Path(name)
        };
        self.parse_table_clause_tail(start, source)
    }

    fn parse_table_clause_tail(
        &mut self,
        start: Span,
        source: TableClauseSource,
    ) -> Result<TableClause> {
        let mut span = start.to(match &source {
            TableClauseSource::Path(p) => p.span,
            TableClauseSource::Tvf(t) => t.span,
        });
        let where_clause = if self.at_reserved(kw!("where")) {
            let w = self.parse_where_clause()?;
            span = span.to(w.span);
            Some(Box::new(w))
        } else {
            None
        };
        Ok(TableClause {
            source,
            where_clause,
            span,
        })
    }

    fn connection_clause_at(&self, offset: usize) -> bool {
        self.peek_unreserved(offset, kw!("connection"))
            && (self.peek_identifier(offset + 1)
                || self.peek_reserved(offset + 1, kw!("default"))
                || self.peek_token(offset + 1, &TokenKind::LParen))
    }

    fn parse_descriptor(&mut self) -> Result<Descriptor> {
        let start = self.bump();
        self.expect_token(&TokenKind::LParen)?;
        let columns = self.comma_separated(|p| {
            let name = p.parse_identifier()?;
            Ok(DescriptorColumn {
                span: name.span,
                name,
            })
        })?;
        let close = self.expect_list_close(ListCloser::Paren)?;
        let list_span = super::list::list_span(&columns, |c| c.span);
        Ok(Descriptor {
            columns: DescriptorColumnList {
                columns,
                span: list_span,
            },
            span: start.to(close),
        })
    }
}
