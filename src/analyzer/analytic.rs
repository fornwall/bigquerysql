use super::aggregate::null_handling_modifier;
use super::expr::call::UnresolvedCall;
use super::expr::name::implicit_field_name;
use super::types;
use super::{
    AnalyticContext, Analyzer, CallKinds, ColumnIdSet, ExprContext, Scope, Stage, numbered_name,
    order_by_item,
};
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function, FunctionKind, WindowOrdering, WindowSupport};
use crate::resolved as r;
use crate::types::Type;
use std::sync::Arc;

pub(super) const ANALYTIC_PRODUCER: &str = "$analytic";

pub(super) const PARTITION_BY_PRODUCER: &str = "$partitionby";

#[derive(Default)]
pub(super) struct AnalyticState<'a> {
    groups: Vec<Group>,
    /// The windows of the WINDOW clause by name.
    named_windows: Vec<(&'a str, Window<'a>)>,
    clauses: Vec<WindowClause>,
    num_analytic: usize,
    /// The PREV and NEXT calls of the DEFINE list being resolved.
    pub(super) navigation_calls: Vec<r::ComputedColumn>,
}

/// The analytic calls over one window; its clauses are indexes into [`AnalyticState::clauses`].
struct Group {
    grouping: Option<Span>,
    partition_by: Option<usize>,
    order_by: Option<usize>,
    calls: Vec<r::ComputedColumn>,
}

/// A resolved `PARTITION BY` or `ORDER BY` of a window, shared by the windows inheriting it.
struct WindowClause {
    span: Span,
    hints: Vec<r::ResolvedOption>,
    /// The keys until the scan below the analytic scan computes them, then `items`.
    keys: Vec<WindowKey>,
    items: Vec<r::OrderByItem>,
}

struct WindowKey {
    expr: r::Expr,
    alias: Option<Arc<str>>,
    direction: ast::OrderingDirection,
    null_order: Option<ast::NullOrder>,
}

/// A window with the clauses it inherits from the named window it references.
#[derive(Clone, Copy)]
struct Window<'a> {
    partition_by: Option<&'a ast::PartitionBy>,
    order_by: Option<&'a ast::OrderBy>,
    frame: Option<&'a ast::WindowFrame>,
    grouping: Option<Span>,
}

impl AnalyticState<'_> {
    /// Calls `change` with each call and each key of a window.
    pub(super) fn for_each_expr_mut(&mut self, change: &mut dyn FnMut(&mut r::Expr)) {
        let calls = self.groups.iter_mut().flat_map(|group| &mut group.calls);
        calls.for_each(|call| change(&mut call.expr));
        let keys = self.clauses.iter_mut().flat_map(|clause| &mut clause.keys);
        keys.for_each(|key| change(&mut key.expr));
    }

    /// Whether a call or a key of a window reads one of `columns`.
    fn reads_any(&self, columns: &ColumnIdSet) -> bool {
        let calls = self.groups.iter().flat_map(|group| &group.calls);
        let keys = self.clauses.iter().flat_map(|clause| &clause.keys);
        let mut exprs = calls
            .map(|call| &call.expr)
            .chain(keys.map(|key| &key.expr));
        exprs.any(|expr| {
            let read = r::visit::Node::Expr(expr).columns_read(|_| {});
            read.iter().any(|column| columns.contains(column.id))
        })
    }

    fn keys(&self, clause: Option<usize>) -> &[WindowKey] {
        clause.map_or(&[], |clause| &self.clauses[clause].keys)
    }
}

impl<'a> Analyzer<'a> {
    fn resolve_analytic_arguments(
        &mut self,
        args: super::expr::CallArguments<'_>,
        span: Span,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        self.in_analytic_argument(span, scope, |a, scope| a.resolve_arguments(args, scope))
    }

    fn in_analytic_argument<T>(
        &mut self,
        span: Span,
        scope: &Scope,
        resolve: impl FnOnce(&mut Self, &Scope) -> Result<T>,
    ) -> Result<T> {
        let scope = &scope.arguments_scope(None);
        let context = ExprContext {
            analytic: AnalyticContext::InAnalyticArgument(span),
            ..self.expr_context.clone()
        };
        self.in_context(context, |a| resolve(a, scope))
    }

    pub(super) fn reset_analytic(&mut self) {
        self.block.analytic = AnalyticState {
            named_windows: std::mem::take(&mut self.block.analytic.named_windows),
            ..AnalyticState::default()
        };
    }

    /// The next column, and how many calls and window clauses have resolved.
    pub(super) fn analytic_calls(&self) -> (usize, usize, usize) {
        let analytic = &self.block.analytic;
        (
            self.next_column_id,
            analytic.num_analytic,
            analytic.clauses.len(),
        )
    }

    /// Drops the calls that resolved after [`Self::analytic_calls`] returned `since`.
    pub(super) fn forget_analytic_calls_since(&mut self, since: (usize, usize, usize)) {
        let (first_id, num_analytic, clauses) = since;
        let analytic = &mut self.block.analytic;
        analytic.num_analytic = num_analytic;
        analytic.clauses.truncate(clauses);
        for group in &mut analytic.groups {
            group.calls.retain(|call| call.column.id < first_id);
        }
        analytic.groups.retain(|group| !group.calls.is_empty());
    }

    pub(super) fn has_analytic(&self) -> bool {
        !self.block.analytic.groups.is_empty()
    }

    pub(super) fn resolve_match_recognize_window(
        &mut self,
        input: r::Scan,
        partition_by: Option<&ast::PartitionBy>,
        order_by: &ast::OrderBy,
        scope: &Scope,
    ) -> Result<(r::Scan, r::AnalyticFunctionGroup)> {
        let clause = "MATCH_RECOGNIZE PARTITION BY clause";
        let partition_by = partition_by
            .map(|partition_by| {
                self.resolve_window_partition_by(partition_by, clause, false, scope)
            })
            .transpose()?;
        let clause = "MATCH_RECOGNIZE ORDER BY clause";
        let order_by = self.resolve_window_order_by(order_by, clause, false, scope)?;
        self.block.analytic.groups.push(Group {
            grouping: None,
            partition_by,
            order_by: Some(order_by),
            calls: Vec::new(),
        });
        let (input, mut groups) = self.take_analytic_groups(input);
        Ok((input, groups.remove(0)))
    }

    pub(super) fn num_analytic_functions(&self) -> usize {
        self.block.analytic.num_analytic
    }

    pub(super) fn set_window_clause(&mut self, clause: &ast::WindowClause) -> Result<()> {
        let clause = self.window_clause_of_root(clause);
        for definition in &clause.definitions {
            let window = self.flatten_window(&definition.window)?;
            let name = definition.name.as_str();
            if self.named_window(name).is_some() {
                reject!(definition.name.span, "Duplicate window alias {name}");
            }
            self.block.analytic.named_windows.push((name, window));
        }
        Ok(())
    }

    /// `clause`, borrowed for as long as the parse tree that it is a part of. The windows it defines
    /// are kept while the calls that name them resolve.
    fn window_clause_of_root(&self, clause: &ast::WindowClause) -> &'a ast::WindowClause {
        let mut nodes = self.root.descendants();
        while let Some(node) = nodes.next() {
            let span = node.span();
            match node {
                Node::WindowClause(found) if std::ptr::eq(found, clause) => return found,
                _ if clause.span.start < span.start || span.end < clause.span.end => {
                    nodes.skip_children();
                }
                _ => {}
            }
        }
        unreachable!("the analyzer resolves only the WINDOW clauses of its own parse tree")
    }

    fn named_window(&self, name: &str) -> Option<&Window<'a>> {
        let mut windows = self.block.analytic.named_windows.iter();
        windows
            .find(|(named, _)| named.eq_ignore_case(name))
            .map(|(_, window)| window)
    }

    fn flatten_window<'w>(&self, spec: &'w ast::WindowSpecification) -> Result<Window<'w>>
    where
        'a: 'w,
    {
        let mut out = Window {
            partition_by: spec.partition_by.as_ref(),
            order_by: spec.order_by.as_ref(),
            frame: spec.frame.as_ref(),
            grouping: (spec.partition_by.is_some() || spec.order_by.is_some()).then_some(spec.span),
        };
        let Some(base) = &spec.name else {
            return Ok(out);
        };
        if self.expr_context.refuses_named_windows {
            reject!(
                base.span,
                "Cannot reference a named window in {}",
                self.expr_context.clause
            );
        }
        let Some(referenced) = self.named_window(&base.name) else {
            return Err(Error::name_not_found(
                base.span,
                format!("Unrecognized window alias {}", base.name),
            ));
        };
        if spec.partition_by.is_some() {
            reject!(
                base.span,
                "If a window has a PARTITION BY, it cannot reference a named window"
            );
        }
        if (spec.order_by.is_some() || spec.frame.is_some()) && referenced.frame.is_some() {
            reject!(
                base.span,
                "If a window has an inline ORDER BY or window frame clause, it cannot reference \
                 another window that contains or inherits a window frame clause"
            );
        }
        if let Some(order_by) = &spec.order_by
            && referenced.order_by.is_some()
        {
            reject!(
                order_by.span,
                "If a window inherits an ORDER BY from its referenced window, it cannot have an \
                 inline ORDER BY"
            );
        }
        if out.partition_by.is_none() && out.order_by.is_none() {
            out.grouping = referenced.grouping;
        }
        out.partition_by = out.partition_by.or(referenced.partition_by);
        out.order_by = out.order_by.or(referenced.order_by);
        out.frame = out.frame.or(referenced.frame);
        Ok(out)
    }

    pub(super) fn resolve_analytic_call(
        &mut self,
        call: &ast::FunctionCall,
        window: &ast::WindowSpecification,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let call_span = super::expr::call_error_span(call, call.span);
        let span = super::expr::call_error_span(call, span);
        if let Some(message) = self.enclosing.analytic_call_error {
            reject!(span, "{message}");
        }
        match self.expr_context.analytic {
            AnalyticContext::Allowed => {}
            AnalyticContext::Forbidden => {
                reject!(
                    span,
                    "Analytic function not allowed in {}",
                    self.expr_context.error_clause()
                );
            }
            AnalyticContext::InAnalyticArgument(at) => {
                reject!(
                    at,
                    "Analytic function cannot be an argument of another analytic function"
                );
            }
        }
        let null_handling = self.analytic_call_modifiers(call.modifiers.as_deref(), call_span)?;
        let (function, call) = self.look_up_call(call, scope)?;
        let WindowedCall {
            call,
            support,
            mut resolved,
        } = self.match_windowed_call(function, call, scope)?;
        if let Some(where_clause) = call.modifiers.and_then(|it| it.where_clause.as_ref()) {
            if resolved.function.kind() != FunctionKind::Aggregate {
                reject!(
                    where_clause.span,
                    "WHERE modifier is not supported for non-aggregate function calls"
                );
            }
            resolved.where_expr = Some(self.resolve_aggregate_where_modifier(where_clause, scope)?);
        }

        let window_span = window.span;
        let window = self.flatten_window(window)?;
        check_window_support(&resolved, support, &window, span, window_span)?;

        // The scan that computes the keys is below the WITH expression. BigQuery fails with an
        // internal error where a key reads a variable of it.
        let keys = &scope.arguments_scope(None);
        let partition_by = window
            .partition_by
            .map(|clause| self.resolve_window_partition_by(clause, "PARTITION BY", true, keys))
            .transpose()?;
        let order_by = window
            .order_by
            .map(|clause| self.resolve_window_order_by(clause, "Window ORDER BY", true, keys))
            .transpose()?;
        let window_frame = match window.frame {
            Some(frame) => Some(self.resolve_window_frame(frame, order_by, scope)?),
            None => (support.framing).then(|| default_frame(order_by.is_some())),
        };
        resolved.window_frame = window_frame.map(Box::new);

        if null_handling != r::NullHandlingModifier::DefaultNullHandling && !support.null_handling {
            reject!(
                span,
                "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function {}",
                super::functions::sql_name(&resolved.function, &call.name)
            );
        }
        resolved.null_handling = null_handling;

        self.block.analytic.num_analytic += 1;
        let ordinal = self.block.analytic.num_analytic;
        let expr = r::Expr::AnalyticFunctionCall(Box::new(resolved));
        let alias = self
            .expr_context
            .column_alias_for_top_level(span, || numbered_name("$analytic", ordinal));
        let call = self.compute_column(ANALYTIC_PRODUCER, alias, expr);
        let column = call.column.clone();
        let mut keys = [partition_by, order_by]
            .into_iter()
            .flat_map(|clause| self.block.analytic.keys(clause));
        let calls = CallKinds {
            aggregate: self.expr_calls(&call.expr).aggregate
                || keys.any(|key| self.expr_calls(&key.expr).aggregate),
            analytic: true,
        };
        self.note_column_calls(&column, calls);
        let groups = &mut self.block.analytic.groups;
        match (groups.iter_mut()).find(|group| group.grouping == window.grouping) {
            Some(group) => group.calls.push(call),
            None => groups.push(Group {
                grouping: window.grouping,
                partition_by,
                order_by,
                calls: vec![call],
            }),
        }
        Ok(r::Expr::local_column_ref(column))
    }

    /// Matches an OVER call, leaving its window and modifiers.
    fn match_windowed_call<'p>(
        &mut self,
        function: Function,
        mut call: UnresolvedCall<'p>,
        scope: &Scope,
    ) -> Result<WindowedCall<'p>> {
        let builtin = match function {
            Function::Builtin(builtin) => builtin,
            Function::UserDefined(function) => {
                let Some(support) = function.window() else {
                    return Err(super::functions::over_clause_not_supported(
                        &Function::UserDefined(function),
                        &call.name,
                        call.span,
                    ));
                };
                let args = self.resolve_analytic_arguments(call.args, call.span, scope)?;
                let resolved = self.match_user_defined_call(&function, &call, args)?;
                call.args.reject_alias(call.path)?;
                return Ok(WindowedCall {
                    support,
                    resolved: resolved.into_analytic(call.distinct, call.error_mode),
                    call,
                });
            }
        };
        if builtin.name().contains('.') && !builtin.is_resolvable() {
            return Err(self.unresolvable_builtin_not_found(builtin, &call, scope));
        }
        self.reject_unusable_name(&Function::Builtin(builtin), &call, scope)?;
        if call.error_mode == r::ErrorMode::SafeErrorMode && !builtin.supports_safe_error_mode() {
            return Err(super::functions::safe_error_mode_not_supported(
                &call.name, call.span,
            ));
        }
        let builtin = super::expr::special_args::rewrite_count_star(builtin, &mut call)?;
        if self.privacy_mode() == Some(super::aggregate::PrivacyMode::DifferentialPrivacy) {
            self.reject_differential_privacy_window(builtin, &call, scope)?;
        }
        let support = builtin.window();
        if support.is_none() && builtin == BuiltinFunction::PropertyExists {
            self.resolve_property_exists(&call, scope)?;
        }
        // BigQuery resolves the arguments, though not the window, before the errors.
        let Some(support) = support else {
            self.in_analytic_argument(call.span, scope, |a, scope| {
                a.resolve_call_arguments(builtin, &call, scope).map(drop)
            })?;
            if builtin == BuiltinFunction::Agg {
                reject!(
                    call.span,
                    "{} function cannot be used as an analytic function",
                    builtin.sql_name()
                );
            }
            return Err(super::functions::over_clause_not_supported(
                &Function::Builtin(builtin),
                &call.name,
                call.span,
            ));
        };
        let args = self.resolve_analytic_arguments(call.args, call.span, scope)?;
        let mut matched = super::functions::Call::written(builtin, &call, args, self.fold_env());
        // BigQuery's errors leave out that an OVER call is chained.
        matched.input.chained = false;
        let resolved = super::functions::resolve_call(matched, call.distinct)?;
        call.args.reject_alias(call.path)?;
        Ok(WindowedCall {
            support,
            resolved: resolved.into_analytic(call.distinct, call.error_mode),
            call,
        })
    }

    /// Rejects an OVER call to an aggregate that a `SELECT WITH DIFFERENTIAL_PRIVACY` query looks
    /// up as its differential-privacy form, which has no window support. BigQuery resolves the
    /// arguments, though not the window, before rejecting a registered form.
    fn reject_differential_privacy_window(
        &mut self,
        function: BuiltinFunction,
        call: &UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<()> {
        let counted = super::aggregate::counted_aggregate(function, call.args);
        let Some(form) = super::aggregate::differential_privacy_function(counted, call.span)?
        else {
            return Ok(());
        };
        // A COUNT(*) with named arguments after its star still writes the star.
        let args = if counted == function {
            call.args
        } else {
            call.args.without_first()
        };
        self.resolve_analytic_arguments(args, call.span, scope)?;
        Err(super::functions::over_clause_not_supported(
            &Function::Builtin(form),
            form.name(),
            call.span,
        ))
    }

    fn analytic_call_modifiers(
        &self,
        modifiers: Option<&ast::CallModifiers>,
        span: Span,
    ) -> Result<r::NullHandlingModifier> {
        let Some(modifiers) = modifiers else {
            return Ok(r::NullHandlingModifier::DefaultNullHandling);
        };
        if modifiers.group_by.is_some() || modifiers.having.is_some() {
            reject!(
                span,
                "GROUP BY modifiers not supported on analytic function calls."
            );
        }
        let unsupported = [
            (
                modifiers.order_by.as_ref().map(|it| it.span),
                "ORDER BY in arguments",
            ),
            (
                modifiers.limit_offset.as_ref().map(|it| it.span),
                "LIMIT in arguments",
            ),
            (
                modifiers.having_modifier.as_ref().map(|it| it.span),
                "HAVING modifier",
            ),
            (
                modifiers.clamped_between.as_ref().map(|it| it.span),
                "CLAMPED BETWEEN",
            ),
        ];
        if let Some((at, what)) = (unsupported.into_iter()).find_map(|(at, what)| Some((at?, what)))
        {
            reject!(at, "{what} is not supported on analytic functions");
        }
        Ok(null_handling_modifier(modifiers.null_handling))
    }

    fn resolve_window_partition_by(
        &mut self,
        partition_by: &ast::PartitionBy,
        clause: &'static str,
        allow_ordinals: bool,
        scope: &Scope,
    ) -> Result<usize> {
        let ast::PartitionBy { hint, exprs, span } = partition_by;
        self.resolve_window_clause(*span, hint.as_ref(), exprs.len(), &|analyzer, at| {
            let expr = &exprs[at];
            let key = analyzer.resolve_window_key(expr, clause, allow_ordinals, scope)?;
            match types::unpartitionable_description(key.expr.ty()) {
                None => Ok(key),
                Some(what) => Err(Error::type_mismatch(
                    expr.span(),
                    format!("Partitioning by expressions of type {what} is not allowed"),
                )),
            }
        })
    }

    fn resolve_window_order_by(
        &mut self,
        order_by: &ast::OrderBy,
        clause: &'static str,
        allow_ordinals: bool,
        scope: &Scope,
    ) -> Result<usize> {
        let ast::OrderBy { hint, items, span } = order_by;
        let resolved =
            self.resolve_window_clause(*span, hint.as_ref(), items.len(), &|analyzer, at| {
                let item = &items[at];
                let key = analyzer.resolve_window_key(&item.expr, clause, allow_ordinals, scope)?;
                if !types::supports_ordering(key.expr.ty()) {
                    return Err(Error::type_mismatch(
                        item.span,
                        format!(
                            "Ordering by expressions of type {} is not allowed",
                            key.expr.ty().external_name()
                        ),
                    ));
                }
                Ok(WindowKey {
                    direction: item.direction,
                    null_order: item.null_order,
                    ..key
                })
            })?;
        items.iter().try_for_each(super::reject_order_by_collate)?;
        Ok(resolved)
    }

    /// Resolves the clause at `span`, of `len` keys, unless an earlier call over it did.
    fn resolve_window_clause(
        &mut self,
        span: Span,
        hint: Option<&ast::Hint>,
        len: usize,
        resolve_key: &dyn Fn(&mut Self, usize) -> Result<WindowKey>,
    ) -> Result<usize> {
        let clauses = &self.block.analytic.clauses;
        if let Some(resolved) = clauses.iter().position(|clause| clause.span == span) {
            return Ok(resolved);
        }
        let hints = self.resolve_hint(hint)?;
        let mut keys = Vec::with_capacity(len);
        for at in 0..len {
            keys.push(resolve_key(self, at)?);
        }
        let clauses = &mut self.block.analytic.clauses;
        clauses.push(WindowClause {
            span,
            hints,
            keys,
            items: Vec::new(),
        });
        Ok(clauses.len() - 1)
    }

    fn window_operand_context(&self, clause: &'static str) -> ExprContext {
        ExprContext {
            clause,
            allows_aggregation: self.expr_context.allows_aggregation,
            analytic: AnalyticContext::Forbidden,
            stage: self.expr_context.stage,
            ..ExprContext::default()
        }
    }

    fn resolve_window_key(
        &mut self,
        expr: &ast::Expr,
        clause: &'static str,
        allow_ordinals: bool,
        scope: &Scope,
    ) -> Result<WindowKey> {
        let resolved = self.resolve_expr_in(self.window_operand_context(clause), expr, scope)?;
        if !allow_ordinals
            && let r::Expr::Literal {
                value: r::Value::Int64(_),
                has_explicit_type: false,
                ..
            } = resolved
        {
            reject!(expr.span(), "Ordinals are not allowed in {clause}");
        }
        let alias = match &resolved {
            r::Expr::ColumnRef { .. } => None,
            _ => implicit_field_name(expr).map(|name| Arc::clone(&name.name)),
        };
        Ok(WindowKey {
            expr: resolved,
            alias,
            direction: ast::OrderingDirection::Unspecified,
            null_order: None,
        })
    }

    fn resolve_window_frame(
        &mut self,
        frame: &ast::WindowFrame,
        order_by: Option<usize>,
        scope: &Scope,
    ) -> Result<r::WindowFrame> {
        let mut target = Type::Int64;
        if frame.unit == ast::FrameUnit::Range {
            self.validate_range_window(frame, order_by)?;
            if let Some(key) = self.block.analytic.keys(order_by).last() {
                target = key.expr.ty().clone();
            }
        }
        let start = self.resolve_frame_boundary(&frame.start, frame.unit, &target, scope)?;
        let end = match &frame.end {
            Some(end) => self.resolve_frame_boundary(end, frame.unit, &target, scope)?,
            None => r::WindowFrameExpr::CurrentRow,
        };
        let resolved = r::WindowFrame {
            unit: frame.unit,
            start,
            end,
        };
        validate_frame_size(frame, &resolved)?;
        Ok(resolved)
    }

    fn validate_range_window(
        &self,
        frame: &ast::WindowFrame,
        order_by: Option<usize>,
    ) -> Result<()> {
        use ast::BoundaryType::{
            OffsetFollowing, OffsetPreceding, UnboundedFollowing, UnboundedPreceding,
        };
        let start = frame.start.boundary;
        let end = frame.end.as_ref().map(|end| end.boundary);
        let is_offset = |boundary| matches!(boundary, OffsetPreceding | OffsetFollowing);
        let has_offset = is_offset(start) || end.is_some_and(is_offset);
        let Some(order_by) = order_by else {
            let message = match (start, end) {
                (UnboundedPreceding, Some(UnboundedFollowing)) => return Ok(()),
                (_, None) => {
                    "A RANGE-based window without ORDER BY includes all rows in the window frame \
                     so only RANGE BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING syntax is \
                     supported"
                }
                _ if has_offset => {
                    "A RANGE-based window including an OFFSET PRECEDING or OFFSET FOLLOWING window \
                     frame boundary requires an ORDER BY"
                }
                _ => {
                    "A RANGE-based window without ORDER BY cannot include a CURRENT ROW window \
                     frame boundary since all rows are included in the window frame. Remove the \
                     RANGE clause or use RANGE BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING"
                }
            };
            reject!(frame.span, "{message}");
        };
        if !has_offset {
            return Ok(());
        }
        let order_by = &self.block.analytic.clauses[order_by];
        let [key] = &order_by.keys[..] else {
            reject!(
                order_by.span,
                "A RANGE-based window with OFFSET PRECEDING or OFFSET FOLLOWING boundaries must \
                 have exactly one ORDER BY key"
            );
        };
        if !key.expr.ty().is_numeric() {
            return Err(Error::type_mismatch(
                order_by.span,
                format!(
                    "ORDER BY key must be numeric in a RANGE-based window with OFFSET PRECEDING \
                     or OFFSET FOLLOWING boundaries, but has type {}",
                    key.expr.ty().short_type_name()
                ),
            ));
        }
        Ok(())
    }

    fn resolve_frame_boundary(
        &mut self,
        boundary: &ast::WindowFrameExpr,
        unit: ast::FrameUnit,
        target: &Type,
        scope: &Scope,
    ) -> Result<r::WindowFrameExpr> {
        let (offset, framed): (_, fn(r::Expr) -> r::WindowFrameExpr) =
            match (boundary.boundary, &boundary.offset) {
                (ast::BoundaryType::UnboundedPreceding, None) => {
                    return Ok(r::WindowFrameExpr::UnboundedPreceding);
                }
                (ast::BoundaryType::CurrentRow, None) => return Ok(r::WindowFrameExpr::CurrentRow),
                (ast::BoundaryType::UnboundedFollowing, None) => {
                    return Ok(r::WindowFrameExpr::UnboundedFollowing);
                }
                (ast::BoundaryType::OffsetPreceding, Some(offset)) => {
                    (offset, r::WindowFrameExpr::OffsetPreceding as _)
                }
                (ast::BoundaryType::OffsetFollowing, Some(offset)) => {
                    (offset, r::WindowFrameExpr::OffsetFollowing as _)
                }
                (boundary_type, _) => unreachable!(
                    "only OFFSET PRECEDING and OFFSET FOLLOWING carry an offset: {boundary_type:?}"
                ),
            };
        let at = boundary.span;
        let resolved =
            self.resolve_expr_in(self.window_operand_context("window frame"), offset, scope)?;
        if !matches!(
            resolved,
            r::Expr::Literal { .. } | r::Expr::Parameter { .. }
        ) {
            reject!(
                at,
                "Window framing expression must be a literal or parameter"
            );
        }
        let mismatch = |target: &str, found: &str| match unit {
            ast::FrameUnit::Rows => format!(
                "Window framing expression for ROWS can only be of integer type, but has type \
                 {found}"
            ),
            ast::FrameUnit::Range => format!(
                "Window framing expression has type {found} that cannot coerce to the type of the \
                 ORDER BY expression, which is {target}"
            ),
        };
        let ty = resolved.ty().clone();
        let coerced = self.coerce_expr_to_type(resolved, target, Some(offset.span()), &mismatch)?;
        if let r::Expr::Cast { .. } = &coerced {
            // BigQuery fails with an internal error where it has to convert a parameter.
            let message = mismatch(&target.short_type_name(), &ty.short_type_name());
            return Err(Error::type_mismatch(offset.span(), message));
        }
        if let r::Expr::Literal { value, .. } = &coerced {
            if matches!(value, r::Value::Null) {
                reject!(at, "Window framing expression cannot be NULL");
            }
            if is_negative(value) {
                reject!(
                    at,
                    "Window framing expression cannot evaluate to a negative value"
                );
            }
        }
        Ok(framed(coerced))
    }

    /// Resolves QUALIFY over the rows. `None` stands for an error that comes after those of the
    /// clauses before it: a read of a row without a key, or a window that reads an alias of a
    /// window function.
    pub(super) fn resolve_qualify_over_rows(
        &mut self,
        qualify: &ast::Qualify,
        scope: &Scope,
    ) -> Result<Option<r::Expr>> {
        let aggregating = self.aggregates();
        let stage = if aggregating {
            Stage::SelectList
        } else {
            Stage::BeforeGrouping
        };
        let context = qualify_context(stage);
        let of_the_list = std::mem::take(&mut self.block.analytic_columns);
        let (resolved, trace) = self.resolve_traced(context, &qualify.expr, scope)?;
        let is_refused = aggregating && !self.reads_only_keys(&trace)
            || !of_the_list.is_empty() && self.block.analytic.reads_any(&of_the_list);
        self.block.analytic_columns = of_the_list;
        Ok((!is_refused).then_some(resolved))
    }

    /// Resolves QUALIFY, unless [`Self::resolve_qualify_over_rows`] did.
    pub(super) fn resolve_qualify(
        &mut self,
        qualify: &ast::Qualify,
        scope: &Scope,
        over_rows: Option<Option<r::Expr>>,
    ) -> Result<r::Expr> {
        let context = qualify_context(self.stage_after_select_list());
        let resolved = match over_rows {
            Some(Some(resolved)) => resolved,
            Some(None) => return Err(self.refused_read_error(context, &qualify.expr, scope)),
            None => self.resolve_expr_in(context, &qualify.expr, scope)?,
        };
        let predicate = self.coerce_to_bool(resolved, "QUALIFY clause", qualify.expr.span())?;
        if !self.has_analytic() {
            reject!(
                qualify.expr.span(),
                "The QUALIFY clause requires analytic function to be present"
            );
        }
        Ok(predicate)
    }

    pub(super) fn finish_analytic(&mut self, input: r::Scan) -> Result<r::Scan> {
        if !self.has_analytic() {
            self.block.analytic = AnalyticState::default();
            return Ok(input);
        }
        let mut column_list = input.column_list().to_vec();
        let (input, function_group_list) = self.take_analytic_groups(input);
        let calls = function_group_list
            .iter()
            .flat_map(|group| &group.analytic_function_list);
        column_list.extend(calls.map(|call| call.column.clone()));
        Ok(r::Scan::Analytic(r::AnalyticScan {
            input: r::Spine::new(input),
            function_group_list,
            column_list,
        }))
    }

    /// The analytic function groups collected so far, over an input that computes their keys.
    fn take_analytic_groups(&mut self, input: r::Scan) -> (r::Scan, Vec<r::AnalyticFunctionGroup>) {
        let AnalyticState {
            groups,
            mut clauses,
            ..
        } = std::mem::take(&mut self.block.analytic);
        let mut computed = Vec::new();
        let (mut num_partitioning, mut num_ordering) = (0, 0);
        for group in &groups {
            for (clause, producer, num_keys) in [
                (
                    group.partition_by,
                    PARTITION_BY_PRODUCER,
                    &mut num_partitioning,
                ),
                (group.order_by, super::ORDER_BY_PRODUCER, &mut num_ordering),
            ] {
                let Some(clause) = clause.map(|clause| &mut clauses[clause]) else {
                    continue;
                };
                let keys = std::mem::take(&mut clause.keys).into_iter();
                clause.items.extend(keys.map(|key| {
                    *num_keys += 1;
                    let column_ref = match key.expr {
                        r::Expr::ColumnRef {
                            column,
                            is_correlated,
                        } => r::KeyColumnRef {
                            column,
                            is_correlated,
                        },
                        expr => {
                            let prefix = match producer {
                                PARTITION_BY_PRODUCER => "$partitionbycol",
                                _ => "$orderbycol",
                            };
                            let name =
                                (key.alias).unwrap_or_else(|| numbered_name(prefix, *num_keys));
                            computed.push(self.compute_column(producer, name, expr));
                            r::KeyColumnRef::local(computed[computed.len() - 1].column.clone())
                        }
                    };
                    order_by_item(column_ref, key.direction, key.null_order.as_ref())
                }));
            }
        }
        let resolved = |group: Group| r::AnalyticFunctionGroup {
            partition_by: group.partition_by.map(|clause| {
                let WindowClause { hints, items, .. } = &clauses[clause];
                r::WindowPartitioning {
                    hint_list: hints.clone(),
                    partition_by_list: items.iter().map(|item| item.column_ref.clone()).collect(),
                }
            }),
            order_by: group.order_by.map(|clause| r::WindowOrdering {
                hint_list: clauses[clause].hints.clone(),
                order_by_item_list: clauses[clause].items.clone(),
            }),
            analytic_function_list: group.calls,
        };
        (
            super::wrap_in_project(input, computed),
            groups.into_iter().map(resolved).collect(),
        )
    }
}

/// An OVER call matched against a signature, before its window resolves.
struct WindowedCall<'a> {
    call: UnresolvedCall<'a>,
    support: WindowSupport,
    resolved: r::AnalyticCall,
}

fn qualify_context(stage: Stage) -> ExprContext {
    ExprContext {
        clause: "QUALIFY clause",
        allows_aggregation: true,
        analytic: AnalyticContext::Allowed,
        stage,
        ..ExprContext::default()
    }
}

fn check_window_support(
    call: &r::AnalyticCall,
    support: WindowSupport,
    window: &Window<'_>,
    span: Span,
    window_span: Span,
) -> Result<()> {
    let function = &call.function;
    let reject = |at: Span, problem: &str| {
        Err(invalid!(
            at,
            "{problem} for analytic function {}",
            function.name()
        ))
    };
    match &window.order_by {
        None if support.ordering == WindowOrdering::Required => {
            return reject(window_span, "Window ORDER BY is required");
        }
        Some(order_by) if support.ordering == WindowOrdering::Unsupported => {
            return reject(order_by.span, "Window ORDER BY is not allowed");
        }
        _ => {}
    }
    if let Some(frame) = &window.frame
        && !support.framing
    {
        return reject(frame.span, "Window framing clause is not allowed");
    }
    if !call.distinct {
        return Ok(());
    }
    if call.args.is_empty() {
        reject!(
            span,
            "DISTINCT function call with no arguments not possible"
        );
    }
    super::aggregate::reject_ungroupable_distinct_argument(
        &call.args,
        "Analytic aggregate functions",
        span,
    )?;
    if function.kind() != FunctionKind::Aggregate
        || matches!(function, Function::Builtin(function) if !function.definition().distinct)
    {
        return reject(span, "DISTINCT is not allowed");
    }
    if let Some(order_by) = &window.order_by {
        reject!(
            order_by.span,
            "Window ORDER BY is not allowed if DISTINCT is specified"
        );
    }
    if let Some(frame) = &window.frame {
        reject!(
            frame.span,
            "Window framing clause is not allowed if DISTINCT is specified"
        );
    }
    Ok(())
}

fn default_frame(has_order_by: bool) -> r::WindowFrame {
    if has_order_by {
        r::WindowFrame {
            unit: ast::FrameUnit::Range,
            start: r::WindowFrameExpr::UnboundedPreceding,
            end: r::WindowFrameExpr::CurrentRow,
        }
    } else {
        r::WindowFrame {
            unit: ast::FrameUnit::Rows,
            start: r::WindowFrameExpr::UnboundedPreceding,
            end: r::WindowFrameExpr::UnboundedFollowing,
        }
    }
}

fn validate_frame_size(ast_frame: &ast::WindowFrame, frame: &r::WindowFrame) -> Result<()> {
    let start_at = ast_frame.start.span;
    let end_at = ast_frame.end.as_ref().map(|e| e.span);
    let (start, end) = (frame.start.boundary_type(), frame.end.boundary_type());
    match start {
        ast::BoundaryType::UnboundedFollowing => {
            reject!(
                start_at,
                "Starting window framing expression cannot be UNBOUNDED FOLLOWING"
            );
        }
        ast::BoundaryType::CurrentRow if end == ast::BoundaryType::OffsetPreceding => {
            reject!(
                end_at,
                "Starting window framing expression cannot be {} when the ending window framing \
                 expression is {}",
                start.label(),
                end.label()
            );
        }
        ast::BoundaryType::OffsetFollowing => {
            if end_at.is_none() {
                reject!(
                    start_at,
                    "Starting window framing expression cannot be {} because the implicit ending \
                     window framing expression is {}",
                    start.label(),
                    end.label()
                );
            }
            if matches!(
                end,
                ast::BoundaryType::OffsetPreceding | ast::BoundaryType::CurrentRow
            ) {
                reject!(
                    end_at,
                    "Ending window framing expression cannot be {} when the starting window \
                     framing expression is {}",
                    end.label(),
                    start.label()
                );
            }
        }
        _ => {}
    }
    if end == ast::BoundaryType::UnboundedPreceding {
        reject!(
            end_at,
            "Ending window framing expression cannot be UNBOUNDED PRECEDING"
        );
    }
    Ok(())
}

fn is_negative(value: &r::Value) -> bool {
    match value {
        r::Value::Int64(v) => *v < 0,
        r::Value::Float64(v) => *v < 0.0,
        r::Value::Decimal(digits) => digits.starts_with('-'),
        _ => false,
    }
}
