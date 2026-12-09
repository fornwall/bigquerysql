use super::aggregate::null_handling_modifier;
use super::expr::name::implicit_field_name;
use super::types;
use super::value;
use super::{AnalyticContext, Analyzer, ExprContext, Scope, null_order_mode, order_by_item};
use crate::analysis::DeprecationKind;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::{
    BuiltinFunction, FunctionKind, UserDefinedFunction, WindowOrdering, WindowSupport,
};
use crate::resolved as r;
use std::collections::HashMap;
use std::sync::Arc;

const ANALYTIC_PRODUCER: &str = "$analytic";

const PARTITION_BY_PRODUCER: &str = "$partitionby";

const PARTITION_BY_CLAUSE: &str = "PARTITION BY";

const WINDOW_ORDER_BY_CLAUSE: &str = "Window ORDER BY";

#[derive(Default)]
pub(super) struct AnalyticState<'a> {
    groups: Vec<Group>,
    named_windows: Vec<NamedWindow<'a>>,
    named_windows_disabled_in: Option<&'static str>,
    windows: Vec<WindowClauseInfo>,
    num_analytic: usize,
    aggregate_dependent_columns: Vec<usize>,
}

/// The `WINDOW` clauses of the parse tree an analyzer resolves, found by address.
///
/// Named windows are defined in one place and read wherever a call names them, so the
/// analyzer keeps their definitions across the select they belong to. The analyzer neither
/// builds nor copies parse nodes, so every `WINDOW` clause it resolves is one of the tree's,
/// and looking it up there borrows it for the whole analysis.
pub(super) struct WindowClauses<'a> {
    tree: ast::visit::Node<'a>,
    by_address: Option<HashMap<usize, &'a ast::WindowClause>>,
}

impl<'a> WindowClauses<'a> {
    pub(super) fn of(tree: ast::visit::Node<'a>) -> Self {
        Self {
            tree,
            by_address: None,
        }
    }

    fn find(&mut self, clause: &ast::WindowClause) -> &'a ast::WindowClause {
        let tree = self.tree;
        let by_address = self.by_address.get_or_insert_with(|| {
            tree.descendants()
                .filter_map(|node| match node {
                    ast::visit::Node::WindowClause(clause) => {
                        Some((std::ptr::from_ref(clause).addr(), clause))
                    }
                    _ => None,
                })
                .collect()
        });
        by_address
            .get(&std::ptr::from_ref(clause).addr())
            .copied()
            .expect("the analyzer resolves only the WINDOW clauses of its own parse tree")
    }
}

pub(super) struct AnalyticCheckpoint {
    group_calls: Vec<usize>,
    windows: usize,
    num_analytic: usize,
    aggregate_dependent_columns: usize,
}

struct Group {
    grouping: Option<Span>,
    partition_by: Option<Span>,
    order_by: Option<Span>,
    calls: Vec<r::ComputedColumn>,
}

struct WindowClauseInfo {
    at: Span,
    hints: Vec<r::ResolvedOption>,
    items: Vec<WindowExpr>,
}

struct WindowExpr {
    expr: Option<r::Expr>,
    alias: Option<String>,
    is_descending: bool,
    null_order: r::NullOrderMode,
}

struct NamedWindow<'a> {
    name: String,
    window: Flattened<'a>,
}

/// A window with the clauses it inherits from the named window it references.
#[derive(Clone, Copy)]
struct Flattened<'a> {
    partition_by: Option<&'a ast::PartitionBy>,
    order_by: Option<&'a ast::OrderBy>,
    frame: Option<&'a ast::WindowFrame>,
    grouping: Option<Span>,
}

impl AnalyticState<'_> {
    pub(super) fn checkpoint(&self) -> AnalyticCheckpoint {
        AnalyticCheckpoint {
            group_calls: self.groups.iter().map(|group| group.calls.len()).collect(),
            windows: self.windows.len(),
            num_analytic: self.num_analytic,
            aggregate_dependent_columns: self.aggregate_dependent_columns.len(),
        }
    }

    pub(super) fn restore(&mut self, checkpoint: AnalyticCheckpoint) {
        self.groups.truncate(checkpoint.group_calls.len());
        for (group, calls) in self.groups.iter_mut().zip(checkpoint.group_calls) {
            group.calls.truncate(calls);
        }
        self.windows.truncate(checkpoint.windows);
        self.num_analytic = checkpoint.num_analytic;
        self.aggregate_dependent_columns
            .truncate(checkpoint.aggregate_dependent_columns);
    }

    fn has_analytic(&self) -> bool {
        !self.groups.is_empty()
    }

    pub(super) fn computes(&self, id: usize) -> bool {
        self.groups
            .iter()
            .flat_map(|group| &group.calls)
            .any(|cc| cc.column.id == id)
    }

    pub(super) fn computes_from_aggregate(&self, id: usize) -> bool {
        self.aggregate_dependent_columns.contains(&id)
    }

    fn resolved(&self, at: Span) -> bool {
        self.windows.iter().any(|w| w.at == at)
    }

    fn items(&self, at: Span) -> &[WindowExpr] {
        self.windows
            .iter()
            .find(|w| w.at == at)
            .map_or(&[][..], |w| &w.items)
    }
}

impl<'a> Analyzer<'a> {
    fn resolve_analytic_arguments(
        &mut self,
        args: super::expr::WrittenArguments<'_>,
        span: Span,
        scope: &Scope,
    ) -> Result<Vec<r::Expr>> {
        self.in_context(
            ExprContext {
                analytic: AnalyticContext::InAnalyticArgument(span),
                with_expression_columns_forbidden_below: self.with_expression_columns.len(),
                ..self.expr_context.clone()
            },
            |a| {
                args.iter()
                    .map(|arg| {
                        a.resolve_expr(super::expr::special_args::argument_value(arg), scope)
                    })
                    .collect()
            },
        )
    }

    pub(super) fn retain_select_analytics(&mut self, items: &[super::select::SelectOutput]) {
        if !self.has_analytic() {
            return;
        }
        let mut referenced = super::prune::ColumnIdSet::default();
        for item in items {
            referenced.insert(item.named.column.id);
            if let Some(computed) = &item.computed {
                super::prune::referenced_column_ids(
                    r::visit::Node::Expr(&computed.expr),
                    &mut referenced,
                );
            }
        }
        for computed in &self.select_projects.after_analytic {
            super::prune::referenced_column_ids(
                r::visit::Node::Expr(&computed.expr),
                &mut referenced,
            );
        }
        for group in &mut self.analytic.groups {
            group
                .calls
                .retain(|call| referenced.contains(&call.column.id));
        }
        self.analytic.groups.retain(|group| !group.calls.is_empty());
    }

    pub(super) fn begin_analytic(&mut self) {
        self.analytic = AnalyticState::default();
    }

    pub(super) fn disable_named_windows(&mut self, clause: &'static str) {
        self.analytic.named_windows_disabled_in = Some(clause);
    }

    pub(super) fn reset_analytic(&mut self) {
        self.analytic = AnalyticState {
            named_windows: std::mem::take(&mut self.analytic.named_windows),
            named_windows_disabled_in: self.analytic.named_windows_disabled_in,
            ..AnalyticState::default()
        };
    }

    pub(super) fn has_analytic(&self) -> bool {
        self.analytic.has_analytic()
    }

    pub(super) fn resolve_match_recognize_window(
        &mut self,
        input: r::Scan,
        partition_by: Option<&ast::PartitionBy>,
        order_by: &ast::OrderBy,
        scope: &Scope,
    ) -> Result<(r::Scan, r::AnalyticFunctionGroup)> {
        self.begin_analytic();
        if let Some(partition_by) = partition_by {
            self.resolve_window_partition_by(
                partition_by,
                "MATCH_RECOGNIZE PARTITION BY clause",
                false,
                scope,
            )?;
        }
        self.resolve_window_order_by(order_by, "MATCH_RECOGNIZE ORDER BY clause", false, scope)?;
        let flattened = Flattened {
            partition_by,
            order_by: Some(order_by),
            frame: None,
            grouping: Some(partition_by.map_or(order_by.span, |partition_by| {
                partition_by.span.to(order_by.span)
            })),
        };
        self.group_for(&flattened);
        let r::Scan::Analytic(scan) = self.finish_analytic(input)? else {
            unreachable!("a MATCH_RECOGNIZE window always creates one analytic group");
        };
        let r::AnalyticScan {
            input,
            mut function_group_list,
            column_list: _,
        } = scan;
        let group = function_group_list
            .pop()
            .expect("the standalone window creates exactly one group");
        debug_assert!(function_group_list.is_empty());
        Ok((input.into_scan(), group))
    }

    pub(super) fn num_analytic_functions(&self) -> usize {
        self.analytic.num_analytic
    }

    pub(super) fn set_window_clause(&mut self, clause: &ast::WindowClause) -> Result<()> {
        let clause = self.window_clauses.find(clause);
        for definition in &clause.definitions {
            let window = self.flatten_window(&definition.window)?;
            let name = definition.name.name.to_ascii_lowercase();
            if self.analytic.named_windows.iter().any(|w| w.name == name) {
                return Err(Error::duplicate_name(
                    Some(definition.name.span),
                    format!("Duplicate window alias {}", definition.name.name),
                ));
            }
            self.analytic
                .named_windows
                .push(NamedWindow { name, window });
        }
        Ok(())
    }

    fn flatten_window<'w>(&self, spec: &'w ast::WindowSpecification) -> Result<Flattened<'w>>
    where
        'a: 'w,
    {
        let mut out = Flattened {
            partition_by: spec.partition_by.as_ref(),
            order_by: spec.order_by.as_ref(),
            frame: spec.frame.as_ref(),
            grouping: (spec.partition_by.is_some() || spec.order_by.is_some()).then_some(spec.span),
        };
        let Some(base) = &spec.name else {
            return Ok(out);
        };
        if let Some(clause) = self.analytic.named_windows_disabled_in {
            return Err(Error::invalid_clause(
                Some(base.span),
                format!("Cannot reference a named window in {clause}"),
            ));
        }
        let referenced = self
            .analytic
            .named_windows
            .iter()
            .find(|w| w.name.eq_ignore_ascii_case(&base.name))
            .map(|w| &w.window);
        let Some(referenced) = referenced else {
            return Err(Error::name_not_found(
                Some(base.span),
                format!("Unrecognized window alias {}", base.name),
            ));
        };
        if spec.partition_by.is_some() {
            return Err(Error::invalid_clause(
                Some(base.span),
                "If a window has a PARTITION BY, it cannot reference a named window",
            ));
        }
        if (spec.order_by.is_some() || spec.frame.is_some()) && referenced.frame.is_some() {
            return Err(Error::invalid_clause(
                Some(base.span),
                "If a window has an inline ORDER BY or window frame clause, it cannot reference \
                 another window that contains or inherits a window frame clause",
            ));
        }
        if let Some(order_by) = &spec.order_by
            && referenced.order_by.is_some()
        {
            return Err(Error::invalid_clause(
                Some(order_by.span),
                "If a window inherits an ORDER BY from its referenced window, it cannot have an \
                 inline ORDER BY",
            ));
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
        call: &ast::Expr,
        window: &ast::WindowSpecification,
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let ast::Expr::FunctionCall {
            name,
            chained_base,
            args,
            distinct,
            modifiers,
            hint: _,
            span: call_span,
        } = call
        else {
            return Err(Error::unsupported(
                "`OVER` on something other than a function call",
            ));
        };
        let base = chained_base.as_deref();
        let call_span = super::expr::call_error_span(base, name, *call_span);
        let span = super::expr::call_error_span(base, name, span);
        let args = super::expr::WrittenArguments::of(base, args);
        if self.enclosure.parameterless_body == Some(super::ParameterlessBody::ColumnDefault) {
            return Err(Error::invalid_clause(
                Some(span),
                super::column_default::AN_ANALYTIC_CALL,
            ));
        }
        match self.expr_context.analytic {
            AnalyticContext::Allowed => {}
            AnalyticContext::Forbidden => {
                return Err(Error::aggregate_or_analytic_not_allowed(
                    Some(span),
                    format!(
                        "Analytic function not allowed in {}",
                        self.expr_context.refusing_clause()
                    ),
                ));
            }
            AnalyticContext::InAnalyticArgument(at) => {
                return Err(Error::invalid_clause(
                    Some(at),
                    "Analytic function cannot be an argument of another analytic function",
                ));
            }
        }
        let null_handling = self.analytic_call_modifiers(modifiers.as_deref(), call_span)?;

        super::expr::special_args::reject_distinct_on_binary_stats(name, *distinct, span)?;

        let (path, error_mode) = Self::strip_safe_prefix(name);
        let found = AnalyticName::of(name, &path, error_mode);
        let user_defined = if found.builtin.is_none() {
            super::catalog_hit(self.catalog.find_function(&found.written), Some(call_span))?
        } else {
            None
        };
        let function = match user_defined {
            Some(function) => self
                .match_user_defined_analytic_call(function, &found, args, span, call_span, scope)?,
            None => {
                self.match_builtin_analytic_call(&found, args, *distinct, span, call_span, scope)?
            }
        };
        self.finish_windowed_call(
            WindowedCall {
                function,
                modifiers: modifiers.as_deref(),
                distinct: *distinct,
                null_handling,
                error_mode,
                span,
            },
            window,
            scope,
        )
    }

    /// Matches an OVER call to a catalog function that declares window support.
    fn match_user_defined_analytic_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        found: &AnalyticName<'_>,
        args: super::expr::WrittenArguments<'_>,
        span: Span,
        call_span: Span,
        scope: &Scope,
    ) -> Result<MatchedWindowFunction<'static>> {
        let Some(support) = function
            .catalog_function_options()
            .and_then(|options| options.window)
        else {
            return Err(user_defined_over_clause_not_supported(
                &found.path.to_sql(),
                function.kind(),
                call_span,
            ));
        };
        let resolved_args = self.resolve_analytic_arguments(args, span, scope)?;
        let written_names = super::expr::special_args::written_names(args);
        let matched =
            self.match_user_defined_call(&function, resolved_args, &written_names, span)?;
        Ok(MatchedWindowFunction {
            subject: WindowedFunction::Catalog(Arc::clone(&function)),
            support,
            matched: super::functions::ResolvedCall::of_user_defined(function, matched),
        })
    }

    /// Refuses an OVER call to an aggregate that a `SELECT WITH DIFFERENTIAL_PRIVACY` query looks
    /// up as its differential-privacy form, which has no window support. BigQuery resolves the
    /// arguments, though not the window, before refusing a registered form.
    fn refuse_differential_privacy_window(
        &mut self,
        function: BuiltinFunction,
        args: super::expr::WrittenArguments<'_>,
        span: Span,
        call_span: Span,
        scope: &Scope,
    ) -> Result<()> {
        let counted = super::aggregate::counted_aggregate(function, args);
        let Some(variant) = super::aggregate::differential_privacy_function(counted, call_span)?
        else {
            return Ok(());
        };
        // A COUNT(*) with named arguments after its star still writes the star.
        let args = if counted == function {
            args
        } else {
            args.after(1)
        };
        self.resolve_analytic_arguments(args, span, scope)?;
        Err(Error::invalid_clause(
            Some(call_span),
            format!(
                "{} does not support an OVER clause",
                super::functions::capitalized_qualified_sql_name(variant)
            ),
        ))
    }

    /// Matches an OVER call to an analytic builtin.
    fn match_builtin_analytic_call<'p>(
        &mut self,
        found: &AnalyticName<'p>,
        args: super::expr::WrittenArguments<'_>,
        distinct: bool,
        span: Span,
        call_span: Span,
        scope: &Scope,
    ) -> Result<MatchedWindowFunction<'p>> {
        let written_name =
            self.analytic_builtin_name(found, args.chained_base(), call_span, scope)?;
        let (rewritten, lookup, args) =
            super::expr::special_args::count_star_rewrite(written_name, args, distinct, span)?;
        let count_star = rewritten.is_some();
        let builtin = rewritten.or(found.builtin);
        if let Some(function) = builtin
            && self.privacy_mode() == Some(super::aggregate::PrivacyMode::DifferentialPrivacy)
        {
            self.refuse_differential_privacy_window(function, args, span, call_span, scope)?;
        }
        let window_support = builtin.and_then(BuiltinFunction::window);
        if window_support.is_none()
            && !builtin.is_some_and(BuiltinFunction::over_refusal_follows_argument_resolution)
        {
            if let Some(graph_scalar) = builtin.filter(|f| f.is_graph_scalar()) {
                // A graph function's arguments resolve as they would without the window,
                // PROPERTY_EXISTS's property name included.
                if graph_scalar == BuiltinFunction::PropertyExists {
                    super::graph::property_exists_arity(args, call_span)?;
                }
                self.resolve_graph_scalar_function(
                    graph_scalar,
                    written_name,
                    args,
                    call_span,
                    scope,
                )?;
                return Err(super::functions::over_clause_not_supported(
                    lookup, call_span,
                ));
            }
            if builtin.is_some_and(|f| f.is_scalar_call() || f.is_aggregate_call()) {
                // BigQuery resolves the arguments, though not the window, before refusing.
                self.resolve_analytic_arguments(args, span, scope)?;
                return Err(super::functions::over_clause_not_supported(
                    lookup, call_span,
                ));
            }
            return Err(Error::unsupported(format!(
                "analytic function call `{}`",
                written_name.to_ascii_uppercase()
            )));
        }
        let builtin = builtin.expect("an analytic function was resolved above");

        let binding = super::expr::special_args::bind_call_arguments(builtin, args);
        let resolved_args = self.resolve_analytic_arguments(args, span, scope)?;
        let Some(window_support) = window_support else {
            return Err(Error::invalid_clause(
                Some(call_span),
                format!(
                    "{} function cannot be used as an analytic function",
                    builtin.sql_name()
                ),
            ));
        };
        let super::functions::BoundCall {
            args: resolved_args,
            spans: arg_spans,
            named,
        } = super::functions::BoundCall {
            args: resolved_args,
            spans: args.iter().map(|arg| Some(arg.span())).collect::<Vec<_>>(),
            named: None,
        }
        .bind(
            binding?,
            builtin,
            lookup,
            args,
            call_span,
            super::functions::CallInput::WRITTEN,
        )?;
        let input = super::functions::CallInput::WRITTEN.with_named_opt(&named);
        let matched = super::functions::match_analytic_call(
            super::functions::Call {
                function: builtin,
                written_name: lookup,
                args: resolved_args,
                arg_span: &|index| arg_spans.get(index).copied().flatten(),
                span,
                env: self.fold_env(),
                input,
            },
            distinct,
        )?;
        Ok(MatchedWindowFunction {
            subject: WindowedFunction::Builtin {
                function: builtin,
                written_name,
                count_star,
            },
            support: window_support,
            matched,
        })
    }

    /// Refuses an OVER call's name that finds no usable builtin, answering the
    /// name the call is written as.
    fn analytic_builtin_name<'p>(
        &mut self,
        found: &AnalyticName<'p>,
        base: Option<&ast::Expr>,
        call_span: Span,
        scope: &Scope,
    ) -> Result<&'p str> {
        let last = found.written[found.written.len() - 1];
        match found.single {
            Some(simple) if !super::functions::is_bigquery_routine(simple) => {
                let not_found = super::functions::function_not_found(
                    simple,
                    &crate::lexer::keyword::to_identifier_literal(simple),
                    found.safe_qualifier,
                    call_span,
                );
                return Err(self.answer_refused_chained_name(base, simple, scope, not_found));
            }
            Some(_) => {}
            None => {
                if let Some(unported) = found.builtin.filter(|function| !function.is_resolvable()) {
                    let not_found =
                        super::functions::unresolvable_builtin_not_found(unported, call_span);
                    return Err(self.answer_refused_chained_name(base, last, scope, not_found));
                }
                if found.builtin.is_none() {
                    let not_found = Error::name_not_found(
                        Some(call_span),
                        format!("Function not found: {}", found.path.to_sql()),
                    );
                    return Err(if base.is_some() {
                        self.answer_refused_chained_name(base, last, scope, not_found)
                    } else {
                        self.suggest_parentheses_on_input_path(&found.written, not_found)
                    });
                }
            }
        }
        if let Some(refusal) = found
            .builtin
            .and_then(crate::product::unimplemented_function::rejected_at_the_function_name)
        {
            return Err(refusal);
        }
        if let Some(simple) = found.single {
            self.reject_chained_grouping(base, simple, scope, call_span)?;
        }
        let written_name = match found.single {
            Some(simple) => simple,
            None => found
                .builtin
                .expect("a qualified name holding no builtin was refused above")
                .name(),
        };
        if found.error_mode == r::ErrorMode::SafeErrorMode
            && found
                .builtin
                .is_some_and(BuiltinFunction::resolver_rejects_safe_prefix)
        {
            return Err(super::functions::safe_error_mode_not_supported(
                written_name,
                call_span,
            ));
        }
        Ok(written_name)
    }

    fn finish_windowed_call(
        &mut self,
        call: WindowedCall<'_>,
        window: &ast::WindowSpecification,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let WindowedCall {
            function:
                MatchedWindowFunction {
                    subject,
                    support: window_support,
                    matched,
                },
            modifiers,
            distinct,
            null_handling,
            error_mode,
            span,
        } = call;
        let where_expr = if let Some(where_clause) =
            modifiers.and_then(|modifiers| modifiers.where_clause.as_ref())
        {
            if subject.kind() != FunctionKind::Aggregate {
                return Err(Error::invalid_clause_argument(
                    Some(where_clause.span),
                    "WHERE modifier is not supported for non-aggregate function calls",
                ));
            }
            Some(self.resolve_aggregate_where_modifier(where_clause, scope)?)
        } else {
            None
        };

        let flattened = self.flatten_window(window)?;
        check_window_support(
            &subject,
            window_support,
            &flattened,
            distinct,
            matched.args(),
            span,
            window.span,
        )?;

        if let Some(partition_by) = flattened.partition_by {
            self.resolve_window_partition_by(partition_by, PARTITION_BY_CLAUSE, true, scope)?;
        }
        let ordering_type = match flattened.order_by {
            None => None,
            Some(order_by) => {
                self.resolve_window_order_by(order_by, WINDOW_ORDER_BY_CLAUSE, true, scope)?;
                self.analytic
                    .items(order_by.span)
                    .last()
                    .and_then(|item| item.expr.as_ref())
                    .map(|e| e.ty().clone())
            }
        };

        let window_frame = match flattened.frame {
            Some(frame) => Some(self.resolve_window_frame(
                frame,
                flattened.order_by,
                ordering_type.as_ref(),
                scope,
            )?),
            None if window_support.framing => Some(default_frame(flattened.order_by.is_some())),
            None => None,
        };

        if null_handling != r::NullHandlingModifier::DefaultNullHandling
            && !window_support.null_handling
        {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "IGNORE NULLS and RESPECT NULLS are not allowed for analytic function {}",
                    subject.sql_name()
                ),
            ));
        }

        self.analytic.num_analytic += 1;
        let ordinal = self.analytic.num_analytic;
        let mut call = super::functions::finish_analytic_call(
            matched,
            distinct,
            null_handling,
            window_frame,
            error_mode,
        );
        if let r::Expr::AnalyticFunctionCall(analytic) = &mut call {
            analytic.where_expr = where_expr;
        }

        let alias = self
            .expr_context
            .column_alias_for_top_level(span, || format!("$analytic{ordinal}"));
        let column = self.new_column_for_expr(ANALYTIC_PRODUCER, alias, &call);
        let has_aggregation = self.expr_findings(&call).0
            || [
                flattened.partition_by.map(|clause| clause.span),
                flattened.order_by.map(|clause| clause.span),
            ]
            .into_iter()
            .flatten()
            .any(|at| {
                self.analytic.items(at).iter().any(|item| {
                    item.expr
                        .as_ref()
                        .is_some_and(|expr| self.expr_findings(expr).0)
                })
            });
        if has_aggregation {
            self.analytic.aggregate_dependent_columns.push(column.id);
        }
        let group = self.group_for(&flattened);
        self.analytic.groups[group].calls.push(r::ComputedColumn {
            column: column.clone(),
            expr: call,
        });
        Ok(r::Expr::local_column_ref(column))
    }

    fn analytic_call_modifiers(
        &self,
        modifiers: Option<&ast::CallModifiers>,
        span: Span,
    ) -> Result<r::NullHandlingModifier> {
        let Some(modifiers) = modifiers else {
            return Ok(r::NullHandlingModifier::DefaultNullHandling);
        };
        let refuse = |at: Span, what: &str| {
            Err(Error::invalid_clause(
                Some(at),
                format!("{what} is not supported on analytic functions"),
            ))
        };
        if modifiers.group_by.is_some() || modifiers.having.is_some() {
            return Err(Error::invalid_clause(
                Some(span),
                "GROUP BY modifiers not supported on analytic function calls.",
            ));
        }
        if let Some(order_by) = &modifiers.order_by {
            return refuse(order_by.span, "ORDER BY in arguments");
        }
        if let Some(limit) = &modifiers.limit_offset {
            return refuse(limit.span, "LIMIT in arguments");
        }
        if let Some(having) = &modifiers.having_modifier {
            return refuse(having.span, "HAVING modifier");
        }
        if let Some(clamped) = &modifiers.clamped_between {
            return refuse(clamped.span, "CLAMPED BETWEEN");
        }
        Ok(null_handling_modifier(modifiers.null_handling))
    }

    fn group_for(&mut self, flattened: &Flattened<'_>) -> usize {
        let grouping = flattened.grouping;
        if let Some(at) = self
            .analytic
            .groups
            .iter()
            .position(|g| g.grouping == grouping)
        {
            return at;
        }
        self.analytic.groups.push(Group {
            grouping,
            partition_by: flattened.partition_by.map(|p| p.span),
            order_by: flattened.order_by.map(|o| o.span),
            calls: Vec::new(),
        });
        self.analytic.groups.len() - 1
    }

    fn resolve_window_partition_by(
        &mut self,
        partition_by: &ast::PartitionBy,
        clause: &'static str,
        allow_ordinals: bool,
        scope: &Scope,
    ) -> Result<()> {
        if self.analytic.resolved(partition_by.span) {
            return Ok(());
        }
        let hints = self.resolve_hint(partition_by.hint.as_ref())?;
        let mut items = Vec::with_capacity(partition_by.exprs.len());
        for expr in &partition_by.exprs {
            let resolved = self.resolve_window_expression(expr, clause, allow_ordinals, scope)?;
            if let Some(what) = types::unpartitionable_description(resolved.ty()) {
                return Err(Error::type_mismatch(
                    Some(expr.span()),
                    format!("Partitioning by expressions of type {what} is not allowed"),
                ));
            }
            let alias = window_item_alias(&resolved, expr);
            items.push(WindowExpr {
                expr: Some(resolved),
                alias,
                is_descending: false,
                null_order: r::NullOrderMode::Unspecified,
            });
        }
        self.analytic.windows.push(WindowClauseInfo {
            at: partition_by.span,
            hints,
            items,
        });
        Ok(())
    }

    fn resolve_window_order_by(
        &mut self,
        order_by: &ast::OrderBy,
        clause: &'static str,
        allow_ordinals: bool,
        scope: &Scope,
    ) -> Result<()> {
        if self.analytic.resolved(order_by.span) {
            return Ok(());
        }
        let hints = self.resolve_hint(order_by.hint.as_ref())?;
        let mut items = Vec::with_capacity(order_by.items.len());
        for item in &order_by.items {
            let resolved =
                self.resolve_window_expression(&item.expr, clause, allow_ordinals, scope)?;
            if !types::supports_ordering(resolved.ty()) {
                return Err(Error::type_mismatch(
                    Some(item.span),
                    format!(
                        "Ordering by expressions of type {} is not allowed",
                        resolved.ty().external_name()
                    ),
                ));
            }
            let alias = window_item_alias(&resolved, &item.expr);
            items.push(WindowExpr {
                expr: Some(resolved),
                alias,
                is_descending: matches!(item.direction, ast::OrderingDirection::Desc),
                null_order: null_order_mode(item.null_order.as_ref()),
            });
        }
        for item in &order_by.items {
            super::reject_order_by_collate(item)?;
        }
        self.analytic.windows.push(WindowClauseInfo {
            at: order_by.span,
            hints,
            items,
        });
        Ok(())
    }

    fn window_operand_context(&self, clause: &'static str) -> ExprContext {
        ExprContext {
            clause,
            allows_aggregation: self.expr_context.allows_aggregation,
            analytic: AnalyticContext::Forbidden,
            post_group_by: self.expr_context.post_group_by,
            ..ExprContext::default()
        }
    }

    fn resolve_window_expression(
        &mut self,
        expr: &ast::Expr,
        clause: &'static str,
        allow_ordinals: bool,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let resolved = self.in_context(self.window_operand_context(clause), |a| {
            a.resolve_expr(expr, scope)
        })?;
        if check_window_ordinal(&resolved, expr.span(), clause, allow_ordinals)? {
            self.add_deprecation_warning(
                expr.span(),
                DeprecationKind::OrdinalsInOverClause,
                "Ordinals in the order clause are deprecated",
            );
        }
        Ok(resolved)
    }

    fn resolve_window_frame(
        &mut self,
        frame: &ast::WindowFrame,
        order_by: Option<&ast::OrderBy>,
        ordering_type: Option<&crate::types::Type>,
        scope: &Scope,
    ) -> Result<r::WindowFrame> {
        let unit = match frame.unit {
            ast::FrameUnit::Rows => r::FrameUnit::Rows,
            ast::FrameUnit::Range => r::FrameUnit::Range,
        };
        let mut target = None;
        if unit == r::FrameUnit::Range {
            self.validate_range_window(frame, order_by)?;
            if order_by.is_some() {
                target = ordering_type;
            }
        }
        let start = self.resolve_frame_boundary(&frame.start, unit, target, scope)?;
        let end = match &frame.end {
            Some(end) => self.resolve_frame_boundary(end, unit, target, scope)?,
            None => r::WindowFrameExpr::CurrentRow,
        };
        let resolved = r::WindowFrame { unit, start, end };
        validate_frame_size(frame, &resolved)?;
        Ok(resolved)
    }

    fn validate_range_window(
        &self,
        frame: &ast::WindowFrame,
        order_by: Option<&ast::OrderBy>,
    ) -> Result<()> {
        let at = Some(frame.span);
        let Some(order_by) = order_by else {
            let start = frame.start.boundary;
            let end = frame.end.as_ref().map(|e| e.boundary);
            if start == ast::BoundaryType::UnboundedPreceding
                && end == Some(ast::BoundaryType::UnboundedFollowing)
            {
                return Ok(());
            }
            let Some(end) = end else {
                return invalid_clause(
                    at,
                    "A RANGE-based window without ORDER BY includes all rows in the window frame \
                     so only RANGE BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING syntax is \
                     supported",
                );
            };
            let is_offset = |b: ast::BoundaryType| {
                matches!(
                    b,
                    ast::BoundaryType::OffsetPreceding | ast::BoundaryType::OffsetFollowing
                )
            };
            if is_offset(start) || is_offset(end) {
                return invalid_clause(
                    at,
                    "A RANGE-based window including an OFFSET PRECEDING or OFFSET FOLLOWING \
                     window frame boundary requires an ORDER BY",
                );
            }
            return invalid_clause(
                at,
                "A RANGE-based window without ORDER BY cannot include a CURRENT ROW window frame \
                 boundary since all rows are included in the window frame. Remove the RANGE \
                 clause or use RANGE BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING",
            );
        };
        let has_offset =
            frame.start.offset.is_some() || frame.end.as_ref().is_some_and(|e| e.offset.is_some());
        if !has_offset {
            return Ok(());
        }
        let items = self.analytic.items(order_by.span);
        if items.len() != 1 {
            return Err(Error::invalid_clause(
                Some(order_by.span),
                "A RANGE-based window with OFFSET PRECEDING or OFFSET FOLLOWING boundaries must \
                 have exactly one ORDER BY key",
            ));
        }
        let ty = items[0]
            .expr
            .as_ref()
            .expect("a window expression's resolution is only taken at scan-creation time")
            .ty();
        if !ty.is_numeric() {
            return Err(Error::type_mismatch(
                Some(order_by.span),
                format!(
                    "ORDER BY key must be numeric in a RANGE-based window with OFFSET PRECEDING \
                     or OFFSET FOLLOWING boundaries, but has type {}",
                    ty.short_type_name()
                ),
            ));
        }
        Ok(())
    }

    fn resolve_frame_boundary(
        &mut self,
        boundary: &ast::WindowFrameExpr,
        unit: r::FrameUnit,
        ordering_type: Option<&crate::types::Type>,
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
        let at = Some(boundary.span);
        let resolved = self.in_context(self.window_operand_context("window frame"), |a| {
            a.resolve_expr(offset, scope)
        })?;
        let target = match unit {
            r::FrameUnit::Rows => crate::types::Type::Int64,
            r::FrameUnit::Range => ordering_type
                .expect("a RANGE offset without an ordering key is refused above")
                .clone(),
        };
        if !matches!(
            resolved,
            r::Expr::Literal { .. } | r::Expr::Parameter { .. }
        ) {
            if matches!(
                value::declined_fold_over_literal(&resolved, self.fold_env())?,
                value::Declined::Fold { .. }
            ) && types::implicitly_coerces_to(&resolved, &target)?
            {
                return Err(Error::unsupported(
                    "a window framing expression that is a CAST this emulator cannot constant-fold, \
                     so the value upstream checks for NULL and for a negative offset is unknown",
                ));
            }
            return Err(Error::invalid_clause(
                at,
                "Window framing expression must be a literal or parameter",
            ));
        }
        let coerced = self.coerce_window_offset(resolved, &target, at, unit)?;
        if let r::Expr::Literal { value, .. } = &coerced {
            if matches!(value, r::Value::Null) {
                return Err(Error::invalid_clause_argument(
                    at,
                    "Window framing expression cannot be NULL",
                ));
            }
            if is_negative(value) {
                return Err(Error::invalid_clause_argument(
                    at,
                    "Window framing expression cannot evaluate to a negative value",
                ));
            }
        }
        Ok(framed(coerced))
    }

    pub(super) fn resolve_qualify(
        &mut self,
        qualify: &ast::Qualify,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let aggregating = self.aggregates();
        let context = ExprContext {
            clause: "QUALIFY clause",
            allows_aggregation: true,
            analytic: AnalyticContext::Allowed,
            post_group_by: aggregating,
            ..ExprContext::default()
        };
        let resolved = self.in_context(context, |a| a.resolve_expr(&qualify.expr, scope))?;
        let predicate = self.coerce_to_bool(resolved, "QUALIFY clause", qualify.expr.span())?;
        if !self.analytic.has_analytic() {
            return Err(Error::invalid_clause(
                Some(qualify.expr.span()),
                "The QUALIFY clause requires analytic function to be present",
            ));
        }
        Ok(predicate)
    }

    pub(super) fn finish_analytic(&mut self, input: r::Scan) -> Result<r::Scan> {
        if !self.analytic.has_analytic() {
            self.analytic = AnalyticState::default();
            return Ok(input);
        }
        let state = std::mem::take(&mut self.analytic);
        let mut computed: Vec<r::ComputedColumn> = Vec::new();
        let mut keys: Vec<(Span, Vec<r::KeyColumnRef>)> = Vec::new();
        let mut num_partitioning = 0;
        let mut num_ordering = 0;
        let mut windows = state.windows;
        for group in &state.groups {
            for (at, producer, counter) in [
                (group.partition_by, PARTITION_BY_PRODUCER, true),
                (group.order_by, super::ORDER_BY_PRODUCER, false),
            ] {
                let Some(at) = at else { continue };
                if keys.iter().any(|(seen, _)| *seen == at) {
                    continue;
                }
                let items = windows
                    .iter_mut()
                    .find(|w| w.at == at)
                    .map(|w| &mut w.items)
                    .expect("every clause a group names was resolved when the call resolved");
                let mut minted = Vec::with_capacity(items.len());
                for item in items.iter_mut() {
                    if counter {
                        num_partitioning += 1;
                    } else {
                        num_ordering += 1;
                    }
                    let generated = || {
                        if counter {
                            format!("$partitionbycol{num_partitioning}")
                        } else {
                            format!("$orderbycol{num_ordering}")
                        }
                    };
                    let expr = item
                        .expr
                        .take()
                        .expect("a clause is visited once, so its expressions are taken once");
                    let key = match expr {
                        r::Expr::ColumnRef {
                            column,
                            is_correlated,
                        } => r::KeyColumnRef {
                            column,
                            is_correlated,
                        },
                        expr => {
                            let name = item.alias.take().unwrap_or_else(generated);
                            let column = self.new_column_for_expr(producer, name, &expr);
                            computed.push(r::ComputedColumn {
                                column: column.clone(),
                                expr,
                            });
                            r::KeyColumnRef::local(column)
                        }
                    };
                    minted.push(key);
                }
                keys.push((at, minted));
            }
        }
        let passed_through: Vec<r::ResolvedColumn> = input.column_list().to_vec();
        let input = super::wrap_in_project(input, computed);

        let keys_of = |at: Span| -> Vec<r::KeyColumnRef> {
            keys.iter()
                .find(|(seen, _)| *seen == at)
                .map_or_default(|(_, c)| c.clone())
        };
        let hints_of = |at: Span| -> Vec<r::ResolvedOption> {
            windows
                .iter()
                .find(|w| w.at == at)
                .map_or_default(|w| w.hints.clone())
        };
        let items_of = |at: Span| -> Vec<(bool, r::NullOrderMode)> {
            windows.iter().find(|w| w.at == at).map_or_default(|w| {
                w.items
                    .iter()
                    .map(|i| (i.is_descending, i.null_order))
                    .collect()
            })
        };

        let mut function_group_list = Vec::with_capacity(state.groups.len());
        for group in state.groups {
            let partition_by = group.partition_by.map(|at| r::WindowPartitioning {
                hint_list: hints_of(at),
                partition_by_list: keys_of(at),
            });
            let order_by = group.order_by.map(|at| r::WindowOrdering {
                hint_list: hints_of(at),
                order_by_item_list: keys_of(at)
                    .into_iter()
                    .zip(items_of(at))
                    .map(|(key, (is_descending, null_order))| {
                        order_by_item(key, is_descending, null_order)
                    })
                    .collect(),
            });
            function_group_list.push(r::AnalyticFunctionGroup {
                partition_by,
                order_by,
                analytic_function_list: group.calls,
            });
        }
        let column_list = passed_through
            .into_iter()
            .chain(
                function_group_list
                    .iter()
                    .flat_map(|g| g.analytic_function_list.iter())
                    .map(|cc| cc.column.clone()),
            )
            .collect();
        Ok(r::Scan::Analytic(r::AnalyticScan {
            input: r::ScanSpine::new(input),
            function_group_list,
            column_list,
        }))
    }
}

fn check_window_ordinal(
    resolved: &r::Expr,
    at: Span,
    clause: &'static str,
    allow_ordinals: bool,
) -> Result<bool> {
    if !matches!(
        resolved,
        r::Expr::Literal {
            value: r::Value::Int64(_),
            ty: crate::types::Type::Int64,
            has_explicit_type: false,
            ..
        }
    ) {
        return Ok(false);
    }
    if !allow_ordinals {
        return Err(Error::invalid_clause(
            Some(at),
            format!("Ordinals are not allowed in {clause}"),
        ));
    }
    Ok(true)
}

fn invalid_clause(at: Option<Span>, message: impl Into<String>) -> Result<()> {
    Err(Error::invalid_clause(at, message))
}

fn window_item_alias(resolved: &r::Expr, expr: &ast::Expr) -> Option<String> {
    match resolved {
        r::Expr::ColumnRef { .. } => None,
        _ => implicit_field_name(expr).map(str::to_owned),
    }
}

/// An OVER call's name, stripped of `SAFE.`.
struct AnalyticName<'p> {
    path: &'p ast::PathExpression,
    written: Vec<&'p str>,
    /// The name, when written as one part holding no dot.
    single: Option<&'p str>,
    builtin: Option<BuiltinFunction>,
    safe_qualifier: Option<&'p str>,
    error_mode: r::ErrorMode,
}

impl<'p> AnalyticName<'p> {
    fn of(
        unstripped: &'p ast::PathExpression,
        path: &'p ast::PathExpression,
        error_mode: r::ErrorMode,
    ) -> Self {
        let written = super::name_strs(path);
        let single = (written.len() == 1 && !written[0].contains('.')).then_some(written[0]);
        let builtin = match single {
            Some(simple) => BuiltinFunction::lookup_by_name_or_alias(simple),
            None => BuiltinFunction::lookup(&written),
        };
        AnalyticName {
            path,
            written,
            single,
            builtin,
            safe_qualifier: Analyzer::safe_qualifier(unstripped),
            error_mode,
        }
    }
}

enum WindowedFunction<'a> {
    Builtin {
        function: BuiltinFunction,
        written_name: &'a str,
        count_star: bool,
    },
    Catalog(Arc<dyn UserDefinedFunction>),
}

impl WindowedFunction<'_> {
    fn name(&self) -> String {
        match self {
            WindowedFunction::Builtin { function, .. } => function.name().to_owned(),
            WindowedFunction::Catalog(function) => function.name_path().join("."),
        }
    }

    fn sql_name(&self) -> String {
        match self {
            WindowedFunction::Builtin {
                function,
                count_star: true,
                ..
            } => function.sql_name(),
            WindowedFunction::Builtin { written_name, .. } => written_name.to_ascii_uppercase(),
            WindowedFunction::Catalog(function) => function.sql_name(),
        }
    }

    fn kind(&self) -> FunctionKind {
        match self {
            WindowedFunction::Builtin { function, .. } => function.kind(),
            WindowedFunction::Catalog(function) => function.kind(),
        }
    }

    fn supports_distinct(&self) -> bool {
        match self {
            WindowedFunction::Builtin { function, .. } => function.supports_distinct_modifier(),
            WindowedFunction::Catalog(_) => true,
        }
    }
}

/// The function an OVER call names, matched against its arguments.
struct MatchedWindowFunction<'a> {
    subject: WindowedFunction<'a>,
    support: WindowSupport,
    matched: super::functions::ResolvedCall,
}

struct WindowedCall<'a> {
    function: MatchedWindowFunction<'a>,
    modifiers: Option<&'a ast::CallModifiers>,
    distinct: bool,
    null_handling: r::NullHandlingModifier,
    error_mode: r::ErrorMode,
    span: Span,
}

fn check_window_support(
    function: &WindowedFunction<'_>,
    support: WindowSupport,
    window: &Flattened<'_>,
    distinct: bool,
    args: &[r::Expr],
    span: Span,
    window_span: Span,
) -> Result<()> {
    match &window.order_by {
        None if support.ordering == WindowOrdering::Required => {
            return invalid_clause(
                Some(window_span),
                format!(
                    "Window ORDER BY is required for analytic function {}",
                    function.name()
                ),
            );
        }
        Some(order_by) if support.ordering == WindowOrdering::Unsupported => {
            return invalid_clause(
                Some(order_by.span),
                format!(
                    "Window ORDER BY is not allowed for analytic function {}",
                    function.name()
                ),
            );
        }
        _ => {}
    }
    if let Some(frame) = &window.frame
        && !support.framing
    {
        return invalid_clause(
            Some(frame.span),
            format!(
                "Window framing clause is not allowed for analytic function {}",
                function.name()
            ),
        );
    }
    if !distinct {
        return Ok(());
    }
    if args.is_empty() {
        return invalid_clause(
            Some(span),
            "DISTINCT function call with no arguments not possible",
        );
    }
    super::aggregate::reject_ungroupable_distinct_argument(
        args,
        super::aggregate::DistinctSubject::AnalyticAggregate,
        span,
    )?;
    if function.kind() != FunctionKind::Aggregate || !function.supports_distinct() {
        return invalid_clause(
            Some(span),
            format!(
                "DISTINCT is not allowed for analytic function {}",
                function.name()
            ),
        );
    }
    if let Some(order_by) = &window.order_by {
        return invalid_clause(
            Some(order_by.span),
            "Window ORDER BY is not allowed if DISTINCT is specified",
        );
    }
    if let Some(frame) = &window.frame {
        return invalid_clause(
            Some(frame.span),
            "Window framing clause is not allowed if DISTINCT is specified",
        );
    }
    Ok(())
}

fn default_frame(has_order_by: bool) -> r::WindowFrame {
    if has_order_by {
        r::WindowFrame {
            unit: r::FrameUnit::Range,
            start: r::WindowFrameExpr::UnboundedPreceding,
            end: r::WindowFrameExpr::CurrentRow,
        }
    } else {
        r::WindowFrame {
            unit: r::FrameUnit::Rows,
            start: r::WindowFrameExpr::UnboundedPreceding,
            end: r::WindowFrameExpr::UnboundedFollowing,
        }
    }
}

fn validate_frame_size(ast_frame: &ast::WindowFrame, frame: &r::WindowFrame) -> Result<()> {
    let start_at = Some(ast_frame.start.span);
    let end_at = ast_frame.end.as_ref().map(|e| e.span);
    let (start, end) = (frame.start.boundary_type(), frame.end.boundary_type());
    match start {
        r::BoundaryType::UnboundedFollowing => {
            return invalid_clause(
                start_at,
                "Starting window framing expression cannot be UNBOUNDED FOLLOWING",
            );
        }
        r::BoundaryType::CurrentRow if end == r::BoundaryType::OffsetPreceding => {
            return invalid_clause(
                end_at,
                format!(
                    "Starting window framing expression cannot be {} when the ending window \
                     framing expression is {}",
                    start.label(),
                    end.label()
                ),
            );
        }
        r::BoundaryType::OffsetFollowing => {
            if end_at.is_none() {
                return invalid_clause(
                    start_at,
                    format!(
                        "Starting window framing expression cannot be {} because the implicit \
                         ending window framing expression is {}",
                        start.label(),
                        end.label()
                    ),
                );
            }
            if matches!(
                end,
                r::BoundaryType::OffsetPreceding | r::BoundaryType::CurrentRow
            ) {
                return invalid_clause(
                    end_at,
                    format!(
                        "Ending window framing expression cannot be {} when the starting window \
                         framing expression is {}",
                        end.label(),
                        start.label()
                    ),
                );
            }
        }
        _ => {}
    }
    if end == r::BoundaryType::UnboundedPreceding {
        return invalid_clause(
            end_at,
            "Ending window framing expression cannot be UNBOUNDED PRECEDING",
        );
    }
    Ok(())
}

fn is_negative(value: &r::Value) -> bool {
    match value {
        r::Value::Int64(v) => *v < 0,
        r::Value::Float64(v) => *v < 0.0,
        r::Value::Decimal(image) => image.starts_with('-'),
        _ => false,
    }
}

impl Analyzer<'_> {
    fn coerce_window_offset(
        &self,
        expr: r::Expr,
        target: &crate::types::Type,
        at: Option<Span>,
        unit: r::FrameUnit,
    ) -> Result<r::Expr> {
        self.coerce_expr_to_type(
            expr,
            target,
            types::CoercionMode::ImplicitCoercion,
            at,
            AnalysisKind::TypeMismatch,
            &|target, found| match unit {
                r::FrameUnit::Rows => format!(
                    "Window framing expression for ROWS can only be of integer type, but has \
                     type {found}"
                ),
                r::FrameUnit::Range => format!(
                    "Window framing expression has type {found} that cannot coerce to the type \
                     of the ORDER BY expression, which is {target}"
                ),
            },
        )
    }
}

fn user_defined_over_clause_not_supported(written: &str, kind: FunctionKind, span: Span) -> Error {
    let subject = match kind {
        FunctionKind::Aggregate => "Aggregate function",
        _ => "Function",
    };
    Error::invalid_clause(
        Some(span),
        format!("{subject} {written} does not support an OVER clause"),
    )
}

#[cfg(test)]
mod ordinal_tests {
    use super::*;
    use crate::dialect::ErrorExt as _;
    use crate::types::Type;

    fn literal(value: r::Value, ty: Type, has_explicit_type: bool) -> r::Expr {
        r::Expr::Literal {
            value,
            ty,
            has_explicit_type,
            float_literal_id: r::FloatLiteralId::default(),
        }
    }

    #[test]
    fn match_recognize_window_ordinals_are_rejected_with_the_clause_name() {
        let sql = "MATCH_RECOGNIZE(ORDER BY 1)";
        let at = Span::new(25, 26);
        let ordinal = literal(r::Value::Int64(1), Type::Int64, false);

        for clause in [
            "MATCH_RECOGNIZE PARTITION BY clause",
            "MATCH_RECOGNIZE ORDER BY clause",
        ] {
            let error = check_window_ordinal(&ordinal, at, clause, false)
                .unwrap_err()
                .with_source(sql);
            assert_eq!(error.analysis_kind(), Some(AnalysisKind::InvalidClause));
            assert_eq!(
                error.upstream_string(),
                format!("ERROR: Ordinals are not allowed in {clause} [at 1:26]")
            );
        }
    }

    #[test]
    fn only_an_implicit_non_null_int64_literal_is_an_ordinal() {
        let at = Span::new(0, 1);
        let implicit = literal(r::Value::Int64(0), Type::Int64, false);
        assert!(check_window_ordinal(&implicit, at, "unused", true).unwrap());

        for resolved in [
            literal(r::Value::Int64(1), Type::Int64, true),
            literal(r::Value::Null, Type::Int64, false),
            literal(r::Value::Float64(1.0), Type::Float64, false),
        ] {
            assert!(!check_window_ordinal(&resolved, at, "unused", false).unwrap());
        }
    }
}
