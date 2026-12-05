use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_merge_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.eat_reserved(kw!("into"));
        let target = self.parse_maybe_dashed_path_expression()?;
        let alias = self.parse_optional_alias()?;

        if !self.eat_reserved(kw!("using")) {
            return Err(self.unexpected());
        }
        let source = self.parse_merge_source()?;

        self.expect_reserved(kw!("on"))?;
        let on = self.parse_expr(0)?;
        let when_clauses = self.parse_merge_when_clause_list()?;

        let span = start.to(when_clauses.span);
        Ok(MergeStatement {
            target,
            alias,
            source,
            on,
            when_clauses,
            span,
        }
        .into())
    }

    fn parse_merge_source(&mut self) -> Result<TableExpr> {
        if self.at_lparen() {
            return Ok(TableExpr::Subquery(Box::new(self.parse_table_subquery()?)));
        }
        if self.at_reserved(kw!("unnest")) {
            return self.parse_unnest_table_path_expression();
        }
        self.parse_table_path_expression_from_name(false)
    }

    fn parse_merge_when_clause_list(&mut self) -> Result<MergeWhenClauseList> {
        let mut clauses = vec![self.parse_merge_when_clause()?];
        while self.at_reserved(kw!("when")) {
            clauses.push(self.parse_merge_when_clause()?);
        }
        let span = list_span(&clauses, |c| c.span);
        Ok(MergeWhenClauseList { clauses, span })
    }

    fn parse_merge_when_clause(&mut self) -> Result<MergeWhenClause> {
        let start = self.expect_reserved(kw!("when"))?;
        let match_type = self.parse_merge_match_type()?;
        let condition = if self.eat_reserved(kw!("and")) {
            Some(self.parse_expr(0)?)
        } else {
            None
        };

        self.expect_reserved(kw!("then"))?;
        let action = self.parse_merge_action()?;
        Ok(MergeWhenClause {
            match_type,
            condition,
            span: start.to(action.span),
            action,
        })
    }

    fn parse_merge_match_type(&mut self) -> Result<MergeMatchType> {
        if self.eat_unreserved(kw!("matched")) {
            return Ok(MergeMatchType::Matched);
        }
        if !self.eat_reserved(kw!("not")) {
            return Err(self
                .expected_one_of(&[Expectation::Keyword("matched"), Expectation::Keyword("not")]));
        }
        self.expect_unreserved(kw!("matched"))?;
        if !self.eat_reserved(kw!("by")) || self.eat_unreserved(kw!("target")) {
            Ok(MergeMatchType::NotMatchedByTarget)
        } else if self.eat_unreserved(kw!("source")) {
            Ok(MergeMatchType::NotMatchedBySource)
        } else {
            Err(self.expected_one_of(&[
                Expectation::Keyword("source"),
                Expectation::Keyword("target"),
            ]))
        }
    }

    fn parse_merge_action(&mut self) -> Result<MergeAction> {
        let start = self.span();
        let kind = if self.eat_unreserved(kw!("insert")) {
            let columns = self.parse_if(self.at_lparen(), Self::parse_column_list)?;
            MergeActionKind::Insert {
                columns,
                row: self.parse_merge_insert_row()?,
            }
        } else if self.eat_unreserved(kw!("update")) {
            self.expect_reserved(kw!("set"))?;
            MergeActionKind::Update(self.parse_update_item_list()?)
        } else if self.eat_unreserved(kw!("delete")) {
            MergeActionKind::Delete
        } else {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("delete"),
                Expectation::Keyword("insert"),
                Expectation::Keyword("update"),
            ]));
        };
        Ok(MergeAction {
            kind,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_merge_insert_row(&mut self) -> Result<InsertValuesRow> {
        if self.at_unreserved(kw!("row")) {
            return Ok(InsertValuesRow {
                values: Vec::new(),
                span: self.bump(),
            });
        }
        if !self.eat_unreserved(kw!("values")) {
            return Err(self
                .expected_one_of(&[Expectation::Keyword("row"), Expectation::Keyword("values")]));
        }
        self.parse_insert_values_row()
    }
}
