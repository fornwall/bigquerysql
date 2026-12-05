use super::Parser;
use super::list::list_span;
use super::lookahead::ParenLookback;
use super::query::{DepthLookback, OrderingItemKind};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::expected::Expectation;
use crate::parser::select::SelectionList;

macro_rules! pipe_wrapper_productions {
    (@value plain $parser:ident $start:ident $call:ident ($($arg:expr),*)) => {
        $parser.$call($($arg),*)?
    };
    (@value boxed $parser:ident $start:ident $call:ident ($($arg:expr),*)) => {
        Box::new($parser.$call($($arg),*)?)
    };
    (@value boxed_from_start $parser:ident $start:ident $call:ident ()) => {
        Box::new($parser.$call($start)?)
    };
    ($($name:ident => $kind:ident = $mode:tt $call:ident ($($arg:expr),*);)*) => {
        impl Parser<'_> {
            $(
                #[inline(never)]
                fn $name(&mut self, start: Span) -> Result<PipeOperator> {
                    let kind = PipeOperatorKind::$kind(pipe_wrapper_productions!(
                        @value $mode self start $call ($($arg),*)
                    ));
                    Ok(self.pipe_op(start, kind))
                }
            )*
        }
    };
}

pipe_wrapper_productions! {
    parse_pipe_where => Where = plain parse_where_clause();
    parse_pipe_select => Select = plain parse_select_clause_with_window();
    parse_pipe_limit_offset => LimitOffset = plain parse_limit_offset();
    parse_pipe_order_by => OrderBy = plain parse_order_by_clause_of(true, OrderingItemKind::Plain);
    parse_pipe_tablesample => Tablesample = boxed parse_sample_clause();
    parse_pipe_match_recognize => MatchRecognize = boxed parse_match_recognize_clause();
    parse_pipe_finish => Finish = plain parse_optional_hint();
    parse_pipe_pivot => Pivot = boxed parse_pivot_clause();
    parse_pipe_unpivot => Unpivot = boxed parse_unpivot_clause();
    parse_pipe_insert => Insert = boxed parse_insert_statement_in_pipe();
    parse_pipe_join_operator => Join = boxed_from_start parse_pipe_join();
    parse_pipe_call => Call = boxed parse_pipe_call_tvf();
}

impl Parser<'_> {
    pub(super) fn parse_pipe_operators(&mut self) -> Result<Vec<PipeOperator>> {
        let mut ops = Vec::new();
        while self.at_pipe_operator() {
            ops.push(self.parse_pipe_operator()?);
        }
        Ok(ops)
    }

    fn parse_pipe_operator(&mut self) -> Result<PipeOperator> {
        let start = self.bump();

        if self.at_reserved(kw!("where")) {
            return self.parse_pipe_where(start);
        }
        if self.at_reserved(kw!("select")) {
            return self.parse_pipe_select(start);
        }
        if self.at_reserved(kw!("limit")) {
            return self.parse_pipe_limit_offset(start);
        }
        if self.at_reserved(kw!("order")) {
            return self.parse_pipe_order_by(start);
        }
        if self.eat_reserved(kw!("distinct")) {
            return Ok(self.pipe_op(start, PipeOperatorKind::Distinct));
        }
        if self.eat_reserved(kw!("as")) {
            return self.parse_pipe_as(start);
        }
        if self.at_reserved(kw!("set")) {
            return self.parse_pipe_set(start);
        }
        if self.at_reserved(kw!("window")) {
            return self.parse_pipe_window(start);
        }
        if self.at_reserved(kw!("tablesample")) {
            return self.parse_pipe_tablesample(start);
        }
        if self.at_match_recognize() {
            return self.parse_pipe_match_recognize(start);
        }
        if self.at_reserved(kw!("group")) {
            return Err(self.error(
                self.span(),
                "GROUP BY should be part of a pipe AGGREGATE operator, \
                 without a leading pipe symbol",
            ));
        }
        if self.at_reserved(kw!("else")) {
            return Err(self.error(
                self.span(),
                "ELSE should be part of a pipe IF, without a leading pipe symbol",
            ));
        }

        if self.at_unreserved(kw!("aggregate")) {
            return self.parse_pipe_aggregate(start);
        }
        if self.at_unreserved(kw!("extend")) {
            return self.parse_pipe_extend(start);
        }
        if self.at_unreserved(kw!("drop")) {
            return self.parse_pipe_drop(start);
        }
        if self.at_unreserved(kw!("rename")) {
            return self.parse_pipe_rename(start);
        }
        if self.at_unreserved(kw!("assert")) {
            return self.parse_pipe_assert(start);
        }
        if self.eat_unreserved(kw!("describe")) {
            return Ok(self.pipe_op(start, PipeOperatorKind::Describe));
        }
        if self.eat_unreserved(kw!("static_describe")) {
            return Ok(self.pipe_op(start, PipeOperatorKind::StaticDescribe));
        }
        if self.eat_unreserved(kw!("finish")) {
            return self.parse_pipe_finish(start);
        }
        if self.at_unreserved(kw!("pivot")) {
            return self.parse_pipe_pivot(start);
        }
        if self.at_unreserved(kw!("unpivot")) {
            return self.parse_pipe_unpivot(start);
        }
        if self.at_unreserved(kw!("elseif")) {
            return Err(self.error(
                self.span(),
                "ELSEIF should be part of a pipe IF, without a leading pipe symbol",
            ));
        }
        if self.at_unreserved(kw!("export")) {
            return self.parse_pipe_export_data(start);
        }
        if self.at_with_outside_expression() {
            return self.parse_pipe_with(start);
        }
        if self.at_reserved(kw!("create")) {
            return self.parse_pipe_create_table(start);
        }
        if self.at_unreserved(kw!("insert")) {
            return self.parse_pipe_insert(start);
        }
        if self.at_unreserved(kw!("log")) {
            return self.parse_pipe_log(start);
        }
        if self.at_unreserved(kw!("fork")) {
            return self.parse_pipe_fork(start);
        }
        if self.at_unreserved(kw!("tee")) {
            return self.parse_pipe_tee(start);
        }
        if self.at_reserved(kw!("if")) {
            return self.parse_pipe_if(start);
        }
        if self.at_reserved(kw!("recursive")) {
            return self.parse_pipe_recursive_union(start);
        }
        if self.set_operation_starts_at(0) {
            return self.parse_pipe_set_operation(start);
        }
        if self.at_join_start() {
            return self.parse_pipe_join_operator(start);
        }
        if self.eat_unreserved(kw!("call")) {
            return self.parse_pipe_call(start);
        }
        Err(self.expected_kw("join"))
    }

    #[inline(never)]
    fn parse_pipe_as(&mut self, start: Span) -> Result<PipeOperator> {
        let name = self.parse_identifier()?;
        let alias = Alias {
            span: name.span,
            name,
        };
        Ok(self.pipe_op(start, PipeOperatorKind::As(alias)))
    }

    fn pipe_op(&self, start: Span, kind: PipeOperatorKind) -> PipeOperator {
        PipeOperator {
            kind,
            span: start.to(self.prev_span()),
        }
    }

    #[inline(never)]
    fn parse_pipe_export_data(&mut self, start: Span) -> Result<PipeOperator> {
        let export_kw = self.bump();
        if !self.at_unreserved(kw!("data")) {
            return Err(self.expected_kw("data"));
        }
        let export = self.parse_export_data_no_query(export_kw)?;
        if self.at_reserved(kw!("as")) {
            return Err(self.error(self.span(), "AS query is not allowed on pipe EXPORT DATA"));
        }
        Ok(self.pipe_op(start, PipeOperatorKind::ExportData(Box::new(export))))
    }

    #[inline(never)]
    fn parse_pipe_with(&mut self, start: Span) -> Result<PipeOperator> {
        let with_clause = self.parse_with_clause()?;
        self.eat_token(&TokenKind::Comma);
        Ok(self.pipe_op(start, PipeOperatorKind::With(Box::new(with_clause))))
    }

    #[inline(never)]
    fn parse_pipe_create_table(&mut self, start: Span) -> Result<PipeOperator> {
        let (create_kw, is_or_replace, scope, _) = self.parse_create_head()?;

        self.expect_unreserved(kw!("table"))?;
        if self.at_unreserved(kw!("function")) {
            return Err(self.error(self.span(), "Unexpected \"FUNCTION\""));
        }

        let create = self.parse_create_table_prefix(create_kw, scope, is_or_replace)?;
        if self.at_reserved(kw!("as")) {
            return Err(self.error(self.span(), "AS query is not allowed on pipe CREATE TABLE"));
        }
        Ok(self.pipe_op(start, PipeOperatorKind::CreateTable(Box::new(create))))
    }

    fn parse_select_clause_with_window(&mut self) -> Result<Box<Select>> {
        let mut select = self.parse_select_clause()?;
        self.parse_opt_window_clause_with_trailing_comma(&mut select)?;
        Ok(select)
    }

    fn parse_opt_window_clause_with_trailing_comma(&mut self, select: &mut Select) -> Result<()> {
        if self.at_reserved(kw!("window")) {
            select.window_clause = Some(self.parse_window_clause_of(true)?);
            select.span = select.span.to(self.prev_span());
        }
        Ok(())
    }

    fn pipe_selection_select(&mut self, keyword: Span, kind: SelectionList) -> Result<Select> {
        let (select_list, select_list_span) =
            if kind == SelectionList::PipeWithOrder && !self.at_select_column_start(kind) {
                (Vec::new(), self.empty_span_after_prev())
            } else {
                self.parse_selection_list(kind)?
            };
        Ok(Select::over_list(
            select_list,
            select_list_span,
            keyword.to(self.prev_span()),
        ))
    }

    #[inline(never)]
    fn parse_pipe_extend(&mut self, start: Span) -> Result<PipeOperator> {
        let extend = self.bump();
        let mut select = self.pipe_selection_select(extend, SelectionList::Pipe)?;
        self.parse_opt_window_clause_with_trailing_comma(&mut select)?;
        Ok(self.pipe_op(start, PipeOperatorKind::Extend(Box::new(select))))
    }

    #[inline(never)]
    fn parse_pipe_aggregate(&mut self, start: Span) -> Result<PipeOperator> {
        let aggregate = self.bump();
        let with_modifier =
            self.parse_if(self.at_with_outside_expression(), Self::parse_with_modifier)?;
        let mut select = self.pipe_selection_select(aggregate, SelectionList::PipeWithOrder)?;
        if self.at_reserved(kw!("group")) {
            select.group_by = Some(self.parse_group_by_clause_in_pipe()?);
            select.span = select.span.to(self.prev_span());
        }
        Ok(self.pipe_op(
            start,
            PipeOperatorKind::Aggregate {
                with_modifier,
                select: Box::new(select),
            },
        ))
    }

    #[inline(never)]
    fn parse_pipe_window(&mut self, start: Span) -> Result<PipeOperator> {
        let window = self.bump();
        let select = self.pipe_selection_select(window, SelectionList::Pipe)?;
        Ok(self.pipe_op(start, PipeOperatorKind::Window(Box::new(select))))
    }

    #[inline(never)]
    fn parse_pipe_drop(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let item = p.parse_identifier_or_unpack()?;
                if let IdentifierOrUnpack::Identifier(id) = &item
                    && p.at_token(&TokenKind::Dot)
                {
                    return Err(p.error(
                        id.span,
                        "Pipe DROP can only drop columns by name alone; \
                     Dropping columns under table aliases or fields under paths \
                     is not supported",
                    ));
                }
                Ok(item)
            },
            Self::at_identifier_or_unpack,
        )?;
        let span = list_span(&items, IdentifierOrUnpack::span);
        Ok(self.pipe_op(start, PipeOperatorKind::Drop(PipeDropList { items, span })))
    }

    #[inline(never)]
    fn parse_pipe_set(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let name = p.parse_identifier()?;
                if p.at_token(&TokenKind::Dot) {
                    return Err(p.error(
                        name.span,
                        "Pipe SET can only update columns by column name alone; \
                     Setting columns under table aliases or fields under paths \
                     is not supported",
                    ));
                }
                if !p.at_token(&TokenKind::Eq) {
                    return Err(p.expected_dot_or(Expectation::Token("=")));
                }
                p.bump();
                let value = p.parse_expr(0)?;
                Ok(PipeSetItem {
                    span: name.span.to(value.span()),
                    name,
                    value,
                })
            },
            Self::at_identifier,
        )?;
        Ok(self.pipe_op(start, PipeOperatorKind::Set(items)))
    }

    #[inline(never)]
    fn parse_pipe_rename(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let (items, _) = self.comma_separated_with_trailing_comma(
            |p| {
                let old_name = p.parse_identifier()?;
                if p.at_token(&TokenKind::Dot) {
                    return Err(p.error(
                        old_name.span,
                        "Pipe RENAME can only rename columns by name alone; \
                     Renaming columns under table aliases or fields under paths \
                     is not supported",
                    ));
                }
                p.eat_reserved(kw!("as"));
                let new_name = p.parse_identifier()?;
                Ok(PipeRenameItem {
                    span: old_name.span.to(new_name.span),
                    old_name,
                    new_name,
                })
            },
            Self::at_identifier,
        )?;
        let span = start.to(list_span(&items, |i| i.span));
        Ok(PipeOperator {
            kind: PipeOperatorKind::Rename(items),
            span,
        })
    }

    #[inline(never)]
    fn parse_pipe_assert(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let (exprs, _) = self.comma_separated_with_trailing_comma(
            |p| p.parse_expr(0),
            |p| p.at_expression_start(0),
        )?;
        Ok(self.pipe_op(start, PipeOperatorKind::Assert(exprs)))
    }

    fn at_identifier_or_unpack(&self) -> bool {
        self.at_identifier() || self.at_token(&TokenKind::DoubleStar)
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
            let start = p.expect_token(&TokenKind::LParen)?;
            p.reject_subpipeline_prefix()?;
            let operators = p.parse_pipe_operators()?;
            let end = p.expect_token(&TokenKind::RParen)?;
            Ok(Subpipeline {
                operators,
                span: start.to(end),
            })
        })
    }

    fn reject_subpipeline_prefix(&self) -> Result<()> {
        if self.at_reserved(kw!("select"))
            || self.at_reserved(kw!("from"))
            || self.at_with_outside_expression()
        {
            return Err(self.error(
                self.span(),
                "Expected subpipeline starting with |>, not a subquery",
            ));
        }
        if self.at_identifier()
            || self.at_reserved(kw!("where"))
            || self.at_reserved(kw!("limit"))
            || self.at_reserved(kw!("join"))
            || self.at_reserved(kw!("order"))
            || self.at_reserved(kw!("group"))
            || self.at_lparen()
        {
            return Err(self.error(self.span(), "Expected subpipeline starting with |>"));
        }
        Ok(())
    }

    #[inline(never)]
    fn parse_pipe_log(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let hint = self.parse_optional_hint()?;
        let subpipeline = self.parse_if(self.at_lparen(), Self::parse_subpipeline)?;
        Ok(self.pipe_op(start, PipeOperatorKind::Log { hint, subpipeline }))
    }

    #[inline(never)]
    fn parse_pipe_fork(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let hint = self.parse_optional_hint()?;
        self.require_subpipeline_start(hint.is_some())?;
        let subpipelines = self.subpipeline_list()?;
        Ok(self.pipe_op(start, PipeOperatorKind::Fork { hint, subpipelines }))
    }

    #[inline(never)]
    fn parse_pipe_tee(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let hint = self.parse_optional_hint()?;
        let subpipelines = if self.at_lparen() {
            self.subpipeline_list()?
        } else {
            Vec::new()
        };
        Ok(self.pipe_op(start, PipeOperatorKind::Tee { hint, subpipelines }))
    }

    fn subpipeline_list(&mut self) -> Result<Vec<Subpipeline>> {
        let (subpipelines, _) =
            self.comma_separated_with_trailing_comma(Self::parse_subpipeline, Self::at_lparen)?;
        Ok(subpipelines)
    }

    fn require_subpipeline_start(&self, wrote_hint: bool) -> Result<()> {
        if self.at_lparen() {
            return Ok(());
        }
        if wrote_hint {
            return Err(self.expected_one_of(&[Expectation::Token("(")]));
        }
        Err(self.expected_one_of(&[Expectation::Token("("), Expectation::Hint]))
    }

    #[inline(never)]
    fn parse_pipe_if(&mut self, start: Span) -> Result<PipeOperator> {
        let if_kw = self.bump();
        let hint = self.parse_optional_hint()?;
        let mut cases = vec![self.parse_pipe_if_case(if_kw)?];
        let mut else_subpipeline = None;
        loop {
            if let Some(elseif) = self.eat_unreserved_span(kw!("elseif")) {
                cases.push(self.parse_pipe_if_case(elseif)?);
                continue;
            }
            if let Some(else_kw) = self.eat_reserved_span(kw!("else")) {
                if self.at_reserved(kw!("if")) {
                    return Err(self.error(else_kw, "Unexpected ELSE IF; Expected ELSEIF"));
                }
                if !self.at_lparen() {
                    return Err(self
                        .expected_one_of(&[Expectation::Token("("), Expectation::Keyword("if")]));
                }
                else_subpipeline = Some(self.parse_subpipeline()?);
            }
            break;
        }
        Ok(self.pipe_op(
            start,
            PipeOperatorKind::If {
                hint,
                cases,
                else_subpipeline,
            },
        ))
    }

    #[inline(never)]
    fn parse_pipe_set_operation(&mut self, start: Span) -> Result<PipeOperator> {
        let metadata = self.parse_set_operation_metadata()?;
        let mut inputs = vec![self.parse_pipe_set_input(Self::metadata_paren_lookback(&metadata))?];
        let mut end = self.prev_span();
        while self.eat_token(&TokenKind::Comma) {
            if !self.at_pipe_set_input() {
                break;
            }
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

    fn at_pipe_set_input(&self) -> bool {
        self.at_lparen() || self.at_unreserved(kw!("table"))
    }

    fn parse_pipe_set_input(&mut self, lookback: ParenLookback) -> Result<PipeSetInput> {
        if self.at_unreserved(kw!("table")) {
            return Ok(PipeSetInput::Table(self.parse_table_clause()?));
        }
        if !self.at_lparen() {
            return Err(
                self.expected_one_of(&[Expectation::Token("("), Expectation::Keyword("table")])
            );
        }
        self.reject_plain_table_behind_parens(lookback)?;
        let (query, _) = self.parse_parenthesized_query()?;
        Ok(PipeSetInput::Query(query))
    }

    #[inline(never)]
    fn parse_pipe_recursive_union(&mut self, start: Span) -> Result<PipeOperator> {
        self.bump();
        let metadata = self.parse_set_operation_metadata()?;
        let recursion_depth = self.parse_if(self.at_with_outside_expression(), |p| {
            p.parse_recursion_depth_modifier(DepthLookback::Plain)
        })?;
        let plain_table = if recursion_depth.is_some() {
            self.plain_table_after_depth_modifier()
        } else {
            self.plain_table_behind_parens(0, Self::metadata_paren_lookback(&metadata))
        };
        match plain_table {
            None | Some(0) => {}
            Some(1) => {
                return Err(self.error(self.peek_span(1), "Expected \")\" but got keyword TABLE"));
            }
            Some(parens) => {
                return Err(self.unexpected_table_after_parens(parens));
            }
        }
        let input = self.parse_subquery_or_subpipeline()?;
        let mut end = self.prev_span();

        let alias = self.parse_optional_alias_with_required_as()?;
        if let Some(alias) = &alias {
            end = alias.span;
        } else if self.at_identifier() {
            return Err(self.error(
                self.span(),
                "The keyword \"AS\" is required before the alias for pipe RECURSIVE UNION",
            ));
        }

        Ok(PipeOperator {
            kind: PipeOperatorKind::RecursiveUnion {
                metadata: Box::new(metadata),
                recursion_depth,
                input,
                alias,
            },
            span: start.to(end),
        })
    }

    fn parse_subquery_or_subpipeline(&mut self) -> Result<RecursiveUnionInput> {
        if !self.at_lparen() {
            return Err(self.expected_one_of(&[Expectation::Token("(")]));
        }
        if matches!(
            self.peek_kind(1),
            Some(TokenKind::PipeOperator | TokenKind::RParen)
        ) {
            return Ok(RecursiveUnionInput::Subpipeline(self.parse_subpipeline()?));
        }
        let open = self.span();
        let (mut query, close) = self.parse_parenthesized_query()?;
        query.span = open.to(close);
        Ok(RecursiveUnionInput::Query(query))
    }

    fn parse_pipe_if_case(&mut self, keyword: Span) -> Result<PipeIfCase> {
        let condition = self.parse_expr(0)?;
        self.expect_reserved(kw!("then"))?;
        let subpipeline = self.parse_subpipeline()?;
        Ok(PipeIfCase {
            span: keyword.to(subpipeline.span),
            condition,
            subpipeline,
        })
    }
}

#[cfg(test)]
mod tests {
    const OPERATOR_PRODUCTION: &str = "(&mut self, start: Span) -> Result<PipeOperator> {";
    const MACRO_INVOCATION: &str = "pipe_wrapper_productions! {";
    const MACRO_PRODUCTION_NAME: &str = "$name";
    const PRODUCTIONS_WHEN_LAST_MEASURED: usize = 29;

    #[test]
    fn every_pipe_operator_production_is_outlined() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("parser")
            .join("pipe.rs");
        let source = std::fs::read_to_string(&path).expect("this crate's own source is readable");
        let shipped = source
            .split("#[cfg(test)]")
            .next()
            .expect("splitting a string always yields a first part");
        let lines: Vec<&str> = shipped.lines().collect();
        let mut inlined = Vec::new();
        let mut hand_written = 0;
        let mut macro_arm_is_outlined = false;
        for (index, line) in lines.iter().enumerate() {
            let Some(tail) = line.trim_start().strip_prefix("fn ") else {
                continue;
            };
            if !line.ends_with(OPERATOR_PRODUCTION) {
                continue;
            }
            let name = tail.split('(').next().unwrap_or(tail);
            let outlined = index
                .checked_sub(1)
                .is_some_and(|previous| lines[previous].trim() == "#[inline(never)]");
            if name == MACRO_PRODUCTION_NAME {
                macro_arm_is_outlined = outlined;
            } else {
                hand_written += 1;
                if !outlined {
                    inlined.push(name.to_string());
                }
            }
        }
        let generated: Vec<&str> = shipped
            .split_once(MACRO_INVOCATION)
            .and_then(|(_, rest)| rest.split_once("\n}"))
            .map_or_default(|(block, _)| block)
            .lines()
            .filter_map(|line| line.trim_start().split_once(" =>"))
            .map(|(name, _)| name)
            .collect();
        if !macro_arm_is_outlined {
            inlined.extend(generated.iter().map(|name| (*name).to_string()));
        }
        assert!(
            inlined.is_empty(),
            "a subpipeline recurses back into parse_pipe_operators, so parse_pipe_operator's \
             frame stays live across every level the recursion guard admits. Inlined into that \
             frame, each operator production charges its own locals to it, and the sum is paid \
             again at every level: at the deepest nesting the guard admits, a fork chain needed \
             1_970_176 bytes with these inlined and 380_928 with them outlined -- 15_513 against \
             2_999 bytes per recursion charge (minimum surviving stack bisected on \
             std::thread::Builder::stack_size, this workspace's dev profile, 2026-08-21). These \
             productions are missing the attribute: {inlined:?}"
        );
        let found = hand_written + generated.len();
        assert!(
            found >= PRODUCTIONS_WHEN_LAST_MEASURED,
            "this scan reads its own source, so a production whose spelling it stops recognising \
             leaves no failure behind: the outlining assertion above is satisfied by an empty \
             scan. {found} productions matched against {PRODUCTIONS_WHEN_LAST_MEASURED} when the \
             stack charge was measured, so a spelling has gone unchecked"
        );
    }
}
