use crate::BuiltinFunction;
use crate::analyzer::array::ArraySource;
use crate::analyzer::scope::{self, NameList, SharedNames};
use crate::analyzer::{Analyzer, ExprContext, NamedColumn, RangeVariable, Scope, types};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::{Span, ast::JoinType as AstJoinType};
use std::rc::Rc;

const JOIN_ON_CLAUSE: &str = "JOIN ON clause";

struct JoinKind {
    name: &'static str,
    takes_condition: bool,
    resolved: r::JoinType,
}

impl JoinKind {
    fn of(join_type: AstJoinType) -> JoinKind {
        let (name, takes_condition, resolved) = match join_type {
            AstJoinType::Comma => ("comma join", false, r::JoinType::Inner),
            AstJoinType::Cross => ("CROSS JOIN", false, r::JoinType::Inner),
            AstJoinType::Default | AstJoinType::Inner => ("INNER JOIN", true, r::JoinType::Inner),
            AstJoinType::Left => ("LEFT JOIN", true, r::JoinType::Left),
            AstJoinType::Right => ("RIGHT JOIN", true, r::JoinType::Right),
            AstJoinType::Full => ("FULL JOIN", true, r::JoinType::Full),
        };
        JoinKind {
            name,
            takes_condition,
            resolved,
        }
    }
}

impl Analyzer<'_> {
    fn resolve_join_hints(&mut self, join: &ast::Join) -> Result<Vec<r::ResolvedOption>> {
        let mut hints = Vec::new();
        if let Some(keyword) = join.join_hint {
            hints.push(r::ResolvedOption {
                qualifier: None,
                name: "join_type".to_string(),
                value: types::lit(
                    r::Value::String(format!("{}_JOIN", keyword.label())),
                    crate::types::Type::String,
                ),
                assignment_op: r::AssignmentOp::DefaultAssign,
            });
        }
        hints.extend(self.resolve_hint(join.hint.as_ref())?);
        Ok(hints)
    }

    pub(super) fn resolve_table_expr(&mut self, te: &ast::TableExpr) -> Result<(r::Scan, Scope)> {
        self.resolve_table_expr_in(te, true)
    }

    fn resolve_table_expr_in(
        &mut self,
        te: &ast::TableExpr,
        is_leftmost: bool,
    ) -> Result<(r::Scan, Scope)> {
        if lateral_operand(te) {
            return Err(refuse_lateral(te));
        }
        match te {
            ast::TableExpr::Path(tp) => self.resolve_table_path(tp),
            ast::TableExpr::Join(join) => self.resolve_join(join, is_leftmost),
            ast::TableExpr::ParenthesizedJoin(pj) => self.resolve_parenthesized_join(pj),
            ast::TableExpr::Subquery(ts) => self.resolve_table_subquery(ts),
            ast::TableExpr::Tvf(tvf) => self.resolve_tvf_operand(tvf),
            ast::TableExpr::GraphTable(graph) => self.resolve_graph_table_operand(graph),
            ast::TableExpr::GroupRows(gr) => self.reject_group_rows(gr, is_leftmost),
            ast::TableExpr::PipeJoinLhsPlaceholder(_) => {
                unreachable!("a pipe join's left is the pipe input, not a table expression")
            }
        }
    }

    fn resolve_parenthesized_join(
        &mut self,
        join: &ast::ParenthesizedJoin,
    ) -> Result<(r::Scan, Scope)> {
        self.check_postfix_table_operators(false, &join.postfix)?;
        let (scan, scope) = self.resolve_table_expr(&join.join)?;
        self.resolve_postfix_table_operators(&join.postfix, scan, scope)
    }

    #[inline(never)]
    fn resolve_tvf_operand(&mut self, tvf: &ast::Tvf) -> Result<(r::Scan, Scope)> {
        let scope = if super::tvf::calls_graph_expand(tvf) {
            Scope::empty().correlated_by(self.correlation.clone())
        } else {
            Scope::empty()
        };
        let (scan, names) = self.resolve_tvf(tvf, &scope)?;
        if let Some(sample) = tvf.postfix.iter().find_map(|operator| match operator {
            ast::PostfixTableOperator::Sample(sample) => Some(sample),
            ast::PostfixTableOperator::MatchRecognize(_) => None,
        }) {
            return Err(Error::invalid_clause(
                Some(sample.span),
                "TABLESAMPLE from table-valued function calls is not supported",
            ));
        }
        let alias = tvf.alias.as_ref().map(|alias| alias.name.name.clone());
        let scope = aliased_operand_scope(alias, names);
        let (scan, scope) = match tvf.pivot.as_deref() {
            Some(pivot) => self.resolve_pivot_or_unpivot(scan, scope, pivot)?,
            None => (scan, scope),
        };
        self.resolve_postfix_table_operators(&tvf.postfix, scan, scope)
    }

    #[inline(never)]
    fn resolve_graph_table_operand(
        &mut self,
        graph: &ast::GraphTableQuery,
    ) -> Result<(r::Scan, Scope)> {
        let alias = graph.alias.as_ref().map(|alias| alias.name.name.clone());
        let (scan, names) = self.resolve_graph_table_frontier(graph)?;
        Ok((scan, aliased_operand_scope(alias, names)))
    }

    fn reject_group_rows(
        &self,
        gr: &ast::GroupRows,
        is_leftmost: bool,
    ) -> Result<(r::Scan, Scope)> {
        let at = Some(gr.span);
        if !self.group_rows_parent {
            return Err(Error::invalid_clause(
                at,
                "GROUP ROWS is not supported in this (sub)query.",
            ));
        }
        if !is_leftmost {
            return Err(Error::invalid_clause(
                at,
                "GROUP ROWS must be the left-most thing in the FROM clause.",
            ));
        }
        Err(Error::feature_not_enabled(
            at,
            "GROUP ROWS is not supported",
        ))
    }

    fn resolve_table_subquery(&mut self, ts: &ast::TableSubquery) -> Result<(r::Scan, Scope)> {
        self.check_postfix_table_operators(ts.pivot.is_some(), &ts.postfix)?;
        let alias = ts.alias.as_ref().map(|a| a.name.name.clone());
        let query_alias = alias
            .clone()
            .unwrap_or_else(|| self.new_subquery_producer());
        let (scan, namelist) = self.resolve_query(&ts.query, &query_alias)?;
        self.finish_table_subquery(ts, alias, scan, namelist)
    }

    fn finish_table_subquery(
        &mut self,
        ts: &ast::TableSubquery,
        alias: Option<String>,
        mut scan: r::Scan,
        namelist: Vec<NamedColumn>,
    ) -> Result<(r::Scan, Scope)> {
        scan.clear_is_ordered();
        let scope = aliased_operand_scope(alias, namelist);
        let (scan, scope) = match ts.pivot.as_deref() {
            Some(clause) => self.resolve_pivot_or_unpivot(scan, scope, clause),
            None => Ok((scan, scope)),
        }?;
        self.resolve_postfix_table_operators(&ts.postfix, scan, scope)
    }

    fn resolve_join(&mut self, join: &ast::Join, is_leftmost: bool) -> Result<(r::Scan, Scope)> {
        let mut chain = vec![join];
        let leftmost = loop {
            let deepest: &ast::Join = chain[chain.len() - 1];
            match &*deepest.left {
                ast::TableExpr::Join(inner) => chain.push(inner),
                leaf => break leaf,
            }
        };
        let (mut scan, mut scope) = self.resolve_table_expr_in(leftmost, is_leftmost)?;
        for join in chain.iter().rev() {
            (scan, scope) = self.add_join(join, scan, scope)?;
        }
        Ok((scan, scope))
    }

    pub(super) fn add_join(
        &mut self,
        join: &ast::Join,
        mut left_scan: r::Scan,
        left_scope: Scope,
    ) -> Result<(r::Scan, Scope)> {
        if let Some(source) = self.array_operand(&join.right, &left_scope) {
            return self.add_array_scan(join, source, left_scan, left_scope);
        }
        let (mut right_scan, right_scope) = self.resolve_table_expr_in(&join.right, false)?;
        let kind = JoinKind::of(join.join_type);
        refuse_unusable_join_condition(join, &kind)?;

        let (scope, join_expr, full_join_columns) = match &join.condition {
            Some(ast::JoinCondition::On { expr, span }) => {
                let scope =
                    merge_scopes(left_scope, right_scope, &[], alias_location(&join.right))?
                        .correlated_by(self.correlation.clone());
                let expr = self.resolve_on_condition(expr, *span, &kind, &scope)?;
                (scope, expr, Vec::new())
            }
            Some(ast::JoinCondition::Using { columns, span }) => self.join_on_using_columns(
                columns,
                *span,
                &mut left_scan,
                &mut right_scan,
                left_scope,
                right_scope,
                kind.resolved,
            )?,
            None => {
                let scope =
                    merge_scopes(left_scope, right_scope, &[], alias_location(&join.right))?
                        .correlated_by(self.correlation.clone());
                (scope, None, Vec::new())
            }
        };

        let hint_list = self.resolve_join_hints(join)?;

        let column_list = r::SharedColumns::join(&left_scan, &right_scan);
        let scan = r::Scan::Join(Box::new(r::JoinScan {
            hint_list,
            left: r::ScanSpine::new(left_scan),
            right: Box::new(right_scan),
            join_type: kind.resolved,
            join_expr,
            has_using: matches!(join.condition, Some(ast::JoinCondition::Using { .. })),
            column_list,
        }));
        if full_join_columns.is_empty() {
            return Ok((scan, scope));
        }

        Ok((super::wrap_in_project(scan, full_join_columns), scope))
    }

    #[expect(clippy::too_many_arguments)]
    #[inline(never)]
    fn join_on_using_columns(
        &mut self,
        columns: &[ast::Identifier],
        span: Span,
        left_scan: &mut r::Scan,
        right_scan: &mut r::Scan,
        left_scope: Scope,
        right_scope: Scope,
        join_type: r::JoinType,
    ) -> Result<(Scope, Option<r::Expr>, Vec<r::ComputedColumn>)> {
        let using = self.resolve_using(columns, left_scope, right_scope, join_type, span)?;
        take_and_wrap_using_fields(left_scan, using.left_fields);
        take_and_wrap_using_fields(right_scan, using.right_fields);
        Ok((using.scope, Some(using.join_expr), using.full_join_columns))
    }

    fn resolve_using(
        &mut self,
        names: &[ast::Identifier],
        left: Scope,
        right: Scope,
        join_type: r::JoinType,
        using_at: Span,
    ) -> Result<UsingResolution> {
        let mut output = Vec::new();
        let mut full_join_columns = Vec::new();
        let mut left_fields = Vec::new();
        let mut right_fields = Vec::new();
        let mut predicates = Vec::with_capacity(names.len());
        let mut seen = Vec::<String>::new();

        for name in names {
            let lhs = self.materialized_using_column(&left, name, "left", &mut left_fields)?;
            let rhs = self.materialized_using_column(&right, name, "right", &mut right_fields)?;
            let equal = self.using_equality(
                name,
                r::Expr::local_column_ref(lhs.clone()),
                r::Expr::local_column_ref(rhs.clone()),
            )?;
            predicates.push(equal);

            if seen.iter().any(|n| n.eq_ignore_ascii_case(&name.name)) {
                continue;
            }
            seen.push(name.name.clone());

            let column = match join_type {
                r::JoinType::Inner | r::JoinType::Left => lhs,
                r::JoinType::Right => rhs,
                r::JoinType::Full => {
                    let coalesce = super::functions::resolve_builtin_call(
                        super::functions::Call {
                            function: crate::BuiltinFunction::Coalesce,
                            written_name: crate::BuiltinFunction::Coalesce.name(),
                            args: vec![
                                r::Expr::local_column_ref(lhs),
                                r::Expr::local_column_ref(rhs),
                            ],
                            arg_span: &|_| None,
                            span: name.span,
                            env: self.fold_env(),
                            input: super::functions::CallInput::WRITTEN,
                        },
                        r::ErrorMode::DefaultErrorMode,
                    )?;
                    let column =
                        self.new_column_for_expr("$full_join", name.name.clone(), &coalesce);
                    full_join_columns.push(r::ComputedColumn {
                        column: column.clone(),
                        expr: coalesce,
                    });
                    column
                }
            };
            output.push(NamedColumn::explicit(name.name.clone(), column));
        }

        let scope = self.finish_using_scope(left, right, &seen, output, using_at)?;
        let join_expr = self.combine_using_predicates(predicates, names[0].span)?;
        Ok(UsingResolution {
            scope,
            join_expr,
            full_join_columns,
            left_fields,
            right_fields,
        })
    }

    fn finish_using_scope(
        &self,
        left: Scope,
        right: Scope,
        seen: &[String],
        mut output: Vec<NamedColumn>,
        using_at: Span,
    ) -> Result<Scope> {
        for column in left.columns.iter().chain(right.columns.iter()) {
            if !seen
                .iter()
                .any(|name| column.name.eq_ignore_ascii_case(name))
            {
                output.push(scope::exclude_using_fields(column, seen));
            }
        }
        let pseudo_columns = pseudo_columns_not_named_by_using(&left, &right, seen);
        let mut merged = merge_scopes(left, right, seen, using_at)?;
        merged.columns = Rc::new(NameList::new(output));
        merged.pseudo_columns = pseudo_columns;
        Ok(merged.correlated_by(self.correlation.clone()))
    }

    fn combine_using_predicates(&self, mut predicates: Vec<r::Expr>, at: Span) -> Result<r::Expr> {
        if predicates.len() == 1 {
            Ok(predicates.pop().expect("one USING predicate"))
        } else {
            self.resolve_operator(
                BuiltinFunction::InternalAnd,
                predicates,
                &super::functions::no_operand_spans,
                at,
            )
        }
    }

    fn materialized_using_column(
        &mut self,
        scope: &Scope,
        name: &ast::Identifier,
        side: &'static str,
        fields: &mut Vec<r::ComputedColumn>,
    ) -> Result<r::ResolvedColumn> {
        if let Some(field) = fields
            .iter()
            .find(|field| field.column.name.eq_ignore_ascii_case(&name.name))
        {
            return Ok(field.column.clone());
        }
        let (column, field) = self.using_column(scope, name, side)?;
        if let Some(expr) = field {
            fields.push(r::ComputedColumn {
                column: column.clone(),
                expr,
            });
        }
        Ok(column)
    }

    fn using_column(
        &mut self,
        scope: &Scope,
        name: &ast::Identifier,
        side: &'static str,
    ) -> Result<(r::ResolvedColumn, Option<r::Expr>)> {
        if scope
            .local_range_var(&name.name)
            .is_some_and(|range| !range.value_table)
        {
            return Err(Error::invalid_clause_argument(
                Some(name.span),
                format!(
                    "Name {} in USING clause is a table alias, not a column name, on {side} side of join",
                    name.name
                ),
            ));
        }
        match scope.lookup_from_column(&name.name) {
            scope::Lookup::ExplicitColumn(column) | scope::Lookup::ImplicitColumn(column) => {
                Ok((column.clone(), None))
            }
            scope::Lookup::FieldOf(base) => {
                let expr = super::expr::name::get_struct_field(
                    r::Expr::local_column_ref(base.clone()),
                    name,
                )?;
                let producer = if side == "left" {
                    "$join_left"
                } else {
                    "$join_right"
                };
                let column = self.new_column_for_expr(producer, name.name.clone(), &expr);
                Ok((column, Some(expr)))
            }
            scope::Lookup::Ambiguous => Err(Error::name_ambiguous(
                Some(name.span),
                format!(
                    "Column {} in USING clause is ambiguous on {side} side of join",
                    name.name
                ),
            )),
            scope::Lookup::NotFound => Err(Error::name_not_found(
                Some(name.span),
                format!(
                    "Column {} in USING clause not found on {side} side of join",
                    name.name
                ),
            )),
            scope::Lookup::AccessError(_) => {
                unreachable!("a FROM operand cannot carry select-alias access errors")
            }
        }
    }

    fn using_equality(
        &self,
        name: &ast::Identifier,
        lhs: r::Expr,
        rhs: r::Expr,
    ) -> Result<r::Expr> {
        let lhs_ty = lhs.ty().clone();
        let rhs_ty = rhs.ty().clone();
        match self.resolve_operator(
            BuiltinFunction::InternalEqual,
            vec![lhs, rhs],
            &super::functions::no_operand_spans,
            name.span,
        ) {
            Ok(equal) => Ok(equal),
            Err(error @ Error::Unsupported { .. }) => Err(error),
            Err(_) if lhs_ty.equivalent(&rhs_ty) => Err(Error::type_mismatch(
                Some(name.span),
                format!(
                    "Column '{}' in USING has types that do not support equality comparison: {}",
                    to_identifier_literal(&name.name),
                    lhs_ty.short_type_name()
                ),
            )),
            Err(_) => Err(Error::type_mismatch(
                Some(name.span),
                format!(
                    "Column '{}' in USING has incompatible types that cannot be directly compared \
                     using equality on either side of the join: {} and {}",
                    to_identifier_literal(&name.name),
                    lhs_ty.short_type_name(),
                    rhs_ty.short_type_name()
                ),
            )),
        }
    }

    pub(super) fn resolve_array_using(
        &mut self,
        names: &[ast::Identifier],
        using_at: Span,
        left: Scope,
        right: Scope,
    ) -> Result<(Scope, r::Expr, Vec<r::ComputedColumn>)> {
        let mut left_fields = Vec::new();
        let mut predicates = Vec::with_capacity(names.len());
        let mut output = Vec::new();
        let mut seen = Vec::<String>::new();

        for name in names {
            let lhs = self.materialized_using_column(&left, name, "left", &mut left_fields)?;
            let (rhs_column, rhs_field) = self.using_column(&right, name, "right")?;
            let rhs = rhs_field.unwrap_or_else(|| r::Expr::local_column_ref(rhs_column));
            let equal = self.using_equality(name, r::Expr::local_column_ref(lhs.clone()), rhs)?;
            predicates.push(equal);
            if !seen.iter().any(|old| old.eq_ignore_ascii_case(&name.name)) {
                seen.push(name.name.clone());
                output.push(NamedColumn::explicit(name.name.as_str(), lhs));
            }
        }
        let scope = self.finish_using_scope(left, right, &seen, output, using_at)?;
        let predicate = self.combine_using_predicates(predicates, names[0].span)?;
        Ok((scope, predicate, left_fields))
    }

    fn add_array_scan(
        &mut self,
        join: &ast::Join,
        source: ArraySource<'_>,
        left_scan: r::Scan,
        left_scope: Scope,
    ) -> Result<(r::Scan, Scope)> {
        let at = Some(join.right.span());
        let outer_kind = match join.join_type {
            AstJoinType::Right => Some("RIGHT JOIN"),
            AstJoinType::Full => Some("FULL JOIN"),
            _ => None,
        };
        if let Some(kind) = outer_kind {
            return Err(Error::invalid_clause(
                at,
                format!(
                    "Array scan is not allowed with {kind}: {}",
                    source.error_label()
                ),
            ));
        }
        if join.natural {
            return Err(Error::invalid_clause(
                at,
                format!(
                    "Array scan is not allowed with NATURAL JOIN: {}",
                    source.error_label()
                ),
            ));
        }
        let hint_list = self.resolve_join_hints(join)?;
        let on = match &join.condition {
            Some(ast::JoinCondition::On { expr, span }) => Some((expr, *span)),
            Some(ast::JoinCondition::Using { .. }) => None,
            None => None,
        };
        let using = match &join.condition {
            Some(ast::JoinCondition::Using { columns, span }) => Some((columns.as_slice(), *span)),
            _ => None,
        };
        let outer = left_scope.clone().correlated_by(self.correlation.clone());
        let ast::TableExpr::Path(tp) = &join.right else {
            unreachable!("an array operand is always a table path expression")
        };
        self.resolve_array_scan(
            tp,
            source,
            Some(crate::analyzer::array::ArrayJoin {
                input: (left_scan, left_scope),
                on,
                using,
                is_outer: join.join_type == AstJoinType::Left,
                hint_list,
            }),
            &outer,
        )
    }

    fn resolve_on_condition(
        &mut self,
        expr: &ast::Expr,
        span: Span,
        kind: &JoinKind,
        scope: &Scope,
    ) -> Result<Option<r::Expr>> {
        if !kind.takes_condition {
            return Err(Error::invalid_clause(
                Some(span),
                format!("ON clause cannot be used with {}", kind.name),
            ));
        }
        let resolved = self.in_context(ExprContext::clause(JOIN_ON_CLAUSE), |analyzer| {
            analyzer.resolve_expr(expr, scope)
        })?;
        let resolved = self.coerce_to_bool(resolved, JOIN_ON_CLAUSE, expr.span())?;
        Ok(Some(resolved))
    }
}

struct UsingResolution {
    scope: Scope,
    join_expr: r::Expr,
    full_join_columns: Vec<r::ComputedColumn>,
    left_fields: Vec<r::ComputedColumn>,
    right_fields: Vec<r::ComputedColumn>,
}

fn take_and_wrap_using_fields(scan: &mut r::Scan, fields: Vec<r::ComputedColumn>) {
    if fields.is_empty() {
        return;
    }
    let taken = std::mem::replace(scan, r::Scan::SingleRow);
    *scan = super::wrap_in_project(taken, fields);
}

#[inline(never)]
fn refuse_unusable_join_condition(join: &ast::Join, kind: &JoinKind) -> Result<()> {
    if join.natural {
        return Err(Error::invalid_clause(
            Some(join.op_loc),
            if kind.takes_condition {
                "Natural join not supported".to_string()
            } else {
                format!("NATURAL cannot be used with {}", kind.name)
            },
        ));
    }
    match &join.condition {
        Some(ast::JoinCondition::Using { span, .. }) if !kind.takes_condition => {
            Err(Error::invalid_clause(
                Some(*span),
                format!("USING clause cannot be used with {}", kind.name),
            ))
        }
        None if kind.takes_condition => Err(Error::invalid_clause(
            Some(join.op_loc),
            format!(
                "{} must have an immediately following ON or USING clause",
                kind.name
            ),
        )),
        _ => Ok(()),
    }
}

#[inline(never)]
fn refuse_lateral(te: &ast::TableExpr) -> Error {
    Error::analysis_of(
        AnalysisKind::FeatureNotEnabled,
        Some(te.span()),
        "LATERAL join is not supported",
    )
}

fn lateral_operand(te: &ast::TableExpr) -> bool {
    match te {
        ast::TableExpr::Subquery(ts) => ts.is_lateral,
        ast::TableExpr::Tvf(t) => t.is_lateral,
        _ => false,
    }
}

fn merge_scopes(
    left: Scope,
    right: Scope,
    range_vars_hidden_by_using: &[String],
    at: Span,
) -> Result<Scope> {
    let hidden = |name: &str| {
        range_vars_hidden_by_using
            .iter()
            .any(|key| key.eq_ignore_ascii_case(name))
    };
    let mut scope = left;
    if range_vars_hidden_by_using
        .iter()
        .any(|name| scope.range_vars.lookup(name).is_some())
    {
        Rc::make_mut(&mut scope.range_vars).retain(|rv| !hidden(&rv.name));
    }
    for range_var in Rc::unwrap_or_clone(right.range_vars) {
        if hidden(&range_var.name) {
            continue;
        }
        if scope.local_range_var(&range_var.name).is_some() {
            return Err(Error::duplicate_name(
                Some(at),
                format!(
                    "Duplicate table alias {} in the same FROM clause",
                    range_var.name
                ),
            ));
        }
        Rc::make_mut(&mut scope.range_vars).push(range_var);
    }
    Rc::make_mut(&mut scope.columns).extend(right.columns.iter().cloned());
    if !right.pseudo_columns.is_empty() {
        Rc::make_mut(&mut scope.pseudo_columns).extend(right.pseudo_columns.iter().cloned());
    }
    Ok(scope)
}

fn pseudo_columns_not_named_by_using(
    left: &Scope,
    right: &Scope,
    using_keys: &[String],
) -> SharedNames {
    scope::shared_names(
        left.pseudo_columns
            .iter()
            .chain(right.pseudo_columns.iter())
            .filter(|column| {
                !using_keys
                    .iter()
                    .any(|key| column.name.eq_ignore_ascii_case(key))
            })
            .cloned()
            .collect(),
    )
}

fn alias_location(te: &ast::TableExpr) -> Span {
    match te {
        ast::TableExpr::Path(tp) => tp.alias.as_ref().map_or(tp.span, |a| a.name.span),
        ast::TableExpr::Tvf(t) => t.alias.as_ref().map_or(t.span, |a| a.name.span),
        ast::TableExpr::Subquery(s) => s.alias.as_ref().map_or(s.span, |a| a.name.span),
        ast::TableExpr::GroupRows(g) => g.alias.as_ref().map_or(g.span, |a| a.name.span),
        ast::TableExpr::ParenthesizedJoin(_)
        | ast::TableExpr::Join(_)
        | ast::TableExpr::GraphTable(_)
        | ast::TableExpr::PipeJoinLhsPlaceholder(_) => te.span(),
    }
}

pub(super) fn aliased_operand_scope(alias: Option<String>, columns: Vec<NamedColumn>) -> Scope {
    match alias {
        Some(alias) => operand_scope(alias, columns, Vec::new()),
        None => super::pipe::input_scope(columns),
    }
}

pub(super) fn operand_scope(
    name: String,
    mut columns: Vec<NamedColumn>,
    pseudo_columns: Vec<NamedColumn>,
) -> Scope {
    let value_table = super::select_as::is_value_table(&columns);
    if value_table {
        let [only] = &mut columns[..] else {
            unreachable!("a value table namelist is exactly one value table column")
        };
        only.name = name.as_str().into();
    }
    let columns: SharedNames = Rc::new(NameList::new(columns));
    let pseudo_columns = scope::shared_names(pseudo_columns);
    Scope {
        range_vars: Rc::new(
            vec![RangeVariable {
                name,
                columns: Rc::clone(&columns),
                pseudo_columns: Rc::clone(&pseudo_columns),
                value_table,
                pattern_variable: false,
            }]
            .into(),
        ),
        columns,
        pseudo_columns,
        ..Scope::empty()
    }
}
