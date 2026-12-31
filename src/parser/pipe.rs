use super::lookahead::ParenLookback;
use super::query::{DepthLookback, OrderingItemKind};
use super::select::SelectionList;
use super::tvf::TvfSuffix;
use super::*;
use crate::ast::visit::list_span;

impl Parser<'_> {
    pub(super) fn parse_pipe_operators(&mut self) -> Vec<PipeOperator> {
        let mut operators = Vec::new();
        while self.at(TokenKind::PipeOperator) {
            operators.push(self.parse_pipe_operator());
        }
        operators
    }

    fn parse_pipe_operator(&mut self) -> PipeOperator {
        use PipeOperatorKind as Kind;
        let start = self.bump();
        let keyword = self.kind().keyword();
        // A subpipeline recurses into this function, so an operator is parsed by a call from
        // the end of it: the locals of every operator would otherwise add to each nesting level.
        let parse: fn(&mut Self) -> Kind = match keyword {
            Some(kw::WHERE) => |p| Kind::Where(p.parse_where_clause()),
            Some(kw::SELECT) => |p| {
                let mut select = p.parse_select_clause();
                p.parse_window_clause_in_pipe(&mut select);
                Kind::Select(select)
            },
            Some(kw::LIMIT) => |p| Kind::LimitOffset(p.parse_limit_offset()),
            Some(kw::ORDER) => |p| {
                let order_by = p.parse_order_by_clause_of(true, OrderingItemKind::Plain);
                Kind::OrderBy(order_by)
            },
            Some(kw::DISTINCT) => |p| {
                p.bump();
                Kind::Distinct
            },
            Some(kw::AS) => |p| {
                p.bump();
                Kind::As(Alias::without_as(p.parse_identifier()))
            },
            Some(kw::SET) => Self::parse_pipe_set,
            Some(kw::WINDOW) => |p| {
                let keyword = p.bump();
                let select = p.parse_pipe_selection(keyword, SelectionList::Pipe);
                Kind::Window(Box::new(select))
            },
            Some(kw::TABLESAMPLE) => |p| Kind::Tablesample(Box::new(p.parse_sample_clause(false))),
            Some(kw::MATCH_RECOGNIZE) => {
                |p| Kind::MatchRecognize(Box::new(p.parse_match_recognize_clause()))
            }
            Some(kw::GROUP) => {
                self.fail(
                    self.span(),
                    "GROUP BY should be part of a pipe AGGREGATE operator, \
                     without a leading pipe symbol",
                );
                |_| Kind::Distinct
            }
            Some(keyword @ (kw::ELSE | kw::ELSEIF)) => {
                let message = format!(
                    "{} should be part of a pipe IF, without a leading pipe symbol",
                    keyword.as_str()
                );
                self.fail(self.span(), message);
                |_| Kind::Distinct
            }
            Some(kw::AGGREGATE) => Self::parse_pipe_aggregate,
            Some(kw::EXTEND) => |p| {
                let keyword = p.bump();
                let mut select = p.parse_pipe_selection(keyword, SelectionList::Pipe);
                p.parse_window_clause_in_pipe(&mut select);
                Kind::Extend(Box::new(select))
            },
            Some(kw::DROP) => Self::parse_pipe_drop,
            Some(kw::RENAME) => return self.parse_pipe_rename(start),
            Some(kw::ASSERT) => |p| {
                p.bump();
                let (exprs, _) = p.comma_separated_with_trailing_comma(
                    |p| p.parse_expr(0),
                    Self::at_expression_start,
                );
                not_supported("PipeAssert", exprs)
            },
            Some(kw::DESCRIBE) => |p| {
                p.bump();
                not_supported("PipeDescribe", Vec::new())
            },
            Some(kw::STATIC_DESCRIBE) => |p| {
                p.bump();
                not_supported("PipeStaticDescribe", Vec::new())
            },
            Some(kw::FINISH) => |p| {
                p.bump();
                p.parse_optional_hint();
                not_supported("PipeFinish", Vec::new())
            },
            Some(kw::PIVOT) => |p| Kind::Pivot(Box::new(p.parse_pivot_clause())),
            Some(kw::UNPIVOT) => |p| Kind::Unpivot(Box::new(p.parse_unpivot_clause())),
            Some(kw::EXPORT) => Self::parse_pipe_export_data,
            Some(kw::WITH) if self.at_with_outside_expression() => |p| {
                let with_clause = p.parse_with_clause();
                p.eat(TokenKind::Comma);
                Kind::With(Box::new(with_clause))
            },
            Some(kw::CREATE) => Self::parse_pipe_create_table,
            Some(kw::INSERT) => |p| {
                p.parse_pipe_insert();
                not_supported("PipeInsert", Vec::new())
            },
            Some(kw::LOG) => |p| {
                p.bump();
                p.parse_optional_hint();
                let subpipeline = p.at(TokenKind::LParen).then(|| p.parse_subpipeline());
                not_supported(
                    "PipeLog",
                    subpipeline.map(Expr::subquery).into_iter().collect(),
                )
            },
            Some(kw::FORK) => |p| {
                p.bump();
                let hint = p.parse_optional_hint();
                if hint.is_none() && !p.at(TokenKind::LParen) {
                    p.fail_expected(&["(", "@ for hint"]);
                }
                not_supported("PipeFork", p.parse_subpipelines())
            },
            Some(kw::TEE) => |p| {
                p.bump();
                p.parse_optional_hint();
                let subpipelines = p.at(TokenKind::LParen).then(|| p.parse_subpipelines());
                not_supported("PipeTee", subpipelines.unwrap_or_default())
            },
            Some(kw::IF) => Self::parse_pipe_if,
            Some(kw::RECURSIVE) => Self::parse_pipe_recursive_union,
            _ if self.set_operation_starts_at(0) => return self.parse_pipe_set_operation(start),
            _ if self.at_join_start() => |p| Kind::Join(Box::new(p.parse_pipe_join())),
            Some(kw::CALL) => |p| {
                p.bump();
                Kind::Call {
                    tvf: Box::new(p.parse_tvf(TvfSuffix::Alias)),
                    partition_by: p.parse_optional_partition_by(true).map(Box::new),
                    order_by: p
                        .at(kw::ORDER)
                        .then(|| p.parse_order_by_clause())
                        .map(Box::new),
                }
            },
            _ => |p| {
                p.fail_expected(&["JOIN"]);
                Kind::Distinct
            },
        };
        PipeOperator {
            kind: parse(self),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_pipe_export_data(&mut self) -> PipeOperatorKind {
        self.bump();
        self.parse_export_data_target();
        if self.at(kw::AS) {
            self.fail(self.span(), "AS query is not allowed on pipe EXPORT DATA");
        }
        not_supported("PipeExportData", Vec::new())
    }

    fn parse_pipe_create_table(&mut self) -> PipeOperatorKind {
        let head = self.parse_create_head();
        self.expect(kw::TABLE);
        if self.at(kw::FUNCTION) {
            self.fail(self.span(), "Unexpected \"FUNCTION\"");
        }
        self.parse_create_table_without_query(head);
        if self.at(kw::AS) {
            self.fail(self.span(), "AS query is not allowed on pipe CREATE TABLE");
        }
        not_supported("PipeCreateTable", Vec::new())
    }

    fn parse_window_clause_in_pipe(&mut self, select: &mut Select) {
        if self.at(kw::WINDOW) {
            select.window_clause = Some(self.parse_window_clause(true));
            select.span = select.span.to(self.prev_span());
        }
    }

    /// Parses the items of the operator whose keyword is at `start`, as a `SELECT` of them.
    fn parse_pipe_selection(&mut self, start: Span, kind: SelectionList) -> Select {
        let is_empty = kind == SelectionList::PipeWithOrder && !self.at_select_column_start(kind);
        let select_list = if is_empty {
            SelectList {
                items: Vec::new(),
                span: self.empty_span_after_prev(),
            }
        } else {
            self.parse_selection_list(kind)
        };
        Select::over_list(select_list, start.to(self.prev_span()))
    }

    fn parse_pipe_aggregate(&mut self) -> PipeOperatorKind {
        let start = self.bump();
        let with_modifier = self
            .at_with_outside_expression()
            .then(|| Box::new(self.parse_with_modifier()));
        let mut select = self.parse_pipe_selection(start, SelectionList::PipeWithOrder);
        if self.at(kw::GROUP) {
            select.group_by = Some(Box::new(self.parse_group_by_clause_in_pipe()));
            select.span = start.to(self.prev_span());
        }
        PipeOperatorKind::Aggregate {
            with_modifier,
            select: Box::new(select),
        }
    }

    /// Fails if a `.` follows the column at `name`. `rule` says what the operator can do.
    fn reject_path_in_pipe(&mut self, name: Span, rule: &str) {
        if !self.at(TokenKind::Dot) {
            return;
        }
        self.fail(
            name,
            format!(
                "Pipe {rule} columns under table aliases or fields under paths is not supported"
            ),
        );
    }

    fn parse_pipe_drop(&mut self) -> PipeOperatorKind {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let item = p.parse_identifier_or_unpack();
                if let IdentifierOrUnpack::Identifier(name) = &item {
                    let rule = "DROP can only drop columns by name alone; Dropping";
                    p.reject_path_in_pipe(name.span, rule);
                }
                item
            },
            |p| p.at_identifier() || p.at(TokenKind::DoubleStar),
        );
        PipeOperatorKind::Drop(items.into())
    }

    fn parse_pipe_set(&mut self) -> PipeOperatorKind {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let name = p.parse_identifier();
                let rule = "SET can only update columns by column name alone; Setting";
                p.reject_path_in_pipe(name.span, rule);
                p.expect_or(TokenKind::Eq, &["."]);
                let value = p.parse_expr(0);
                PipeSetItem {
                    span: name.span.to(value.span_with_parentheses()),
                    name,
                    value,
                }
            },
            Self::at_identifier,
        );
        PipeOperatorKind::Set(items)
    }

    /// Parses a `RENAME`, whose span leaves out a trailing comma.
    fn parse_pipe_rename(&mut self, start: Span) -> PipeOperator {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let old_name = p.parse_identifier();
                let rule = "RENAME can only rename columns by name alone; Renaming";
                p.reject_path_in_pipe(old_name.span, rule);
                p.eat(kw::AS);
                let new_name = p.parse_identifier();
                PipeRenameItem {
                    span: old_name.span.to(new_name.span),
                    old_name,
                    new_name,
                }
            },
            Self::at_identifier,
        );
        PipeOperator {
            span: start.to(list_span(&items)),
            kind: PipeOperatorKind::Rename(items),
        }
    }

    /// Parses `(|> operator |> operator ...)` as a query of the pipe input.
    fn parse_subpipeline(&mut self) -> Query {
        self.recurse(|p| {
            let (operators, span) = p.parenthesized(|p| {
                if p.at([kw::SELECT, kw::FROM]) || p.at_with_outside_expression() {
                    p.fail(
                        p.span(),
                        "Expected subpipeline starting with |>, not a subquery",
                    );
                }
                if p.at_identifier()
                    || p.at([kw::WHERE, kw::LIMIT, kw::JOIN, kw::ORDER, kw::GROUP])
                    || p.at(TokenKind::LParen)
                {
                    p.fail(p.span(), "Expected subpipeline starting with |>");
                }
                p.parse_pipe_operators()
            });
            Query {
                pipe_operators: operators,
                ..Query::from_table(TableExpr::PipeJoinLhsPlaceholder { span }, span)
            }
        })
    }

    fn parse_subpipelines(&mut self) -> Vec<Expr> {
        let (subpipelines, _) = self.comma_separated_with_trailing_comma(
            |p| Expr::subquery(p.parse_subpipeline()),
            |p| p.at(TokenKind::LParen),
        );
        subpipelines
    }

    fn parse_pipe_if(&mut self) -> PipeOperatorKind {
        self.bump();
        self.parse_optional_hint();
        let mut operands = Vec::new();
        loop {
            operands.push(self.parse_expr(0));
            self.expect(kw::THEN);
            operands.push(Expr::subquery(self.parse_subpipeline()));
            if !self.eat(kw::ELSEIF) {
                break;
            }
        }
        if let Some(start) = self.eat_span(kw::ELSE) {
            if self.at(kw::IF) {
                self.fail(start, "Unexpected ELSE IF; Expected ELSEIF");
            }
            self.require_or(TokenKind::LParen, &["IF"]);
            operands.push(Expr::subquery(self.parse_subpipeline()));
        }
        not_supported("PipeIf", operands)
    }

    /// Parses a set operation, whose span leaves out a trailing comma.
    fn parse_pipe_set_operation(&mut self, start: Span) -> PipeOperator {
        let metadata = self.parse_set_operation_metadata();
        let mut inputs = vec![self.parse_pipe_set_input(metadata.paren_lookback())];
        let mut end = self.prev_span();
        while self.eat(TokenKind::Comma) && (self.at(TokenKind::LParen) || self.at(kw::TABLE)) {
            let input = self.parse_pipe_set_input(ParenLookback::Lookahead);
            end = input.span();
            inputs.push(input);
        }
        PipeOperator {
            kind: PipeOperatorKind::SetOperation {
                metadata: Box::new(metadata),
                inputs,
            },
            span: start.to(end),
        }
    }

    fn parse_pipe_set_input(&mut self, lookback: ParenLookback) -> PipeSetInput {
        if self.at(kw::TABLE) {
            return PipeSetInput::Table(Box::new(self.parse_table_clause()));
        }
        self.require_or(TokenKind::LParen, &["TABLE"]);
        self.reject_plain_table_behind_parens(lookback);
        let (query, _) = self.parse_parenthesized_query();
        PipeSetInput::Query(query)
    }

    fn parse_pipe_recursive_union(&mut self) -> PipeOperatorKind {
        self.bump();
        let metadata = self.parse_set_operation_metadata();
        let recursion_depth = (self.at_with_outside_expression())
            .then(|| self.parse_recursion_depth_modifier(DepthLookback::Plain));
        let plain_table = if recursion_depth.is_some() {
            self.plain_table_after_depth_modifier()
        } else {
            self.plain_table_behind_parens(metadata.paren_lookback())
        };
        match plain_table {
            None | Some(0) => {}
            Some(1) => {
                self.fail(self.peek_span(1), "Expected \")\" but got keyword TABLE");
            }
            Some(parens) => self.fail_table_after_parens(parens),
        }
        let input = if self.at_nth(1, [TokenKind::PipeOperator, TokenKind::RParen]) {
            self.parse_subpipeline()
        } else {
            *self.parse_parenthesized_query().0
        };
        let span = input.span;
        let alias = self.parse_optional_alias_with_required_as();
        if alias.is_none() && self.at_identifier() {
            self.fail(
                self.span(),
                "The keyword \"AS\" is required before the alias for pipe RECURSIVE UNION",
            );
        }
        // The alias names the rows of the union in `input`, as that of a WITH entry would.
        let with_clause = alias.map(|Alias { name, span }| {
            let rows = Query::from_table(TableExpr::PipeJoinLhsPlaceholder { span }, span);
            let entry = WithClauseEntry::Query(AliasedQuery {
                name,
                query: Box::new(rows),
                modifiers: None,
                span,
            });
            Box::new(WithClause {
                recursive: false,
                entries: vec![entry],
                span,
            })
        });
        let input = ParenthesizedQuery {
            query: Box::new(input),
            span,
        };
        let query = Query {
            with_clause,
            ..Query::bare(QueryBody::Primary(QueryPrimary::Parenthesized(input)), span)
        };
        not_supported("PipeRecursiveUnion", vec![Expr::subquery(query)])
    }
}

fn not_supported(name: &'static str, operands: Vec<Expr>) -> PipeOperatorKind {
    PipeOperatorKind::NotSupported { name, operands }
}
