use super::*;
use crate::analyzer::functions::ArgumentSpans;

impl Analyzer<'_> {
    pub(super) fn graph_pattern_filter_scope(
        &self,
        names: &[NamedColumn],
        working_names: &[NamedColumn],
    ) -> Scope {
        let mut scope = self.graph_scope(&shared_names(names.iter().cloned()));
        let mut blocked = Vec::new();
        for NamedColumn { name, .. } in self.graph.call_captures.iter().chain(working_names) {
            if names.iter().any(|local| local.name.eq_ignore_case(name)) {
                continue;
            }
            let quoted = crate::encoding::literal::to_single_quoted_string_literal(name);
            let error = format!(
                "Name {quoted}, defined in the previous statement, can only be referenced in the \
                 outermost WHERE clause of MATCH"
            );
            blocked.push((name.to_string(), error.into()));
        }
        if !blocked.is_empty() {
            scope.name_errors = Rc::new(blocked);
        }
        scope
    }

    pub(super) fn resolve_graph_where_clause(
        &mut self,
        where_clause: Option<&ast::WhereClause>,
        scope: &Scope,
        horizontal_aggregation: HorizontalAggregationContext,
    ) -> Result<Option<r::Expr>> {
        let Some(where_clause) = where_clause else {
            return Ok(None);
        };
        let expr = &where_clause.expr;
        let context = ExprContext {
            horizontal_aggregation,
            ..ExprContext::from("WHERE clause")
        };
        let resolved = self.resolve_expr_in(context, expr, scope)?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", expr.span())?;
        Ok(Some(predicate))
    }

    pub(super) fn merge_reversed_multiply_declared_names(
        &self,
        pattern_names: Vec<NamedColumn>,
        working_names: &[NamedColumn],
        span: Span,
    ) -> Result<(Vec<NamedColumn>, Option<r::Expr>)> {
        let mut declared = self.graph.call_captures.clone();
        declared.extend(pattern_names.into_iter().rev());
        declared.extend(working_names.iter().rev().cloned());
        let captured = Some(self.graph.call_captures.len());
        let (mut names, filter) =
            self.resolve_multiply_declared_graph_names(&declared, captured, span, "GraphPattern")?;
        names.reverse();
        Ok((names, filter))
    }

    /// Leaves one of the columns of each name, and gives the condition that they are equal.
    /// `captured` is `None` for the names of one MATCH, and otherwise how many of `names`, the
    /// first, come from outside of a CALL.
    pub(super) fn resolve_multiply_declared_graph_names(
        &self,
        names: &[NamedColumn],
        captured: Option<usize>,
        span: Span,
        ast_node_name: &str,
    ) -> Result<(Vec<NamedColumn>, Option<r::Expr>)> {
        let mut unique = Vec::<(&NamedColumn, bool)>::new();
        let mut equalities = Vec::new();
        for (index, named) in names.iter().enumerate() {
            let (name, is_correlated) = (&named.name, captured.is_some_and(|it| index < it));
            let mut known = unique.iter();
            let Some(&(first, first_is_correlated)) =
                known.find(|(known, _)| known.name.eq_ignore_case(name))
            else {
                unique.push((named, is_correlated));
                continue;
            };
            match [first, named].map(|named| is_graph_group_variable(&named.column)) {
                _ if first_is_correlated => {}
                [true, true] => reject!(
                    span,
                    "Variable name: {name} is ambiguous group variable in the {ast_node_name}"
                ),
                [false, false] => {}
                _ if captured.is_none() => {}
                _ => reject!(
                    span,
                    "Variable name: {name} cannot be used in both quantified and unquantified \
                     patterns"
                ),
            }
            let (Type::GraphElement(first_type), Type::GraphElement(next_type)) =
                (&first.column.ty, &named.column.ty)
            else {
                reject!(
                    span,
                    "`{name}` is not a graph element column and cannot be redeclared"
                );
            };
            if captured.is_some() && first_type.kind != next_type.kind {
                reject!(
                    span,
                    "Cannot multiply declare an element as both a node and an edge pattern: \
                     `{name}`"
                );
            }
            let sides = [(first, first_is_correlated), (named, is_correlated)];
            let sides = sides.map(|(NamedColumn { column, .. }, is_correlated)| {
                let column = column.clone();
                r::Expr::ColumnRef {
                    column,
                    is_correlated,
                }
            });
            let equal = BuiltinFunction::InternalEqual;
            let unknown = ArgumentSpans::UNKNOWN;
            equalities.push(self.resolve_operator(equal, sides.into(), unknown, span)?);
        }
        let filter = self.conjunction(equalities, span)?;
        let own = unique
            .into_iter()
            .filter(|(_, is_correlated)| !is_correlated);
        Ok((own.map(|(named, _)| named.clone()).collect(), filter))
    }
}

/// A RETURN, WITH or LET makes an array like any other of the column of a quantified variable.
pub(super) fn is_graph_group_variable(column: &r::ResolvedColumn) -> bool {
    *column.table_name == *ELEMENT_PRODUCER
        && matches!(column.ty.array_element(), Some(Type::GraphElement(_)))
}
