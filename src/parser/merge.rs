use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_merge_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.eat(kw::INTO);
        let target = self.parse_maybe_dashed_path_expression()?;
        let alias = self.parse_optional_alias()?;

        if !self.eat(kw::USING) {
            return Err(self.unexpected());
        }
        let source = self.parse_merge_source()?;

        self.expect(kw::ON)?;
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
        if self.at(TokenKind::LParen) {
            return Ok(TableExpr::Subquery(Box::new(self.parse_table_subquery()?)));
        }
        if self.at(kw::UNNEST) {
            return self.parse_unnest_table_path_expression();
        }
        self.parse_table_name_or_literal(false)
    }

    fn parse_merge_when_clause_list(&mut self) -> Result<MergeWhenClauseList> {
        let mut clauses = vec![self.parse_merge_when_clause()?];
        while self.at(kw::WHEN) {
            clauses.push(self.parse_merge_when_clause()?);
        }
        let span = list_span(&clauses, |c| c.span);
        Ok(MergeWhenClauseList { clauses, span })
    }

    fn parse_merge_when_clause(&mut self) -> Result<MergeWhenClause> {
        let start = self.expect(kw::WHEN)?;
        let match_type = self.parse_merge_match_type()?;
        let condition = self.parse_after_keyword(kw::AND, |p| p.parse_expr(0))?;

        self.expect(kw::THEN)?;
        let action = self.parse_merge_action()?;
        Ok(MergeWhenClause {
            match_type,
            condition,
            span: start.to(action.span),
            action,
        })
    }

    fn parse_merge_match_type(&mut self) -> Result<MergeMatchType> {
        if self.eat(kw::MATCHED) {
            return Ok(MergeMatchType::Matched);
        }
        if !self.eat(kw::NOT) {
            return Err(self.expected_one_of(&["MATCHED", "NOT"]));
        }
        self.expect(kw::MATCHED)?;
        if !self.eat(kw::BY) || self.eat(kw::TARGET) {
            Ok(MergeMatchType::NotMatchedByTarget)
        } else if self.eat(kw::SOURCE) {
            Ok(MergeMatchType::NotMatchedBySource)
        } else {
            Err(self.expected_one_of(&["SOURCE", "TARGET"]))
        }
    }

    fn parse_merge_action(&mut self) -> Result<MergeAction> {
        let start = self.span();
        let kind = if self.eat(kw::INSERT) {
            let columns = self.parse_if(self.at(TokenKind::LParen), Self::parse_column_list)?;
            MergeActionKind::Insert {
                columns,
                row: self.parse_merge_insert_row()?,
            }
        } else if self.eat(kw::UPDATE) {
            self.expect(kw::SET)?;
            MergeActionKind::Update(self.parse_update_item_list()?)
        } else if self.eat(kw::DELETE) {
            MergeActionKind::Delete
        } else {
            return Err(self.expected_one_of(&["DELETE", "INSERT", "UPDATE"]));
        };
        Ok(MergeAction {
            kind,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_merge_insert_row(&mut self) -> Result<InsertValuesRow> {
        if self.at(kw::ROW) {
            return Ok(InsertValuesRow {
                values: Vec::new(),
                span: self.bump(),
            });
        }
        if !self.eat(kw::VALUES) {
            return Err(self.expected_one_of(&["ROW", "VALUES"]));
        }
        self.parse_insert_values_row()
    }
}
