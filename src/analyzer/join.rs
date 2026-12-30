use crate::analyzer::array::{ArrayInput, ArraySource};
use crate::analyzer::functions::ArgumentSpans;
use crate::analyzer::index::Names;
use crate::analyzer::scope::{self, no_columns, shared_names};
use crate::analyzer::{Analyzer, NamedColumn, Scope};
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::error::{Error, Result};
use crate::function::BuiltinFunction;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::{Span, ast::JoinType as AstJoinType};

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

/// PIVOT or UNPIVOT and the other operators written after a table.
fn operators_of(
    table: &ast::TableExpr,
) -> (Option<&ast::PivotOrUnpivot>, &[ast::PostfixTableOperator]) {
    match table {
        ast::TableExpr::Path(path) => (path.pivot.as_deref(), &path.postfix),
        ast::TableExpr::Subquery(subquery) => (subquery.pivot.as_deref(), &subquery.postfix),
        ast::TableExpr::Tvf(tvf) => (tvf.pivot.as_deref(), &tvf.postfix),
        ast::TableExpr::ParenthesizedJoin(join) => (None, &join.postfix),
        ast::TableExpr::GraphTable(graph) => (None, &graph.postfix),
        ast::TableExpr::GroupRows(_)
        | ast::TableExpr::Join(_)
        | ast::TableExpr::PipeJoinLhsPlaceholder { .. } => (None, &[]),
    }
}

impl Analyzer<'_> {
    fn resolve_join_hints(&mut self, join: &ast::Join) -> Result<Vec<r::ResolvedOption>> {
        let mut hints = Vec::new();
        if let Some(keyword) = join.join_hint {
            hints.push(r::ResolvedOption {
                qualifier: None,
                name: "join_type".to_string(),
                value: r::Expr::literal(
                    r::Value::String(format!("{}_JOIN", keyword.label())),
                    crate::types::Type::String,
                ),
                assignment_op: ast::AssignmentOp::Assign,
            });
        }
        hints.extend(self.resolve_hint(join.hint.as_ref())?);
        Ok(hints)
    }

    pub(super) fn resolve_table_expr(&mut self, te: &ast::TableExpr) -> Result<(r::Scan, Scope)> {
        if is_lateral(te) {
            reject!(te.span(), "LATERAL join is not supported");
        }
        let (pivot, operators) = operators_of(te);
        let unsupported = match operators {
            [ast::PostfixTableOperator::MatchRecognize(_), ..] if pivot.is_some() => {
                operators.first()
            }
            _ => operators.get(1),
        };
        if let Some(operator) = unsupported {
            reject!(
                operator.span(),
                "Unsupported combination of table operators. The only allowed combination is \
                 PIVOT/UNPIVOT followed by TABLESAMPLE. "
            );
        }
        let operand = match te {
            ast::TableExpr::Path(path) => self.resolve_table_path(path),
            ast::TableExpr::Join(join) => self.resolve_join(join),
            ast::TableExpr::ParenthesizedJoin(join) => self.resolve_table_expr(&join.join),
            ast::TableExpr::Subquery(subquery) => self.resolve_table_subquery(subquery),
            ast::TableExpr::Tvf(tvf) => self.resolve_tvf_operand(tvf),
            ast::TableExpr::GraphTable(graph) => self.resolve_graph_table_operand(graph),
            ast::TableExpr::GroupRows(rows) => reject!(rows.span, "GROUP ROWS is not supported"),
            ast::TableExpr::PipeJoinLhsPlaceholder { .. } => {
                unreachable!("a pipe join's left is the pipe input, not a table expression")
            }
        }?;
        self.resolve_table_operators(pivot, operators.first(), operand)
    }

    fn resolve_table_operators(
        &mut self,
        pivot: Option<&ast::PivotOrUnpivot>,
        operator: Option<&ast::PostfixTableOperator>,
        (scan, scope): (r::Scan, Scope),
    ) -> Result<(r::Scan, Scope)> {
        let (scan, scope) = match pivot {
            Some(ast::PivotOrUnpivot::Pivot(pivot)) => self.resolve_pivot(scan, scope, pivot),
            Some(ast::PivotOrUnpivot::Unpivot(unpivot)) => {
                self.resolve_unpivot(scan, scope, unpivot)
            }
            None => Ok((scan, scope)),
        }?;
        match operator {
            Some(ast::PostfixTableOperator::Sample(sample)) => {
                self.resolve_tablesample(sample, scan, scope)
            }
            Some(ast::PostfixTableOperator::MatchRecognize(clause)) => {
                self.resolve_match_recognize(scan, scope, clause)
            }
            None => Ok((scan, scope)),
        }
    }

    fn resolve_tvf_operand(&mut self, tvf: &ast::Tvf) -> Result<(r::Scan, Scope)> {
        let scope = self.scope_of(no_columns());
        let (scan, names) = self.resolve_tvf(tvf, &scope, None)?;
        if let Some(sample) = tvf.postfix.iter().find_map(|operator| match operator {
            ast::PostfixTableOperator::Sample(sample) => Some(sample),
            ast::PostfixTableOperator::MatchRecognize(_) => None,
        }) {
            reject!(
                sample.span,
                "TABLESAMPLE from table-valued function calls is not supported"
            );
        }
        let alias = tvf.alias.as_ref().map(|alias| alias.name.name.clone());
        Ok((scan, self.operand_scope(alias, names.into())))
    }

    fn resolve_graph_table_operand(
        &mut self,
        graph: &ast::GraphTableQuery,
    ) -> Result<(r::Scan, Scope)> {
        let alias = graph.alias.as_ref().map(|alias| alias.name.name.clone());
        let (scan, scope) = self.resolve_graph_table(graph)?;
        Ok((scan, self.operand_scope(alias, scope.columns.into())))
    }

    fn resolve_table_subquery(&mut self, ts: &ast::TableSubquery) -> Result<(r::Scan, Scope)> {
        let Some(alias) = &ts.alias else {
            let producer = self.new_subquery_producer();
            let (scan, scope) = self.resolve_query(&ts.query, &producer)?;
            return Ok((scan, self.scope_of(scope.columns)));
        };
        let alias = &alias.name.name;
        let (scan, mut scope) = self.resolve_query(&ts.query, alias)?;
        scope.pseudo_columns = no_columns();
        Ok((scan, self.aliased_scope(alias, scope)))
    }

    fn resolve_join(&mut self, join: &ast::Join) -> Result<(r::Scan, Scope)> {
        let mut chain = vec![join];
        let leftmost = loop {
            let deepest: &ast::Join = chain[chain.len() - 1];
            match &*deepest.left {
                ast::TableExpr::Join(inner) => chain.push(inner),
                leaf => break leaf,
            }
        };
        let (mut scan, mut scope) = self.resolve_table_expr(leftmost)?;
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
        if let Some(source) = ArraySource::of_operand(&join.right, &left_scope) {
            return self.add_array_scan(join, source, left_scan, left_scope);
        }
        let (mut right_scan, right_scope) = self.resolve_table_expr(&join.right)?;
        let kind = JoinKind::of(join.join_type);
        reject_unusable_join_condition(join, &kind)?;

        let (scope, join_expr, full_join_columns) =
            if let Some(ast::JoinCondition::Using { columns, span }) = &join.condition {
                let using = self.resolve_using(
                    columns,
                    left_scope,
                    right_scope,
                    UsingRight::Scan(kind.resolved),
                    *span,
                )?;
                left_scan = super::wrap_in_project(left_scan, using.left_fields);
                right_scan = super::wrap_in_project(right_scan, using.right_fields);
                (using.scope, Some(using.join_expr), using.full_join_columns)
            } else {
                let scope = merge_scopes(left_scope, &right_scope, alias_location(&join.right))?;
                let expr = match &join.condition {
                    Some(ast::JoinCondition::On { expr, span }) => {
                        self.resolve_on_condition(expr, *span, &kind, &scope)?
                    }
                    _ if kind.takes_condition => {
                        reject!(
                            join.op_loc.span,
                            "{} must have an immediately following ON or USING clause",
                            kind.name
                        );
                    }
                    _ => None,
                };
                (scope, expr, Vec::new())
            };

        let hint_list = self.resolve_join_hints(join)?;

        let right_columns = right_scan.column_list();
        let column_list = match &mut left_scan {
            // `prune` gives the columns back, which each join of a chain would otherwise repeat.
            r::Scan::Join(left) => {
                let mut columns = std::mem::take(&mut left.column_list);
                columns.extend_from_slice(right_columns);
                columns
            }
            left => [left.column_list(), right_columns].concat(),
        };
        let scan = r::Scan::Join(Box::new(r::JoinScan {
            hint_list,
            left: r::Spine::new(left_scan),
            right: Box::new(right_scan),
            join_type: kind.resolved,
            join_expr,
            column_list,
        }));
        Ok((super::wrap_in_project(scan, full_join_columns), scope))
    }

    pub(super) fn resolve_using(
        &mut self,
        names: &[ast::Identifier],
        left: Scope,
        right: Scope,
        right_operand: UsingRight,
        using_at: Span,
    ) -> Result<UsingResolution> {
        let mut output = Vec::new();
        let mut full_join_columns = Vec::new();
        let mut left_fields = Vec::new();
        let mut right_fields = Vec::new();
        let mut predicates = Vec::with_capacity(names.len());
        let mut seen = Names::<Vec<&str>>::default();

        for name in names {
            let lhs = self.materialized_using_column(&left, name, "left", &mut left_fields)?;
            let lhs = r::Expr::local_column_ref(lhs);
            let rhs =
                match right_operand {
                    UsingRight::Scan(_) => r::Expr::local_column_ref(
                        self.materialized_using_column(&right, name, "right", &mut right_fields)?,
                    ),
                    UsingRight::Array => {
                        let (column, field) = self.using_column(&right, name, "right")?;
                        match field {
                            Some(field) => field.expr,
                            None => r::Expr::local_column_ref(column),
                        }
                    }
                };
            predicates.push(self.using_equality(name, lhs.clone(), rhs.clone())?);

            if seen.first(&name.name).is_some() {
                continue;
            }
            seen.push(&name.name);

            let joined = match right_operand {
                UsingRight::Array | UsingRight::Scan(r::JoinType::Inner | r::JoinType::Left) => lhs,
                UsingRight::Scan(r::JoinType::Right) => rhs,
                UsingRight::Scan(r::JoinType::Full) => {
                    let coalesce = self.resolve_operator(
                        BuiltinFunction::Coalesce,
                        vec![lhs, rhs],
                        ArgumentSpans::UNKNOWN,
                        name.span,
                    )?;
                    let computed = self.compute_column("$full_join", name.name.clone(), coalesce);
                    let column = computed.column.clone();
                    full_join_columns.push(computed);
                    r::Expr::local_column_ref(column)
                }
            };
            let r::Expr::ColumnRef { column, .. } = joined else {
                unreachable!("only an array's own fields are not columns")
            };
            output.push(NamedColumn::explicit(name.name.clone(), column));
        }

        let scope = finish_using_scope(left, right, &seen, output, using_at)?;
        let join_expr = self
            .conjunction(predicates, names[0].span)?
            .expect("USING names a column");
        Ok(UsingResolution {
            scope,
            join_expr,
            full_join_columns,
            left_fields,
            right_fields,
        })
    }

    /// The `AND` of `predicates`, or `None` without any.
    pub(super) fn conjunction(
        &self,
        mut predicates: Vec<r::Expr>,
        at: Span,
    ) -> Result<Option<r::Expr>> {
        if predicates.len() < 2 {
            return Ok(predicates.pop());
        }
        let spans = ArgumentSpans::UNKNOWN;
        self.resolve_operator(BuiltinFunction::InternalAnd, predicates, spans, at)
            .map(Some)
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
            .find(|field| field.column.name.eq_ignore_case(&name.name))
        {
            return Ok(field.column.clone());
        }
        let (column, field) = self.using_column(scope, name, side)?;
        fields.extend(field);
        Ok(column)
    }

    fn using_column(
        &mut self,
        scope: &Scope,
        name: &ast::Identifier,
        side: &'static str,
    ) -> Result<(r::ResolvedColumn, Option<r::ComputedColumn>)> {
        let found = match scope.range_vars.first(&name.name) {
            Some(range) => match range.value_table() {
                Some(element) => scope::Lookup::Column(element),
                None => reject!(
                    name.span,
                    "Name {} in USING clause is a table alias, not a column name, on {side} side \
                     of join",
                    name.name
                ),
            },
            None => scope.lookup_column(&name.name),
        };
        match found {
            scope::Lookup::Column(named) => Ok((named.column.clone(), None)),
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
                let field = self.compute_column(producer, name.name.clone(), expr);
                Ok((field.column.clone(), Some(field)))
            }
            scope::Lookup::Ambiguous => Err(invalid!(
                name.span,
                "Column {} in USING clause is ambiguous on {side} side of join",
                name.name
            )),
            scope::Lookup::NotFound => Err(Error::name_not_found(
                name.span,
                format!(
                    "Column {} in USING clause not found on {side} side of join",
                    name.name
                ),
            )),
            scope::Lookup::Variable(_)
            | scope::Lookup::Alias(_)
            | scope::Lookup::Range(_)
            | scope::Lookup::AccessError(_) => unreachable!("only columns were searched"),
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
            ArgumentSpans::UNKNOWN,
            name.span,
        ) {
            Ok(equal) => Ok(equal),
            Err(error) if error.is_unsupported() => Err(error),
            Err(_) if lhs_ty.equivalent(&rhs_ty) => Err(Error::type_mismatch(
                name.span,
                format!(
                    "Column '{}' in USING has types that do not support equality comparison: {}",
                    to_identifier_literal(&name.name),
                    lhs_ty.short_type_name()
                ),
            )),
            Err(_) => Err(Error::type_mismatch(
                name.span,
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
            reject!(
                at,
                "Array scan is not allowed with {kind}: {}",
                source.error_label()
            );
        }
        if join.natural {
            reject!(
                at,
                "Array scan is not allowed with NATURAL JOIN: {}",
                source.error_label()
            );
        }
        let hint_list = self.resolve_join_hints(join)?;
        let ast::TableExpr::Path(tp) = &join.right else {
            unreachable!("an array operand is always a table path expression")
        };
        self.resolve_array_scan(
            tp,
            source,
            ArrayInput {
                scan: Some(left_scan),
                scope: left_scope,
                condition: join.condition.as_ref(),
                is_outer: join.join_type == AstJoinType::Left,
                hint_list,
            },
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
            reject!(span, "ON clause cannot be used with {}", kind.name);
        }
        let resolved = self.resolve_expr_in(JOIN_ON_CLAUSE, expr, scope)?;
        let resolved = self.coerce_to_bool(resolved, JOIN_ON_CLAUSE, expr.span())?;
        Ok(Some(resolved))
    }
}

/// The right operand of a join with USING.
#[derive(Clone, Copy)]
pub(super) enum UsingRight {
    Scan(r::JoinType),
    /// An array, whose element's fields USING compares without computing them as columns.
    Array,
}

pub(super) struct UsingResolution {
    pub(super) scope: Scope,
    pub(super) join_expr: r::Expr,
    full_join_columns: Vec<r::ComputedColumn>,
    pub(super) left_fields: Vec<r::ComputedColumn>,
    right_fields: Vec<r::ComputedColumn>,
}

fn reject_unusable_join_condition(join: &ast::Join, kind: &JoinKind) -> Result<()> {
    if join.natural {
        reject!(
            join.op_loc.span,
            "{}",
            if kind.takes_condition {
                "Natural join not supported".to_string()
            } else {
                format!("NATURAL cannot be used with {}", kind.name)
            }
        );
    }
    if let Some(ast::JoinCondition::Using { span, .. }) = &join.condition
        && !kind.takes_condition
    {
        reject!(*span, "USING clause cannot be used with {}", kind.name);
    }
    Ok(())
}

fn is_lateral(te: &ast::TableExpr) -> bool {
    match te {
        ast::TableExpr::Subquery(ts) => ts.is_lateral,
        ast::TableExpr::Tvf(t) => t.is_lateral,
        _ => false,
    }
}

fn finish_using_scope(
    left: Scope,
    right: Scope,
    seen: &Names<Vec<&str>>,
    mut output: Vec<NamedColumn>,
    using_at: Span,
) -> Result<Scope> {
    for column in left.columns.iter().chain(right.columns.iter()) {
        if seen.first(&column.name).is_none() {
            output.push(scope::exclude_using_fields(column, seen));
        }
    }
    let left = left.with_columns_shadowing(seen, no_columns());
    let right = right.with_columns_shadowing(seen, no_columns());
    Ok(Scope {
        columns: shared_names(output),
        ..merge_scopes(left, &right, using_at)?
    })
}

fn merge_scopes(left: Scope, right: &Scope, at: Span) -> Result<Scope> {
    left.append(right, |alias| {
        invalid!(at, "Duplicate table alias {alias} in the same FROM clause")
    })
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
        | ast::TableExpr::PipeJoinLhsPlaceholder { .. } => te.span(),
    }
}
