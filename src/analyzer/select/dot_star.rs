use crate::analyzer::select::ResolutionTrace;
use crate::analyzer::*;
use std::cell::Cell;
use std::ops::Range;

/// A struct whose fields a dot-star selects.
pub(crate) struct DotStarSource<'a> {
    pub(crate) ast: &'a ast::Expr,
    pub(crate) trace: ResolutionTrace,
    pub(crate) calls: CallKinds,
    /// Where the fields are in the select list.
    pub(crate) items: Range<usize>,
    /// What computes it after the calls in it, until the first item that reads it takes this.
    computed: Cell<Option<r::ComputedColumn>>,
}

impl Analyzer<'_> {
    pub(crate) fn resolve_dot_star<'a>(
        &mut self,
        star: &'a ast::Star,
        expr: &'a ast::Expr,
        scope: &Scope,
        kind: SelectKind,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        if let ast::Expr::Path(path) = expr.unparenthesized()
            && let [name] = path.names.as_slice()
            && let Lookup::Range(range_var) = scope.lookup(&name.name)
            && range_var.value_table().is_none()
        {
            if self.is_grouped_table_alias(range_var) {
                return Err(kind
                    .expr_context()
                    .ungrouped_table_alias(&name.name, name.span));
            }
            if range_var.columns.is_empty() {
                reject!(path.span, "Dot-star would expand to zero columns");
            }
            let columns = Rc::clone(&range_var.columns);
            return self.expand_star(star, Some(&columns), scope, kind, items);
        }

        let calls_before = self.analytic_calls();
        let (resolved, trace) = self.resolve_traced(kind.expr_context(), expr, scope)?;
        let span = star.span;
        if group_by_modifier_calls(expr, self.src).is_some() {
            reject!(
                expr.span(),
                "Dot-star and star expansion is not permitted on expressions that use GROUP BY \
                 modifiers on an aggregate function."
            );
        }
        let calls = self.expr_calls(&resolved);
        if let Some(message) = kind.missing_call(calls) {
            reject!(expr.span(), "{message}");
        }
        let Type::Struct(fields) = resolved.ty() else {
            return Err(Error::type_mismatch(
                span,
                format!(
                    "Dot-star is not supported for type {}",
                    resolved.ty().short_type_name(),
                ),
            ));
        };
        if fields.is_empty() {
            return Err(Error::type_mismatch(
                span,
                "Star expansion is not allowed on a struct with zero fields",
            ));
        }
        let fields = Arc::clone(fields);
        prune::referenced_column_ids(
            r::visit::Node::Expr(&resolved),
            &mut self.recorded_column_access,
        );
        let (column, mut computed) =
            self.passthrough_or_compute(resolved, PRE_PROJECT_PRODUCER, "$struct".into());
        let modifiers = star.modifiers.as_deref();
        let names = || StarNames::of_fields(&fields);
        let replacements = self.resolve_star_modifiers(modifiers, &names, scope, kind)?;
        self.note_column_calls(&column, calls);
        if !calls.any() {
            self.recorded_column_access.insert(column.id);
            self.block.before_aggregation.extend(computed.take());
        }
        let before = items.len();
        replacements.expand_struct_fields(
            span,
            &fields,
            &r::Expr::local_column_ref(column),
            &[],
            items,
        );
        if items.len() == before {
            reject!(
                span,
                "SELECT .* expands to zero columns after applying EXCEPT"
            );
        }
        if items[before..].iter().all(|item| item.ast().is_some()) {
            self.forget_analytic_calls_since(calls_before);
        }
        let source = Rc::new(DotStarSource {
            ast: expr,
            trace,
            calls,
            items: before..items.len(),
            computed: Cell::new(computed),
        });
        for item in &mut items[before..] {
            if let SelectItemKind::Star {
                dot_star_source, ..
            } = &mut item.kind
            {
                *dot_star_source = Some(Rc::clone(&source));
            }
        }
        Ok(())
    }

    /// Computes the struct that `item` is a field of, where the calls in it are computed.
    pub(crate) fn compute_dot_star_source(&mut self, item: &SelectItem<'_>) {
        if let Some(source) = item.dot_star_source() {
            let after_calls = if source.calls.analytic {
                &mut self.block.after_analytic
            } else {
                &mut self.block.after_aggregation
            };
            after_calls.extend(source.computed.take());
        }
    }

    /// Makes what is computed for the select list, after the grouping, read its keys.
    pub(crate) fn make_calls_read_keys(&mut self) {
        let block = &mut self.block;
        let grouping = block.aggregation.as_deref().expect("an open aggregation");
        let computed = block.after_aggregation.iter_mut();
        for computed in computed.chain(&mut block.after_analytic) {
            grouping.read_keys(&mut computed.expr);
        }
        block
            .analytic
            .for_each_expr_mut(&mut |expr| grouping.read_keys(expr));
    }
}
