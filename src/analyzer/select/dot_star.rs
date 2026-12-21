use crate::analyzer::*;
use std::cell::{OnceCell, RefCell};

pub(in crate::analyzer) struct DeferredDotStar<'a> {
    ast: &'a ast::Expr,
    column: r::ResolvedColumn,
    pub(in crate::analyzer) calls: CallKinds,
    first_pass_computed: RefCell<Option<r::ComputedColumn>>,
    resolved_column: OnceCell<r::ResolvedColumn>,
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_dot_star<'a>(
        &mut self,
        expr: &'a ast::Expr,
        modifiers: Option<&'a ast::StarModifiers>,
        span: crate::Span,
        scope: &Scope,
        kind: SelectKind,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        if let ast::Expr::Path(path) = expr.unparenthesized()
            && let [name] = path.names.as_slice()
            && let Some(range_var) = scope.range_var(&name.name)
            && !range_var.value_table
        {
            if self.range_variable_lost_to_enclosing_grouping(range_var) {
                return Err(kind
                    .expr_context()
                    .ungrouped_table_alias(&name.name, name.span));
            }
            if range_var.columns.is_empty() {
                return Err(Error::invalid_clause(
                    Some(path.span),
                    "Dot-star would expand to zero columns",
                ));
            }
            let columns = Rc::clone(&range_var.columns);
            let replacements = match modifiers {
                Some(modifiers) => {
                    let names = StarNames::of_columns(&columns);
                    self.resolve_star_modifiers(modifiers, scope, &names, kind)?
                }
                None => StarReplacements::default(),
            };
            return self.expand_star(span, ".*", &columns, replacements, items);
        }

        let resolved = self.in_context(kind.expr_context(), |a| a.resolve_expr(expr, scope))?;
        if group_by_modifier_calls(expr, self.src).is_some() {
            return Err(Error::invalid_clause_argument(
                Some(expr.span()),
                "Dot-star and star expansion is not permitted on expressions that use GROUP BY modifiers on an aggregate function.",
            ));
        }
        let calls = self.expr_calls(&resolved);
        if let Some(message) = kind.missing_call(calls) {
            return Err(Error::invalid_clause(Some(expr.span()), message));
        }
        let Type::Struct(fields) = resolved.ty() else {
            return Err(Error::type_mismatch(
                Some(span),
                format!(
                    "Dot-star is not supported for type {}",
                    resolved.ty().short_type_name(),
                ),
            ));
        };
        if fields.is_empty() {
            return Err(Error::type_mismatch(
                Some(span),
                "Star expansion is not allowed on a struct with zero fields",
            ));
        }
        let fields = Arc::clone(fields);
        prune::referenced_column_ids(
            r::visit::Node::Expr(&resolved),
            &mut self.recorded_column_access,
        );
        let (column, mut computed) =
            self.passthrough_or_compute(resolved, PRE_PROJECT_PRODUCER, "$struct");
        let mut replacements = match modifiers {
            Some(modifiers) => {
                let names = StarNames::of_fields(&fields);
                self.resolve_star_modifiers(modifiers, scope, &names, kind)?
            }
            None => StarReplacements::default(),
        };
        if !calls.any()
            && let Some(computed) = computed.take()
        {
            self.recorded_column_access.insert(computed.column.id);
            self.select_projects.before_aggregation.push(computed);
        }
        let source = Rc::new(DeferredDotStar {
            ast: expr,
            column: column.clone(),
            calls,
            first_pass_computed: RefCell::new(computed),
            resolved_column: OnceCell::new(),
        });
        let before = items.len();
        replacements.expand_struct_fields(
            span,
            &fields,
            &r::Expr::local_column_ref(column),
            &[],
            items,
        );
        if items.len() == before {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "SELECT .* expands to zero columns after applying EXCEPT",
            ));
        }
        for item in &mut items[before..] {
            match &mut item.kind {
                SelectItemKind::Star {
                    dot_star_source, ..
                } => *dot_star_source = Some(Rc::clone(&source)),
                SelectItemKind::Expr {
                    is_dot_star_replacement,
                    ..
                } => *is_dot_star_replacement = true,
            }
        }
        Ok(())
    }

    pub(in crate::analyzer) fn retain_dot_star_first_pass(&mut self, item: &SelectItem<'_>) {
        if let SelectItemKind::Star {
            dot_star_source: Some(source),
            ..
        } = &item.kind
            && let Some(computed) = source.first_pass_computed.take()
        {
            self.select_projects.after_analytic.push(computed);
        }
    }

    pub(in crate::analyzer) fn resolve_dot_star_second_pass(
        &mut self,
        item: &SelectItem<'_>,
        scope: &Scope,
    ) -> Result<Option<r::Expr>> {
        let SelectItemKind::Star {
            dot_star_source: Some(source),
            ..
        } = &item.kind
        else {
            return Ok(None);
        };
        if !source.calls.any() && self.aggregates() {
            return Ok(None);
        }
        let column = if let Some(column) = source.resolved_column.get() {
            column.clone()
        } else {
            let context = ExprContext {
                top_level_alias: Some(Arc::clone(&source.column.name)),
                top_level_expr: Some(source.ast.unparenthesized().span()),
                ..self.expr_context.clone()
            };
            let expr = self.in_context(context, |a| a.resolve_expr(source.ast, scope))?;
            let column = match expr {
                r::Expr::ColumnRef {
                    column,
                    is_correlated: false,
                } => column,
                expr => {
                    let computed = r::ComputedColumn {
                        column: source.column.clone(),
                        expr,
                    };
                    if source.calls.analytic {
                        self.select_projects.after_analytic.push(computed);
                    } else if source.calls.aggregate {
                        self.select_projects.after_aggregation.push(computed);
                    } else if let Some(previous) = self
                        .select_projects
                        .before_aggregation
                        .iter_mut()
                        .find(|cc| cc.column.id == source.column.id)
                    {
                        *previous = computed;
                    } else {
                        self.select_projects.before_aggregation.push(computed);
                    }
                    source.column.clone()
                }
            };
            source
                .resolved_column
                .set(column.clone())
                .expect("a dot-star source is resolved once per SELECT pass");
            column
        };
        let r::Expr::GetStructField {
            ty,
            field_idx,
            field_expr_is_positional,
            ..
        } = &item.resolved
        else {
            unreachable!("a deferred dot-star expands to struct field getters");
        };
        Ok(Some(r::Expr::GetStructField {
            ty: ty.clone(),
            field_idx: *field_idx,
            field_expr_is_positional: *field_expr_is_positional,
            expr: Box::new(r::Expr::local_column_ref(column)),
        }))
    }
}
