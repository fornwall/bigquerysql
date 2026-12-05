use super::special_args;
use crate::BuiltinFunction;
use crate::analyzer::types::{add_cast_or_convert_literal, implicitly_coerces_to};
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ascii;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::function::Dispatch;
use crate::resolved as r;
use crate::to_identifier_literal;

#[derive(Clone, Copy)]
pub(in crate::analyzer) struct WrittenArguments<'a> {
    chained_base: Option<&'a ast::Expr>,
    inside_the_parentheses: &'a [ast::Expr],
}

impl<'a> WrittenArguments<'a> {
    pub(in crate::analyzer) fn of(
        chained_base: Option<&'a ast::Expr>,
        inside_the_parentheses: &'a [ast::Expr],
    ) -> Self {
        WrittenArguments {
            chained_base,
            inside_the_parentheses,
        }
    }

    pub(in crate::analyzer) fn none() -> Self {
        WrittenArguments::of(None, &[])
    }

    pub(in crate::analyzer) fn len(self) -> usize {
        usize::from(self.chained_base.is_some()) + self.inside_the_parentheses.len()
    }

    pub(in crate::analyzer) fn get(self, index: usize) -> Option<&'a ast::Expr> {
        match (self.chained_base, index) {
            (Some(base), 0) => Some(base),
            (Some(_), index) => self.inside_the_parentheses.get(index - 1),
            (None, index) => self.inside_the_parentheses.get(index),
        }
    }

    pub(in crate::analyzer) fn first(self) -> Option<&'a ast::Expr> {
        self.get(0)
    }

    pub(in crate::analyzer) fn iter(self) -> impl Iterator<Item = &'a ast::Expr> + Clone {
        self.chained_base
            .into_iter()
            .chain(self.inside_the_parentheses.iter())
    }

    pub(in crate::analyzer) fn after(self, dropped: usize) -> Self {
        match self.chained_base {
            Some(_) if dropped == 0 => self,
            Some(_) => WrittenArguments::of(None, &self.inside_the_parentheses[dropped - 1..]),
            None => WrittenArguments::of(None, &self.inside_the_parentheses[dropped..]),
        }
    }
}

pub(in crate::analyzer) fn call_error_span(
    chained_base: Option<&ast::Expr>,
    name: &ast::PathExpression,
    whole: Span,
) -> Span {
    if chained_base.is_some() {
        name.span
    } else {
        whole
    }
}

fn reject_unchainable_modifiers(modifiers: Option<&ast::CallModifiers>, span: Span) -> Result<()> {
    let Some(modifiers) = modifiers else {
        return Ok(());
    };
    let refused = if modifiers.group_by.is_some() {
        "multi-level aggregation"
    } else if modifiers.clamped_between.is_some() {
        "CLAMPED BETWEEN"
    } else {
        return Ok(());
    };
    Err(Error::invalid_clause(
        Some(span),
        format!("Chained function call cannot use {refused}"),
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Spelling {
    Chained,
    OnAnInputPath,
}

fn refuses_a_chained_call(path: &[&str]) -> bool {
    matches!(path, [only] if only.eq_ignore_ascii_case("grouping"))
}

fn chained_call_not_supported(written_name: &str, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "Function {} does not support chained function calls",
            to_identifier_literal(written_name)
        ),
    )
}

pub(in crate::analyzer) struct UserDefinedMatch {
    pub(in crate::analyzer) args: Vec<r::Expr>,
    pub(in crate::analyzer) signature: r::CallSignature,
    pub(in crate::analyzer) ty: crate::types::Type,
    pub(in crate::analyzer) not_aggregate_at: Vec<usize>,
    pub(in crate::analyzer) written_at: Vec<usize>,
}

fn unbindable_user_defined_call(
    function: &dyn crate::UserDefinedFunction,
    misplaced: &functions::Misplaced<'_>,
) -> Error {
    if let Some(options) = function.name_options() {
        return misplaced.refusal(&options.full_name(&function.name_path().join(".")));
    }
    let spelling = match misplaced {
        functions::Misplaced::RepeatedName(_) => "a named argument repeated",
        functions::Misplaced::PositionalAfterNamed { .. } => {
            "a positional argument after a named one"
        }
    };
    Error::unsupported(format!(
        "{spelling} in a call to user-defined function `{}`: BigQuery's refusal names the \
         routine's function group (`Lazy_resolution_function`, `js` or \
         `Templated_SQL_Function`), which the catalog does not expose",
        function.name_path().join("."),
    ))
}

fn user_defined_slots(
    function: &dyn crate::UserDefinedFunction,
    written: &[Option<functions::WrittenName<'_>>],
    parameters: &[crate::UserDefinedArgumentInfo],
    slot_names: &[Option<&str>],
) -> std::result::Result<Vec<usize>, String> {
    if written.iter().any(Option::is_some)
        && parameters
            .iter()
            .any(|parameter| parameter.cardinality != crate::ArgumentCardinality::Required)
    {
        return Err(format!(
            "this emulator binds a named argument only to a required slot, and `{}` declares one \
             that is optional or repeated",
            function.name_path().join(".")
        ));
    }
    functions::bind_to_slot_names(written, slot_names)
}

fn no_matching_user_defined_signature(
    function: &dyn crate::UserDefinedFunction,
    args: &[r::Expr],
    written: &[Option<functions::WrittenName<'_>>],
    mismatches: &[String],
    span: Span,
) -> Error {
    let path = function.name_path().join(".");
    let options = function.name_options();
    let name = function.sql_name();
    let signature_name =
        options.map_or_else(|| path.clone(), |options| options.signature_name(&path));
    let kind = match function.kind() {
        crate::FunctionKind::Scalar => "function",
        crate::FunctionKind::Analytic => "analytic function",
        crate::FunctionKind::Aggregate => "aggregate function",
    };
    let mut message = functions::message::no_matching_user_defined_call(kind, &name, args, written);
    let by_name = written.iter().any(Option::is_some);
    for (signature, mismatch) in function.signatures().iter().zip(mismatches) {
        let arguments: Vec<String> = signature
            .arguments
            .iter()
            .map(
                |argument| match argument.name.as_deref().filter(|_| by_name) {
                    Some(name) => format!("[{name}=>]{}", argument.ty.short_type_name()),
                    None => argument.ty.short_type_name(),
                },
            )
            .collect();
        message.push_str(&format!(
            "\n  Signature: {signature_name}({})",
            arguments.join(", ")
        ));
        for line in mismatch.split('\n') {
            message.push_str("\n    ");
            message.push_str(line);
        }
    }
    Error::no_matching_signature(Some(span), message)
}

enum CallTarget {
    Graph(BuiltinFunction),
    Aggregate(BuiltinFunction),
    Analytic(BuiltinFunction),
    Scalar(BuiltinFunction),
    UserAggregate(std::sync::Arc<dyn crate::UserDefinedFunction>),
    UserAnalytic(std::sync::Arc<dyn crate::UserDefinedFunction>),
    UserScalar(std::sync::Arc<dyn crate::UserDefinedFunction>),
}

struct PreparedCall<'a> {
    path: &'a ast::PathExpression,
    target: CallTarget,
    name: &'a str,
    args: WrittenArguments<'a>,
    distinct: bool,
    span: Span,
    error_mode: r::ErrorMode,
    modifiers: Option<&'a ast::CallModifiers>,
    hint_list: Vec<r::ResolvedOption>,
}

impl Analyzer<'_> {
    pub(super) fn resolve_function_call(
        &mut self,
        call: &ast::Expr,
        scope: &Scope,
    ) -> Result<r::Expr> {
        if let Some(resolved) = self.resolve_match_recognize_special_call(call, scope)? {
            return Ok(resolved);
        }
        let ast::Expr::FunctionCall { hint, .. } = call else {
            unreachable!("only a function call reaches this resolver");
        };
        let hint_list = self.resolve_hint(hint.as_deref())?;
        let prepared = self.prepare_written_call(call, scope, hint_list)?;
        self.resolve_prepared_call(prepared, scope)
    }

    fn prepare_written_call<'a>(
        &mut self,
        call: &'a ast::Expr,
        scope: &Scope,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<PreparedCall<'a>> {
        let ast::Expr::FunctionCall {
            name,
            chained_base,
            args,
            distinct,
            modifiers,
            hint: _,
            span,
        } = call
        else {
            unreachable!("only `resolve_function_call` calls this");
        };
        let modifiers = modifiers.as_deref();
        let distinct = *distinct;
        let base = chained_base.as_deref();
        let span = call_error_span(base, name, *span);
        if base.is_some() {
            reject_unchainable_modifiers(modifiers, span)?;
        }
        let args = WrittenArguments::of(base, args);
        special_args::reject_distinct_on_binary_stats(name, distinct, span)?;
        if name.names.len() == 1
            && let Some(err) = wrapper_is_not_a_function(&name.names[0].name, span)
        {
            return Err(err);
        }
        let safe_qualifier = Self::safe_qualifier(name);
        let (path, error_mode) = Self::strip_safe_prefix(name);
        let single = (path.names.len() == 1).then(|| path.names[0].name.as_str());
        if self.expr_context.is_graph_measure
            && single.is_some_and(|name| name.eq_ignore_ascii_case("AGG"))
        {
            return Err(Error::unsupported(
                "derived graph measures referencing other measures",
            ));
        }
        let qualified = single.is_none_or(|name| name.contains('.'));
        let path_names = qualified.then(|| {
            path.names
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>()
        });
        let one_part = single.filter(|_| !qualified).map(|name| [name]);
        let function = single
            .and_then(BuiltinFunction::lookup_by_name_or_alias)
            .or_else(|| path_names.as_deref().and_then(BuiltinFunction::lookup));
        if self.resolving_request_option
            && let Some(function) = function
            && function.option_constant_expression_support()
                == crate::function::OptionConstantExpressionSupport::Unavailable
        {
            return Err(Error::name_not_found(
                Some(span),
                format!(
                    "Function not found: {}",
                    function.name().to_ascii_uppercase()
                ),
            ));
        }
        let function_name = single
            .map(|_| {
                name.names
                    .last()
                    .expect("a call name has a component")
                    .name
                    .as_str()
            })
            .or_else(|| function.map(BuiltinFunction::name));
        let user_defined = if function.is_some()
            || qualified && error_mode == r::ErrorMode::SafeErrorMode
        {
            None
        } else {
            let written_names: &[&str] = match (path_names.as_deref(), one_part.as_ref()) {
                (Some(names), _) => names,
                (None, Some(name)) => name,
                (None, None) => unreachable!(
                    "`qualified` is false only for a one-part name, which `single` then holds"
                ),
            };
            let names = crate::written_path_segments(written_names);
            match (self.templated_function_project, names.as_ref()) {
                (Some(_), [_]) => None,
                (Some(project), [dataset, name]) => crate::analyzer::catalog_hit(
                    self.catalog.find_function(&[project, dataset, name]),
                    None,
                )?,
                _ => crate::analyzer::catalog_hit(self.catalog.find_function(written_names), None)?,
            }
        };
        if let Some(function) = &user_defined {
            self.reads_a_stored_body = true;
            self.catalog
                .read_stored_body(crate::catalog::StoredBodyRead::CalledFunction(&**function))?;
        }
        if let Some(n) = single
            && !n.contains('.')
            && function.is_none()
            && user_defined.is_none()
            && !functions::is_table_valued_routine(n)
        {
            let not_found = functions::function_not_found(n, &path.to_sql(), safe_qualifier, span);
            return Err(self.answer_for_a_refused_chained_name(base, n, scope, not_found));
        }
        if let Some(refusal) =
            function.and_then(crate::product::unimplemented_function::refused_at_the_function_name)
        {
            if !self.script_expression {
                return Err(refusal);
            }
            self.script_function_refusal.get_or_insert(refusal);
        }
        if let Some(n) = single {
            self.reject_chained_grouping(base, n, scope, span)?;
        }
        let count_star = single.is_some_and(|n| special_args::is_count_star(n, args));
        let dp_aggregate = self.privacy_mode()
            == Some(crate::analyzer::aggregate::PrivacyMode::DifferentialPrivacy)
            && function.is_some_and(|function| {
                crate::analyzer::aggregate::differential_privacy_variant(function).is_some()
            });
        if let Some(modifiers) = modifiers
            && (modifiers.with_report.is_some() || modifiers.clamped_between.is_some())
            && (function.is_some_and(BuiltinFunction::is_resolvable) || user_defined.is_some())
        {
            if count_star && !dp_aggregate {
                special_args::count_star_rewrite("count", args, distinct, span)?;
            }
            let name = name.names[0].name.to_ascii_uppercase();
            let message = if modifiers.with_report.is_some() {
                format!("WITH REPORT is not allowed for function {name}")
            } else {
                format!(
                    "The CLAMPED BETWEEN clause is not allowed in the function call arguments \
                     for function {name}"
                )
            };
            return Err(Error::invalid_clause_argument(Some(span), message));
        }
        let is_aggregate = function.is_some_and(BuiltinFunction::is_aggregate_call)
            || user_defined
                .as_ref()
                .is_some_and(|f| f.kind() == crate::FunctionKind::Aggregate);
        if error_mode == r::ErrorMode::SafeErrorMode
            && let Some(n) = function_name
            && (is_aggregate
                || count_star
                || function.is_some_and(BuiltinFunction::is_scalar_call)
                || function.is_some_and(BuiltinFunction::is_graph_scalar))
            && function.is_some_and(functions::resolver_refuses_safe_error_mode)
        {
            return Err(functions::safe_error_mode_not_supported(n, span));
        }
        if modifiers.is_some_and(|m| m.null_handling.is_some()) && !(is_aggregate || count_star) {
            return Err(Error::unsupported(
                "`IGNORE NULLS` / `RESPECT NULLS` on a call this catalog does not hold as \
                an aggregate",
            ));
        }
        if single.is_some()
            && let Some(graph_scalar) = function.filter(|f| f.is_graph_scalar())
        {
            if distinct {
                return Err(Error::unsupported(
                    "`DISTINCT` on a scalar function call (upstream rejects it in the \
                     function resolver, whose wording is not ported)",
                ));
            }
            return Ok(PreparedCall {
                path: name,
                target: CallTarget::Graph(graph_scalar),
                name: function_name.expect("a graph scalar has a name"),
                args,
                distinct,
                span,
                error_mode,
                modifiers,
                hint_list,
            });
        }
        if qualified {
            let path_names = path_names
                .as_deref()
                .expect("a qualified call constructed its lookup path");
            if let Some(unported) = function.filter(|function| !function.is_resolvable()) {
                let not_found = functions::unresolvable_builtin_not_found(unported, span);
                let last = &path.names[path.names.len() - 1].name;
                return Err(self.answer_for_a_refused_chained_name(base, last, scope, not_found));
            }
            if function.is_none() && user_defined.is_none() {
                let unstripped = crate::analyzer::name_strs(name);
                if base.is_none() && self.catalog.find_table_valued_function(&unstripped).is_ok() {
                    return Err(Error::invalid_clause_argument(
                        Some(span),
                        format!(
                            "Table-valued function is not expected here: {}",
                            path.to_sql()
                        ),
                    ));
                }
                let not_found = functions::function_not_found(
                    &path_names.join("."),
                    &path.to_sql(),
                    safe_qualifier,
                    span,
                );
                let last = path.names[path.names.len() - 1].name.clone();
                return Err(if base.is_some() {
                    self.answer_for_a_refused_chained_name(base, &last, scope, not_found)
                } else {
                    self.suggest_parentheses_on_an_input_path(&unstripped, not_found)
                });
            }
        }
        let target = if let Some(function) = user_defined {
            match function.kind() {
                crate::FunctionKind::Aggregate => CallTarget::UserAggregate(function),
                crate::FunctionKind::Analytic => CallTarget::UserAnalytic(function),
                crate::FunctionKind::Scalar => {
                    if error_mode == r::ErrorMode::SafeErrorMode {
                        return Err(Error::unsupported(
                            "`SAFE.` on a user-defined function (BigQuery does not support it)",
                        ));
                    }
                    if distinct || modifiers.is_some() {
                        return Err(Error::unsupported(
                            "aggregate modifiers on a user-defined function",
                        ));
                    }
                    CallTarget::UserScalar(function)
                }
            }
        } else {
            let not_ported = || {
                Error::unsupported(format!(
                    "function call `{path}` (builtin signature resolution not ported)"
                ))
            };
            let Some(n) = function_name else {
                return Err(not_ported());
            };
            if let Some(unported) = function.filter(|function| !function.is_resolvable()) {
                let not_found = functions::unresolvable_builtin_not_found(unported, span);
                return Err(self.answer_for_a_refused_chained_name(base, n, scope, not_found));
            }
            let Some(function) = function else {
                return Err(not_ported());
            };
            if dp_aggregate {
                CallTarget::Aggregate(function)
            } else {
                match function.dispatch() {
                    Dispatch::Aggregate => CallTarget::Aggregate(function),
                    Dispatch::AnalyticOnly => CallTarget::Analytic(function),
                    Dispatch::Scalar => {
                        if distinct {
                            return Err(functions::distinct_on_a_non_aggregate(n, span));
                        }
                        if let Some(modifiers) = modifiers
                            && let Some(err) = argument_modifier_on_a_scalar_call(modifiers)
                        {
                            return Err(err);
                        }
                        CallTarget::Scalar(function)
                    }
                    Dispatch::AggregateOverOnly | Dispatch::Operator => return Err(not_ported()),
                }
            }
        };
        Ok(PreparedCall {
            path: name,
            target,
            name: function_name.unwrap_or_default(),
            args,
            distinct,
            span,
            error_mode,
            modifiers,
            hint_list,
        })
    }

    fn resolve_prepared_call(&mut self, call: PreparedCall<'_>, scope: &Scope) -> Result<r::Expr> {
        let input = functions::CallInput::of(call.args.chained_base.is_some());
        match &call.target {
            CallTarget::Graph(function) => self.resolve_graph_scalar_function(
                *function,
                call.name,
                call.args,
                call.span,
                scope,
                call.modifiers.is_some(),
            ),
            CallTarget::Aggregate(function) => self.resolve_aggregate_call(
                *function,
                call.name,
                call.args,
                call.distinct,
                call.span,
                call.error_mode,
                scope,
                call.modifiers,
                input,
                call.hint_list,
            ),
            CallTarget::UserAggregate(_) => {
                let CallTarget::UserAggregate(function) = call.target else {
                    unreachable!("this arm matched the aggregate user function");
                };
                self.resolve_user_defined_aggregate_call(
                    function,
                    call.args,
                    call.distinct,
                    call.span,
                    call.error_mode,
                    scope,
                    call.modifiers,
                    call.hint_list,
                )
            }
            CallTarget::UserAnalytic(_) => self.resolve_prepared_user_analytic(call, scope),
            CallTarget::UserScalar(_) => self.resolve_prepared_user_scalar(call, scope),
            CallTarget::Analytic(function) | CallTarget::Scalar(function) => {
                let resolved_args = self.resolve_call_arguments(
                    *function,
                    call.name,
                    function.special_argument_family(),
                    call.args,
                    call.span,
                    scope,
                    input,
                )?;
                self.finish_prepared_builtin(call, resolved_args)
            }
        }
    }

    fn resolve_prepared_user_analytic(
        &mut self,
        call: PreparedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let CallTarget::UserAnalytic(function) = call.target else {
            unreachable!("only an analytic user function reaches this resolver");
        };
        let resolved_args = call
            .args
            .iter()
            .map(|arg| self.resolve_expr(special_args::argument_value(arg), scope))
            .collect::<Result<Vec<_>>>()?;
        let written = special_args::written_names(call.args);
        self.match_user_defined_call(&function, resolved_args, &written, call.span)?;
        Err(Error::invalid_clause(
            Some(call.span),
            format!(
                "Analytic function {} cannot be called without an OVER clause",
                function.sql_name()
            ),
        ))
    }

    fn resolve_prepared_user_scalar(
        &mut self,
        call: PreparedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let CallTarget::UserScalar(function) = call.target else {
            unreachable!("only a scalar user function reaches this resolver");
        };
        let resolved_args = call
            .args
            .iter()
            .map(|arg| self.resolve_expr(special_args::argument_value(arg), scope))
            .collect::<Result<Vec<_>>>()?;
        let written = special_args::written_names(call.args);
        let spans: Vec<_> = call
            .args
            .iter()
            .map(|arg| special_args::argument_value(arg).span())
            .collect();
        let resolved = self.resolve_user_defined_call(
            function,
            call.path,
            resolved_args,
            &written,
            &spans,
            call.span,
        )?;
        attach_call_hints(resolved, call.hint_list)
    }

    fn finish_prepared_builtin(
        &self,
        call: PreparedCall<'_>,
        resolved_args: functions::BoundCall<'_, special_args::ArgumentSpans<'_>>,
    ) -> Result<r::Expr> {
        let input = functions::CallInput::of(call.args.chained_base.is_some())
            .with_named_opt(&resolved_args.named);
        match call.target {
            CallTarget::Analytic(function) => {
                let arg_spans = (0..resolved_args.args.len())
                    .map(|index| resolved_args.spans.at(index))
                    .collect::<Vec<_>>();
                functions::match_analytic_call(
                    function,
                    call.name,
                    resolved_args.args,
                    &arg_spans,
                    call.distinct,
                    call.span,
                    self.fold_env(),
                    input,
                )?;
                Err(functions::analytic_called_without_over(
                    call.name, call.span,
                ))
            }
            CallTarget::Scalar(function) => {
                let resolved = functions::resolve_builtin_call(
                    functions::Call {
                        function,
                        written_name: call.name,
                        args: resolved_args.args,
                        arg_span: &|index| resolved_args.spans.at(index),
                        span: call.span,
                        env: self.fold_env(),
                        input,
                    },
                    call.error_mode,
                )?;
                attach_call_hints(resolved, call.hint_list)
            }
            _ => unreachable!("only a scalar or analytic builtin has these arguments"),
        }
    }

    fn resolve_user_defined_call(
        &mut self,
        function: std::sync::Arc<dyn crate::UserDefinedFunction>,
        path: &ast::PathExpression,
        args: Vec<r::Expr>,
        written: &[Option<functions::WrittenName<'_>>],
        argument_spans: &[Span],
        span: Span,
    ) -> Result<r::Expr> {
        functions::reject_measure_arguments(
            None,
            &args,
            &|index| {
                written
                    .get(index)
                    .and_then(|name| name.map(|name| name.span))
                    .or_else(|| argument_spans.get(index).copied())
            },
            span,
        )?;
        if args.iter().any(|arg| arg.ty().contains_measure()) {
            return Err(Error::unsupported(
                "user-defined function arguments containing graph measures",
            ));
        }
        if function.templated_body().is_some() {
            let path_names = super::super::name_strs(path);
            let path_names = crate::written_path_segments(&path_names);
            let mut name: Vec<_> = function.name_path().iter().map(String::as_str).collect();
            if name.len() == 2 && path_names.len() == 3 {
                name.insert(0, path_names[0]);
            }
            let name = name.join(".");
            return self.resolve_templated_function_call(
                function,
                &name,
                args,
                written,
                argument_spans,
                span,
            );
        }
        let matched = self.match_user_defined_call(&function, args, written, span)?;
        if let Some((index, argument)) = matched
            .args
            .iter()
            .enumerate()
            .find(|(_, argument)| argument.value_collation().is_specified())
            && function.is_sql_function()
        {
            let at = matched.written_at[index];
            functions::reject_sql_argument_annotations(
                argument,
                function.sql_parameter_name(index),
                written[at].map_or(argument_spans[at], |name| name.span),
            )?;
        }
        Ok(r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: crate::Function::UserDefined(function),
            written_alias: r::WrittenAlias::Canonical,
            signature: matched.signature,
            args: matched.args,
            ty: matched.ty,
            error_mode: r::ErrorMode::DefaultErrorMode,
            collation_list: Default::default(),
        })
    }

    pub(in crate::analyzer) fn match_user_defined_call(
        &self,
        function: &std::sync::Arc<dyn crate::UserDefinedFunction>,
        args: Vec<r::Expr>,
        written: &[Option<functions::WrittenName<'_>>],
        span: Span,
    ) -> Result<UserDefinedMatch> {
        let mut mismatches: Vec<String> = Vec::with_capacity(function.signatures().len());
        'signatures: for signature in function.signatures() {
            use crate::{
                ArgumentCardinality as Cardinality, UserDefinedArgumentType as ArgumentType,
            };

            let mut optional_started = false;
            let mut repeated_at = None;
            let mut valid = true;
            for (index, parameter) in signature.arguments.iter().enumerate() {
                match parameter.cardinality {
                    Cardinality::Required if !optional_started && repeated_at.is_none() => {}
                    Cardinality::Optional if repeated_at.is_none() => optional_started = true,
                    Cardinality::Repeated
                        if repeated_at.is_none() && index + 1 == signature.arguments.len() =>
                    {
                        repeated_at = Some(index);
                    }
                    _ => valid = false,
                }
            }
            if !valid {
                return Err(Error::unsupported(format!(
                    "a signature of user-defined function `{}` whose optional and repeated \
                     arguments this emulator cannot lay out",
                    function.name_path().join("."),
                )));
            }
            let required = signature
                .arguments
                .iter()
                .take_while(|argument| argument.cardinality == Cardinality::Required)
                .count();
            let slot_names: Vec<Option<&str>> = signature
                .arguments
                .iter()
                .map(|argument| argument.name.as_deref())
                .collect();
            if let Some(undeclared) = written
                .iter()
                .flatten()
                .find(|entry| functions::slot_of_declared_name(&slot_names, entry.name).is_none())
            {
                mismatches.push(functions::does_not_exist_in_signature(undeclared.name));
                continue;
            }
            if written.len() < required {
                mismatches.push(functions::requires_at_least(required, written.len(), ""));
                continue;
            }
            if repeated_at.is_none() && written.len() > signature.arguments.len() {
                mismatches.push(functions::accepts_at_most(
                    signature.arguments.len(),
                    written.len(),
                    "",
                ));
                continue;
            }
            if let Some(misplaced) = functions::misplaced_argument(written) {
                return Err(unbindable_user_defined_call(function.as_ref(), &misplaced));
            }
            let written_at = match user_defined_slots(
                function.as_ref(),
                written,
                &signature.arguments,
                &slot_names,
            ) {
                Ok(written_at) => written_at,
                Err(reason) => {
                    mismatches.push(reason);
                    continue;
                }
            };
            let parameter_at = |index: usize| {
                repeated_at
                    .filter(|repeated| index >= *repeated)
                    .and_then(|repeated| signature.arguments.get(repeated))
                    .or_else(|| signature.arguments.get(index))
                    .expect("arity was checked")
            };
            let templated: Vec<&r::Expr> = written_at
                .iter()
                .enumerate()
                .filter(|(index, _)| parameter_at(*index).ty == ArgumentType::Any1)
                .map(|(_, at)| &args[*at])
                .collect();
            let any1 = match functions::unify_any1_arguments(&templated)? {
                Ok(any1) => any1,
                Err(reason) => {
                    mismatches.push(reason);
                    continue;
                }
            };
            let mut coerced = Vec::with_capacity(written_at.len());
            for (index, at) in written_at.iter().copied().enumerate() {
                let arg = &args[at];
                let parameter = match &parameter_at(index).ty {
                    ArgumentType::Concrete(ty) => ty,
                    ArgumentType::Any1 => &any1,
                };
                let coerced_arg = implicitly_coerces_to(arg, parameter)?
                    .then(|| {
                        add_cast_or_convert_literal(arg.clone(), parameter, self.fold_env(), None)
                    })
                    .and_then(Result::ok);
                let Some(arg) = coerced_arg else {
                    let unable = functions::unable_to_coerce(
                        &arg.ty().short_type_name(),
                        &parameter.short_type_name(),
                    );
                    mismatches.push(functions::at_argument(
                        written[at].map(|name| name.name),
                        index,
                        &unable,
                    ));
                    continue 'signatures;
                };
                coerced.push(arg);
            }
            let concrete = signature
                .arguments
                .iter()
                .enumerate()
                .map(|(index, argument)| {
                    let ty = coerced.get(index).map(r::Expr::ty).or(match &argument.ty {
                        ArgumentType::Concrete(ty) => Some(ty),
                        ArgumentType::Any1 => None,
                    });
                    match (ty.cloned(), argument.cardinality) {
                        (None, cardinality) => r::SignatureArgument::any_type(cardinality),
                        (Some(ty), Cardinality::Required) => r::SignatureArgument::required(ty),
                        (Some(ty), Cardinality::Optional) => {
                            r::SignatureArgument::optional(ty, usize::from(index < coerced.len()))
                        }
                        (Some(ty), Cardinality::Repeated) => {
                            r::SignatureArgument::repeated(ty, coerced.len().saturating_sub(index))
                        }
                    }
                    .named_owned(argument.name.clone())
                })
                .collect::<Vec<_>>();
            return Ok(UserDefinedMatch {
                signature: r::CallSignature::of(concrete, &coerced),
                not_aggregate_at: signature
                    .arguments
                    .iter()
                    .enumerate()
                    .filter(|(_, argument)| argument.is_not_aggregate)
                    .map(|(index, _)| index)
                    .collect(),
                args: coerced,
                written_at,
                ty: signature.result_type.clone(),
            });
        }
        Err(no_matching_user_defined_signature(
            function.as_ref(),
            &args,
            written,
            &mismatches,
            span,
        ))
    }

    fn chained_name_hidden_in_the_base(
        &self,
        base: &ast::Expr,
        written_name: &str,
    ) -> Option<String> {
        let ast::Expr::DotIdentifier { name: field, .. } = base else {
            return None;
        };
        self.suggests_parenthesization(&[], &[field.name.as_str(), written_name], Spelling::Chained)
    }

    pub(in crate::analyzer) fn reject_chained_grouping(
        &mut self,
        base: Option<&ast::Expr>,
        written_name: &str,
        scope: &Scope,
        span: Span,
    ) -> Result<()> {
        let Some(base) = base.filter(|_| refuses_a_chained_call(&[written_name])) else {
            return Ok(());
        };
        let refusal = chained_call_not_supported(written_name, span);
        Err(self.answer_for_a_refused_chained_name(Some(base), written_name, scope, refusal))
    }

    pub(in crate::analyzer) fn answer_for_a_refused_chained_name(
        &mut self,
        base: Option<&ast::Expr>,
        written_name: &str,
        scope: &Scope,
        refusal: Error,
    ) -> Error {
        let Some(base) = base else {
            return refusal;
        };
        if let Some(suggestion) = self.chained_name_hidden_in_the_base(base, written_name) {
            return with_suggestion(refusal, &suggestion);
        }
        match self.resolve_expr(base, scope) {
            Err(from_the_base) => from_the_base,
            Ok(_) => refusal,
        }
    }

    pub(in crate::analyzer) fn suggest_parentheses_on_an_input_path(
        &self,
        path: &[&str],
        failure: Error,
    ) -> Error {
        for split in (1..path.len()).rev() {
            if let Some(suggestion) = self.suggests_parenthesization(
                &path[..split],
                &path[split..],
                Spelling::OnAnInputPath,
            ) {
                return with_suggestion(failure, &suggestion);
            }
        }
        failure
    }

    fn suggests_parenthesization(
        &self,
        prefix: &[&str],
        function: &[&str],
        spelling: Spelling,
    ) -> Option<String> {
        if prefix
            .last()
            .is_some_and(|last| last.eq_ignore_ascii_case(functions::SAFE_PREFIX))
        {
            return None;
        }
        let looked_up = match function {
            [first, rest @ ..]
                if !rest.is_empty() && first.eq_ignore_ascii_case(functions::SAFE_PREFIX) =>
            {
                rest
            }
            whole => whole,
        };
        if !self.names_a_function(looked_up, spelling) {
            return None;
        }
        let joined = |names: &[&str]| {
            names
                .iter()
                .map(|name| to_identifier_literal(name))
                .collect::<Vec<_>>()
                .join(".")
        };
        let single = function.len() == 1;
        let written_prefix = if prefix.is_empty() {
            String::new()
        } else if single {
            format!("({})", joined(prefix))
        } else {
            joined(prefix)
        };
        Some(if single {
            format!(
                "Chained function calls require parentheses on input paths; Did you mean \
                 {written_prefix}.{}(...)?",
                joined(function)
            )
        } else {
            format!(
                "Calling multi-part function names in chained call syntax requires parentheses; \
                 Did you mean {written_prefix}.({})(...)?",
                joined(function)
            )
        })
    }

    fn names_a_function(&self, path: &[&str], spelling: Spelling) -> bool {
        if spelling == Spelling::Chained && refuses_a_chained_call(path) {
            return false;
        }
        match path {
            [single] => functions::is_bigquery_routine(single),
            _ => {
                crate::BuiltinFunction::lookup(path).is_some()
                    || self.catalog.find_function(path).is_ok()
            }
        }
    }

    pub(in crate::analyzer) fn safe_qualifier(name: &ast::PathExpression) -> Option<&str> {
        (name.names.len() > 1
            && name.names[0]
                .name
                .eq_ignore_ascii_case(functions::SAFE_PREFIX))
        .then(|| name.names[0].name.as_str())
    }

    pub(in crate::analyzer) fn strip_safe_prefix(
        name: &ast::PathExpression,
    ) -> (std::borrow::Cow<'_, ast::PathExpression>, r::ErrorMode) {
        use std::borrow::Cow;
        if name.names.len() <= 1
            || !name.names[0]
                .name
                .eq_ignore_ascii_case(functions::SAFE_PREFIX)
        {
            return (Cow::Borrowed(name), r::ErrorMode::DefaultErrorMode);
        }
        let mut stripped = name.clone();
        stripped.names.remove(0);
        (Cow::Owned(stripped), r::ErrorMode::SafeErrorMode)
    }
}

pub(in crate::analyzer) fn argument_modifier_on_a_scalar_call(
    modifiers: &ast::CallModifiers,
) -> Option<Error> {
    let ast::CallModifiers {
        null_handling: _,
        where_clause,
        having_modifier,
        group_by,
        having,
        clamped_between,
        with_report: _,
        order_by,
        limit_offset,
    } = modifiers;
    let (span, what) = if let Some(having_modifier) = having_modifier {
        (having_modifier.span, "HAVING MAX and HAVING MIN are")
    } else if let Some(clamped_between) = clamped_between {
        (clamped_between.span, "CLAMPED BETWEEN is")
    } else if let Some(order_by) = order_by {
        (order_by.span, "ORDER BY in arguments is")
    } else if let Some(limit_offset) = limit_offset {
        (limit_offset.span, "LIMIT in arguments is")
    } else if let Some(group_by) = group_by {
        (group_by.span, "GROUP BY in arguments is")
    } else if let Some(where_clause) = where_clause {
        (where_clause.span, "WHERE in arguments is")
    } else if let Some(having) = having {
        (having.span, "HAVING in arguments is")
    } else {
        return None;
    };
    Some(Error::invalid_clause(
        Some(span),
        format!("{what} not supported on scalar functions"),
    ))
}

fn wrapper_is_not_a_function(name: &str, span: crate::Span) -> Option<Error> {
    let lowered = ascii::lower(name);
    let lower = lowered.as_str();
    let (kind, argument) = match lower.strip_prefix("safe_").unwrap_or(lower) {
        "offset" | "ordinal" => ("array", "position"),
        "key" => ("map", "key"),
        _ => return None,
    };
    let upper = name.to_ascii_uppercase();
    Some(Error::invalid_clause(
        Some(span),
        format!(
            "{upper} is not a function. It can only be used for {kind} element access using \
             {kind}[{upper}({argument})]"
        ),
    ))
}

fn with_suggestion(mut failure: Error, suggestion: &str) -> Error {
    if let Error::Analysis { message, .. } = &mut failure {
        message.push_str("; ");
        message.push_str(suggestion);
    }
    failure
}

pub(in crate::analyzer) fn attach_call_hints(
    mut resolved: r::Expr,
    hint_list: Vec<r::ResolvedOption>,
) -> Result<r::Expr> {
    if hint_list.is_empty() {
        return Ok(resolved);
    }
    match &mut resolved {
        r::Expr::FunctionCall {
            hint_list: slot, ..
        } => {
            *slot = hint_list;
            Ok(resolved)
        }
        r::Expr::AggregateFunctionCall(call) => {
            call.hint_list = hint_list;
            Ok(resolved)
        }
        r::Expr::AnalyticFunctionCall(call) => {
            call.hint_list = hint_list;
            Ok(resolved)
        }
        _ => Err(Error::unsupported(
            "a hint on a call this emulator answers with something other than a function call \
             (upstream hangs a call hint on ResolvedFunctionCallBase, and this answer is not one)",
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_chained_call_suggestion_preserves_the_catalog_cause_and_object_path() {
        let failure = crate::CatalogFailure::from_error(std::io::Error::other("caller failure"));
        let error =
            crate::Error::from_catalog_failure(Some(crate::Span::new(0, 1)), failure.clone())
                .naming_the_unresolved_object_path(&["ds", "t"]);
        let error = super::with_suggestion(error, "use parentheses");
        assert_eq!(error.message(), "caller failure; use parentheses");
        assert_eq!(
            error.unresolved_table_path().unwrap(),
            [Box::<str>::from("ds"), Box::<str>::from("t")]
        );
        assert!(std::ptr::eq(
            error
                .catalog_cause()
                .unwrap()
                .downcast_ref::<std::io::Error>()
                .unwrap(),
            failure.downcast_ref::<std::io::Error>().unwrap(),
        ));
    }
}
