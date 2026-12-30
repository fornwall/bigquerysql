use super::Parser;
use crate::ast::*;
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_merge_statement(&mut self) -> Statement {
        let start = self.bump();
        self.eat(kw::INTO);
        let target = self.parse_maybe_dashed_path_expression();
        let at_version = self.parse_at_version_clause();
        let alias = self.parse_optional_alias();

        if alias.is_none() && !self.at(kw::USING) {
            self.fail_unexpected();
        }
        self.expect(kw::USING);
        let source = self.parse_merge_source();
        self.expect(kw::ON);
        MergeStatement {
            target,
            at_version,
            alias,
            source,
            on: self.parse_expr(0),
            when_clauses: self.parse_merge_when_clause_list(),
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_merge_source(&mut self) -> TableExpr {
        if self.at(TokenKind::LParen) {
            return TableExpr::Subquery(Box::new(self.parse_table_subquery()));
        }
        if self.at(kw::UNNEST) {
            return self.parse_unnest_table_path_expression();
        }
        self.parse_table_name_or_literal(false)
    }

    fn parse_merge_when_clause_list(&mut self) -> MergeWhenClauseList {
        let mut clauses = vec![self.parse_merge_when_clause()];
        while self.at(kw::WHEN) {
            clauses.push(self.parse_merge_when_clause());
        }
        clauses.into()
    }

    fn parse_merge_when_clause(&mut self) -> MergeWhenClause {
        let start = self.expect(kw::WHEN);
        MergeWhenClause {
            match_type: self.parse_merge_match_type(),
            condition: {
                self.require([kw::AND, kw::THEN]);
                self.eat(kw::AND).then(|| self.parse_expr(0))
            },
            action: {
                self.expect(kw::THEN);
                self.parse_merge_action()
            },
            span: start.to(self.prev_span()),
        }
    }

    fn parse_merge_match_type(&mut self) -> MergeMatchType {
        if self.eat(kw::MATCHED) {
            return MergeMatchType::Matched;
        }
        self.expect_or(kw::NOT, &["MATCHED"]);
        self.expect(kw::MATCHED);
        if !self.eat(kw::BY) {
            self.require_or([kw::AND, kw::THEN], &["BY"]);
            return MergeMatchType::NotMatchedByTarget;
        }
        self.expect_choice(&[
            (kw::SOURCE, MergeMatchType::NotMatchedBySource),
            (kw::TARGET, MergeMatchType::NotMatchedByTarget),
        ])
    }

    fn parse_merge_action(&mut self) -> MergeAction {
        let start = self.span();
        let kind = if self.eat(kw::INSERT) {
            let columns = self.at(TokenKind::LParen).then(|| self.parse_column_list());
            MergeActionKind::Insert {
                columns,
                row: self.parse_merge_insert_row(),
            }
        } else if self.eat_all(&[kw::UPDATE, kw::SET]) {
            MergeActionKind::Update(self.parse_update_item_list())
        } else if self.eat(kw::DELETE) {
            MergeActionKind::Delete
        } else {
            self.fail_expected(&["DELETE", "INSERT", "UPDATE"]);
            MergeActionKind::Delete
        };
        MergeAction {
            kind,
            span: start.to(self.prev_span()),
        }
    }

    fn parse_merge_insert_row(&mut self) -> InsertValuesRow {
        if self.at(kw::ROW) {
            return InsertValuesRow {
                values: Vec::new(),
                span: self.bump(),
            };
        }
        self.expect_or(kw::VALUES, &["ROW"]);
        self.parse_insert_values_row()
    }
}
