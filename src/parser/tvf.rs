use super::Parser;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

/// The clauses that can follow the arguments and hint of a table-valued function call.
#[derive(Clone, Copy)]
pub(super) enum TvfSuffix {
    AliasAndPivot,
    Alias,
    None,
}

impl Parser<'_> {
    pub(super) fn parse_tvf(&mut self, suffix: TvfSuffix) -> Result<Tvf> {
        let name = if let Some(span) = self.eat_span(kw::IF) {
            if !self.at(TokenKind::LParen) {
                return Err(self.expected(TokenKind::LParen));
            }
            self.path_from(span)
        } else {
            let name = self.parse_path_expression()?;
            self.require_after_path(TokenKind::LParen)?;
            name
        };
        self.parse_tvf_call(name, suffix)
    }

    /// Parses a call of the table-valued function `name`, from the `(` at the cursor.
    pub(super) fn parse_tvf_call(
        &mut self,
        name: PathExpression,
        suffix: TvfSuffix,
    ) -> Result<Tvf> {
        self.recurse(|p| {
            let (args, parens) = p.parenthesized(Self::parse_tvf_arguments)?;
            let mut tvf = Tvf {
                span: name.span.to(parens),
                name,
                args,
                hint: p.parse_optional_hint()?.map(Box::new),
                alias: None,
                pivot: None,
                postfix: Vec::new(),
                is_lateral: false,
            };
            match suffix {
                TvfSuffix::AliasAndPivot => {
                    (tvf.alias, tvf.pivot) = p.parse_alias_and_pivot()?;
                }
                TvfSuffix::Alias => tvf.alias = p.parse_optional_alias()?,
                TvfSuffix::None => {}
            }
            tvf.span = tvf.span.to(p.prev_span());
            Ok(tvf)
        })
    }

    pub(super) fn parse_tvf_arguments(&mut self) -> Result<Vec<TvfArgument>> {
        self.comma_separated_until_naming_closer(TokenKind::RParen, Self::parse_tvf_argument)
    }

    pub(super) fn parse_tvf_argument(&mut self) -> Result<TvfArgument> {
        let value = self.parse_tvf_argument_value()?;
        Ok(TvfArgument {
            span: value.span(),
            value,
        })
    }

    fn parse_tvf_argument_value(&mut self) -> Result<TvfArgumentValue> {
        if self.at([kw::SELECT, kw::WITH]) {
            let keyword = self.text(self.span()).to_ascii_uppercase();
            return Err(self.error(
                self.span(),
                format!(
                    "Each subquery argument for table-valued function calls must be \
                     enclosed in parentheses. To fix this, replace {keyword}... with \
                     ({keyword}...)"
                ),
            ));
        }
        if self.at(TokenKind::LParen) {
            self.reject_parenthesized_tvf_argument()?;
        }
        if self.at_pair(kw::DESCRIPTOR, TokenKind::LParen) {
            return self.parse_descriptor().map(TvfArgumentValue::Descriptor);
        }
        if self.table_clause_at(0) {
            return self.parse_table_clause().map(TvfArgumentValue::Table);
        }
        if self.at_keyword_path_arg(kw::MODEL) {
            let start = self.bump();
            return Ok(TvfArgumentValue::Model(ModelClause {
                path: self.parse_path_expression()?,
                span: start.to(self.prev_span()),
            }));
        }
        if self.at_keyword_path(kw::GRAPH) {
            let start = self.bump();
            return Ok(TvfArgumentValue::Graph(GraphClause {
                path: self.parse_path_expression()?,
                span: start.to(self.prev_span()),
            }));
        }
        if self.connection_clause_at(0) {
            let clause = self.parse_connection_clause_with_properties()?;
            return Ok(TvfArgumentValue::Connection(clause));
        }
        let expr = if self.at_column_list_spec() {
            self.parse_column_list_spec()
        } else if let Some(span) = self.eat_pair(kw::INPUT, kw::TABLE) {
            Ok(Expr::InputTableArgument { span })
        } else if self.at_named_argument() && self.table_clause_at(2) {
            self.parse_named_table_argument()
        } else if self.at_named_argument() {
            self.parse_named_argument()
        } else {
            self.parse_argument_value(&[kw::FUNCTION])
        };
        expr.map(TvfArgumentValue::Expr)
    }

    fn parse_named_table_argument(&mut self) -> Result<Expr> {
        let name = self.parse_argument_name()?;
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

    fn reject_parenthesized_tvf_argument(&mut self) -> Result<()> {
        let open = self.span();
        let (argument, form) = if self.at_nth(1, kw::MODEL) && self.identifier_at(2) {
            self.bump();
            self.bump();
            self.parse_path_expression()?;
            ("Model", "MODEL path")
        } else if self.connection_clause_at(1) {
            self.bump();
            self.parse_connection_clause_with_properties()?;
            ("Connection", "CONNECTION path")
        } else if self.identifier_at(1) && self.at_nth(2, TokenKind::FatArrow) {
            self.bump();
            self.parse_named_argument()?;
            ("Named", "name => value")
        } else {
            return Ok(());
        };
        self.expect(TokenKind::RParen)?;
        Err(self.error(
            open,
            format!(
                "{argument} arguments for table-valued function calls written as \"{form}\" must \
                 not be enclosed in parentheses. To fix this, replace ({form}) with {form}"
            ),
        ))
    }

    fn table_clause_at(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::TABLE)
            && (self.identifier_at(offset + 1)
                || self.at_nth(offset + 1, [TokenKind::LParen, TokenKind::StringLiteral]))
    }

    pub(super) fn parse_table_clause(&mut self) -> Result<Box<TableClause>> {
        let start = self.bump();
        let (mut partition_by, mut order_by) = (None, None);
        let source = if self.eat(TokenKind::LParen) {
            let source = if self.at(TokenKind::LParen) {
                TableClauseSource::Query(self.parse_parenthesized_query()?.0)
            } else {
                self.parse_table_clause_source()?
            };
            partition_by = self.parse_optional_partition_by()?.map(Box::new);
            order_by = self
                .parse_at(kw::ORDER, Self::parse_order_by_clause)?
                .map(Box::new);
            self.expect(TokenKind::RParen)?;
            source
        } else {
            self.parse_table_clause_source()?
        };
        Ok(Box::new(TableClause {
            span: start.to(self.prev_span()),
            source,
            partition_by,
            order_by,
        }))
    }

    fn parse_table_clause_source(&mut self) -> Result<TableClauseSource> {
        if self.at(TokenKind::StringLiteral) {
            let literal = self.parse_string_literal()?;
            return Ok(TableClauseSource::StringLiteral(Box::new(literal)));
        }
        let path = self.parse_path_expression()?;
        if self.at(TokenKind::LParen) {
            let call = self.parse_tvf_call(path, TvfSuffix::AliasAndPivot)?;
            return Ok(TableClauseSource::Tvf(Box::new(call)));
        }
        Ok(match self.parse_at_version_clause()? {
            Some(version) => {
                TableClauseSource::PathWithVersion(Box::new(PathExpressionWithVersion {
                    span: path.span.to(version.span),
                    path,
                    version,
                }))
            }
            None => TableClauseSource::Path(path),
        })
    }

    fn connection_clause_at(&self, offset: usize) -> bool {
        self.at_nth(offset, kw::CONNECTION)
            && (self.identifier_at(offset + 1)
                || self.at_nth(offset + 1, kw::DEFAULT)
                || self.at_nth(offset + 1, TokenKind::LParen))
    }

    fn parse_descriptor(&mut self) -> Result<Descriptor> {
        let start = self.bump();
        let (columns, parens) = self.comma_list_in_parens(|p| {
            let name = p.parse_identifier()?;
            Ok(DescriptorColumn {
                span: name.span,
                name,
            })
        })?;
        Ok(Descriptor {
            columns: columns.into(),
            span: start.to(parens),
        })
    }
}
