use super::Parser;
use super::lookahead::ParenLookback;
use super::query::{DepthLookback, OrderingItemKind};
use super::select::SelectionList;
use super::tvf::TvfSuffix;
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;

impl Parser<'_> {
    pub(super) fn parse_pipe_operators(&mut self) -> Result<Vec<PipeOperator>> {
        let mut operators = Vec::new();
        while self.at(TokenKind::PipeOperator) {
            operators.push(self.parse_pipe_operator()?);
        }
        Ok(operators)
    }

    fn parse_pipe_operator(&mut self) -> Result<PipeOperator> {
        use PipeOperatorKind as Kind;
        let start = self.bump();
        match self.kind().keyword() {
            Some(kw::WHERE) => {
                self.pipe_operator(start, |p| Ok(Kind::Where(p.parse_where_clause()?)))
            }
            Some(kw::SELECT) => self.pipe_operator(start, |p| {
                let mut select = p.parse_select_clause()?;
                p.parse_window_clause_in_pipe(&mut select)?;
                Ok(Kind::Select(select))
            }),
            Some(kw::LIMIT) => {
                self.pipe_operator(start, |p| Ok(Kind::LimitOffset(p.parse_limit_offset()?)))
            }
            Some(kw::ORDER) => self.pipe_operator(start, |p| {
                let order_by = p.parse_order_by_clause_of(true, OrderingItemKind::Plain)?;
                Ok(Kind::OrderBy(order_by))
            }),
            Some(kw::DISTINCT) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::Distinct)
            }),
            Some(kw::AS) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::As(Alias::without_as(p.parse_identifier()?)))
            }),
            Some(kw::SET) => self.pipe_operator(start, Self::parse_pipe_set),
            Some(kw::WINDOW) => self.pipe_operator(start, |p| {
                let keyword = p.bump();
                let select = p.parse_pipe_selection(keyword, SelectionList::Pipe)?;
                Ok(Kind::Window(Box::new(select)))
            }),
            Some(kw::TABLESAMPLE) => self.pipe_operator(start, |p| {
                Ok(Kind::Tablesample(Box::new(p.parse_sample_clause(false)?)))
            }),
            Some(kw::MATCH_RECOGNIZE) => self.pipe_operator(start, |p| {
                let clause = p.parse_match_recognize_clause()?;
                Ok(Kind::MatchRecognize(Box::new(clause)))
            }),
            Some(kw::GROUP) => Err(self.error(
                self.span(),
                "GROUP BY should be part of a pipe AGGREGATE operator, \
                 without a leading pipe symbol",
            )),
            Some(kw::ELSE) => Err(self.error(
                self.span(),
                "ELSE should be part of a pipe IF, without a leading pipe symbol",
            )),
            Some(kw::ELSEIF) => Err(self.error(
                self.span(),
                "ELSEIF should be part of a pipe IF, without a leading pipe symbol",
            )),
            Some(kw::AGGREGATE) => self.pipe_operator(start, Self::parse_pipe_aggregate),
            Some(kw::EXTEND) => self.pipe_operator(start, |p| {
                let keyword = p.bump();
                let mut select = p.parse_pipe_selection(keyword, SelectionList::Pipe)?;
                p.parse_window_clause_in_pipe(&mut select)?;
                Ok(Kind::Extend(Box::new(select)))
            }),
            Some(kw::DROP) => self.pipe_operator(start, Self::parse_pipe_drop),
            Some(kw::RENAME) => {
                let mut rename = self.pipe_operator(start, Self::parse_pipe_rename)?;
                if let Kind::Rename(items) = &rename.kind {
                    rename.span = start.to(list_span(items));
                }
                Ok(rename)
            }
            Some(kw::ASSERT) => self.pipe_operator(start, |p| {
                p.bump();
                let (exprs, _) = p.comma_separated_with_trailing_comma(
                    |p| p.parse_expr(0),
                    Self::at_expression_start,
                )?;
                Ok(Kind::Assert(exprs))
            }),
            Some(kw::DESCRIBE) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::Describe)
            }),
            Some(kw::STATIC_DESCRIBE) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::StaticDescribe)
            }),
            Some(kw::FINISH) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::Finish(p.parse_optional_hint()?))
            }),
            Some(kw::PIVOT) => self.pipe_operator(start, |p| {
                Ok(Kind::Pivot(Box::new(p.parse_pivot_clause()?)))
            }),
            Some(kw::UNPIVOT) => self.pipe_operator(start, |p| {
                Ok(Kind::Unpivot(Box::new(p.parse_unpivot_clause()?)))
            }),
            Some(kw::EXPORT) => self.pipe_operator(start, Self::parse_pipe_export_data),
            Some(kw::WITH) if self.at_with_outside_expression() => self.pipe_operator(start, |p| {
                let with_clause = p.parse_with_clause()?;
                p.eat(TokenKind::Comma);
                Ok(Kind::With(Box::new(with_clause)))
            }),
            Some(kw::CREATE) => self.pipe_operator(start, Self::parse_pipe_create_table),
            Some(kw::INSERT) => {
                self.pipe_operator(start, |p| Ok(Kind::Insert(Box::new(p.parse_insert(true)?))))
            }
            Some(kw::LOG) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::Log {
                    hint: p.parse_optional_hint()?,
                    subpipeline: p.parse_at(TokenKind::LParen, Self::parse_subpipeline)?,
                })
            }),
            Some(kw::FORK) => self.pipe_operator(start, |p| {
                p.bump();
                let hint = p.parse_optional_hint()?;
                if hint.is_none() && !p.at(TokenKind::LParen) {
                    return Err(p.expected_one_of(&["(", "@ for hint"]));
                }
                Ok(Kind::Fork {
                    hint,
                    subpipelines: p.parse_subpipelines()?,
                })
            }),
            Some(kw::TEE) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::Tee {
                    hint: p.parse_optional_hint()?,
                    subpipelines: p
                        .parse_at(TokenKind::LParen, Self::parse_subpipelines)?
                        .unwrap_or_default(),
                })
            }),
            Some(kw::IF) => self.pipe_operator(start, Self::parse_pipe_if),
            Some(kw::RECURSIVE) => self.pipe_operator(start, Self::parse_pipe_recursive_union),
            _ if self.set_operation_starts_at(0) => self.parse_pipe_set_operation(start),
            _ if self.at_join_start() => self.pipe_operator(start, |p| {
                Ok(Kind::Join(Box::new(p.parse_pipe_join(start)?)))
            }),
            Some(kw::CALL) => self.pipe_operator(start, |p| {
                p.bump();
                Ok(Kind::Call(Box::new(p.parse_tvf(TvfSuffix::Alias)?)))
            }),
            _ => Err(self.expected(kw::JOIN)),
        }
    }

    /// Parses an operator whose `|>` is at `start`.
    ///
    /// A subpipeline recurses into [`Self::parse_pipe_operators`], so the locals of every
    /// operator would add to every nesting level if they were inlined there: nesting then
    /// needs up to 1.8 times the stack in an optimized build.
    #[inline(never)]
    fn pipe_operator(
        &mut self,
        start: Span,
        parse: impl FnOnce(&mut Self) -> Result<PipeOperatorKind>,
    ) -> Result<PipeOperator> {
        Ok(PipeOperator {
            kind: parse(self)?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_pipe_export_data(&mut self) -> Result<PipeOperatorKind> {
        let start = self.bump();
        let export = self.parse_export_data_without_query(start)?;
        if self.at(kw::AS) {
            return Err(self.error(self.span(), "AS query is not allowed on pipe EXPORT DATA"));
        }
        Ok(PipeOperatorKind::ExportData(Box::new(export)))
    }

    fn parse_pipe_create_table(&mut self) -> Result<PipeOperatorKind> {
        let head = self.parse_create_head()?;
        self.expect(kw::TABLE)?;
        if self.at(kw::FUNCTION) {
            return Err(self.error(self.span(), "Unexpected \"FUNCTION\""));
        }
        let create = self.parse_create_table_without_query(head)?;
        if self.at(kw::AS) {
            return Err(self.error(self.span(), "AS query is not allowed on pipe CREATE TABLE"));
        }
        Ok(PipeOperatorKind::CreateTable(Box::new(create)))
    }

    fn parse_window_clause_in_pipe(&mut self, select: &mut Select) -> Result<()> {
        if self.at(kw::WINDOW) {
            select.window_clause = Some(self.parse_window_clause(true)?);
            select.span = select.span.to(self.prev_span());
        }
        Ok(())
    }

    /// Parses the items of the operator whose keyword is at `start`, as a `SELECT` of them.
    fn parse_pipe_selection(&mut self, start: Span, kind: SelectionList) -> Result<Select> {
        let is_empty = kind == SelectionList::PipeWithOrder && !self.at_select_column_start(kind);
        let select_list = if is_empty {
            SelectList {
                items: Vec::new(),
                span: self.empty_span_after_prev(),
            }
        } else {
            self.parse_selection_list(kind)?
        };
        Ok(Select::over_list(select_list, start.to(self.prev_span())))
    }

    fn parse_pipe_aggregate(&mut self) -> Result<PipeOperatorKind> {
        let start = self.bump();
        let with_modifier =
            self.parse_if(self.at_with_outside_expression(), Self::parse_with_modifier)?;
        let mut select = self.parse_pipe_selection(start, SelectionList::PipeWithOrder)?;
        if self.at(kw::GROUP) {
            select.group_by = Some(self.parse_group_by_clause_in_pipe()?);
            select.span = start.to(self.prev_span());
        }
        Ok(PipeOperatorKind::Aggregate {
            with_modifier,
            select: Box::new(select),
        })
    }

    /// Fails if a `.` follows the column at `name`. `rule` says what the operator can do.
    fn reject_path_in_pipe(&self, name: Span, rule: &str) -> Result<()> {
        if !self.at(TokenKind::Dot) {
            return Ok(());
        }
        Err(self.error(
            name,
            format!(
                "Pipe {rule} columns under table aliases or fields under paths is not supported"
            ),
        ))
    }

    fn parse_pipe_drop(&mut self) -> Result<PipeOperatorKind> {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let item = p.parse_identifier_or_unpack()?;
                if let IdentifierOrUnpack::Identifier(name) = &item {
                    let rule = "DROP can only drop columns by name alone; Dropping";
                    p.reject_path_in_pipe(name.span, rule)?;
                }
                Ok(item)
            },
            |p| p.at_identifier() || p.at(TokenKind::DoubleStar),
        )?;
        Ok(PipeOperatorKind::Drop(items.into()))
    }

    fn parse_pipe_set(&mut self) -> Result<PipeOperatorKind> {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let name = p.parse_identifier()?;
                let rule = "SET can only update columns by column name alone; Setting";
                p.reject_path_in_pipe(name.span, rule)?;
                p.expect_after_path(TokenKind::Eq)?;
                let value = p.parse_expr(0)?;
                Ok(PipeSetItem {
                    span: name.span.to(value.span_with_parentheses()),
                    name,
                    value,
                })
            },
            Self::at_identifier,
        )?;
        Ok(PipeOperatorKind::Set(items))
    }

    fn parse_pipe_rename(&mut self) -> Result<PipeOperatorKind> {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let old_name = p.parse_identifier()?;
                let rule = "RENAME can only rename columns by name alone; Renaming";
                p.reject_path_in_pipe(old_name.span, rule)?;
                p.eat(kw::AS);
                let new_name = p.parse_identifier()?;
                Ok(PipeRenameItem {
                    span: old_name.span.to(new_name.span),
                    old_name,
                    new_name,
                })
            },
            Self::at_identifier,
        )?;
        Ok(PipeOperatorKind::Rename(items))
    }

    pub(super) fn parse_subpipeline_statement(&mut self) -> Result<Statement> {
        let start = self.span();
        let operators = self.parse_pipe_operators()?;
        let span = start.to(self.prev_span());
        Ok(SubpipelineStatement {
            subpipeline: Subpipeline { operators, span },
            span,
        }
        .into())
    }

    fn parse_subpipeline(&mut self) -> Result<Subpipeline> {
        self.recurse(|p| {
            let (operators, span) = p.parenthesized(|p| {
                if p.at([kw::SELECT, kw::FROM]) || p.at_with_outside_expression() {
                    return Err(p.error(
                        p.span(),
                        "Expected subpipeline starting with |>, not a subquery",
                    ));
                }
                if p.at_identifier()
                    || p.at([kw::WHERE, kw::LIMIT, kw::JOIN, kw::ORDER, kw::GROUP])
                    || p.at(TokenKind::LParen)
                {
                    return Err(p.error(p.span(), "Expected subpipeline starting with |>"));
                }
                p.parse_pipe_operators()
            })?;
            Ok(Subpipeline { operators, span })
        })
    }

    fn parse_subpipelines(&mut self) -> Result<Vec<Subpipeline>> {
        let (subpipelines, _) = self
            .comma_separated_with_trailing_comma(Self::parse_subpipeline, |p| {
                p.at(TokenKind::LParen)
            })?;
        Ok(subpipelines)
    }

    fn parse_pipe_if(&mut self) -> Result<PipeOperatorKind> {
        let mut start = self.bump();
        let hint = self.parse_optional_hint()?;
        let mut cases = Vec::new();
        loop {
            let condition = self.parse_expr(0)?;
            self.expect(kw::THEN)?;
            let subpipeline = self.parse_subpipeline()?;
            cases.push(PipeIfCase {
                span: start.to(subpipeline.span),
                condition,
                subpipeline,
            });
            match self.eat_span(kw::ELSEIF) {
                Some(elseif) => start = elseif,
                None => break,
            }
        }
        let else_subpipeline = self.parse_at(kw::ELSE, |p| {
            let start = p.bump();
            if p.at(kw::IF) {
                return Err(p.error(start, "Unexpected ELSE IF; Expected ELSEIF"));
            }
            if !p.at(TokenKind::LParen) {
                return Err(p.expected_one_of(&["(", "IF"]));
            }
            p.parse_subpipeline()
        })?;
        Ok(PipeOperatorKind::If {
            hint,
            cases,
            else_subpipeline,
        })
    }

    /// Parses a set operation, whose span leaves out a trailing comma.
    #[inline(never)]
    fn parse_pipe_set_operation(&mut self, start: Span) -> Result<PipeOperator> {
        let metadata = self.parse_set_operation_metadata()?;
        let mut inputs = vec![self.parse_pipe_set_input(metadata.paren_lookback())?];
        let mut end = self.prev_span();
        while self.eat(TokenKind::Comma) && (self.at(TokenKind::LParen) || self.at(kw::TABLE)) {
            let input = self.parse_pipe_set_input(ParenLookback::Lookahead)?;
            end = input.span();
            inputs.push(input);
        }
        Ok(PipeOperator {
            kind: PipeOperatorKind::SetOperation {
                metadata: Box::new(metadata),
                inputs,
            },
            span: start.to(end),
        })
    }

    fn parse_pipe_set_input(&mut self, lookback: ParenLookback) -> Result<PipeSetInput> {
        if self.at(kw::TABLE) {
            return self.parse_table_clause().map(PipeSetInput::Table);
        }
        if !self.at(TokenKind::LParen) {
            return Err(self.expected_one_of(&["(", "TABLE"]));
        }
        self.reject_plain_table_behind_parens(lookback)?;
        let (query, _) = self.parse_parenthesized_query()?;
        Ok(PipeSetInput::Query(query))
    }

    fn parse_pipe_recursive_union(&mut self) -> Result<PipeOperatorKind> {
        self.bump();
        let metadata = self.parse_set_operation_metadata()?;
        let recursion_depth = self.parse_if(self.at_with_outside_expression(), |p| {
            p.parse_recursion_depth_modifier(DepthLookback::Plain)
        })?;
        let plain_table = if recursion_depth.is_some() {
            self.plain_table_after_depth_modifier()
        } else {
            self.plain_table_behind_parens(metadata.paren_lookback())
        };
        match plain_table {
            None | Some(0) => {}
            Some(1) => {
                return Err(self.error(self.peek_span(1), "Expected \")\" but got keyword TABLE"));
            }
            Some(parens) => return Err(self.unexpected_table_after_parens(parens)),
        }
        let input = self.parse_subquery_or_subpipeline()?;
        let alias = self.parse_optional_alias_with_required_as()?;
        if alias.is_none() && self.at_identifier() {
            return Err(self.error(
                self.span(),
                "The keyword \"AS\" is required before the alias for pipe RECURSIVE UNION",
            ));
        }
        Ok(PipeOperatorKind::RecursiveUnion {
            metadata: Box::new(metadata),
            recursion_depth,
            input,
            alias,
        })
    }

    fn parse_subquery_or_subpipeline(&mut self) -> Result<RecursiveUnionInput> {
        let open = self.span();
        if self.at_nth(1, [TokenKind::PipeOperator, TokenKind::RParen]) {
            return self
                .parse_subpipeline()
                .map(RecursiveUnionInput::Subpipeline);
        }
        let (mut query, close) = self.parse_parenthesized_query()?;
        query.span = open.to(close);
        Ok(RecursiveUnionInput::Query(query))
    }
}
