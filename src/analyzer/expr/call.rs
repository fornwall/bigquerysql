use super::special_args;
use crate::analyzer::aggregate::{PrivacyMode, differential_privacy_form};
use crate::analyzer::functions::{ArgumentName, CallInput, argument_value};
use crate::analyzer::types::{add_cast_or_convert_literal, implicitly_coerces_to};
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ascii;
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::table_function::is_unsupported_table_function;
use crate::encoding::literal::to_identifier_literal;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function, FunctionKind, UserDefinedFunction};
use crate::resolved as r;
use std::borrow::Cow;
use std::sync::Arc;

/// A call's arguments as the SQL gives them, a chained call's input first.
#[derive(Clone, Copy, Default)]
pub(in crate::analyzer) struct CallArguments<'a> {
    chained_base: Option<&'a ast::Expr>,
    in_parentheses: &'a [ast::Expr],
}

impl<'a> CallArguments<'a> {
    pub(in crate::analyzer) fn new(
        chained_base: Option<&'a ast::Expr>,
        in_parentheses: &'a [ast::Expr],
    ) -> Self {
        CallArguments {
            chained_base,
            in_parentheses,
        }
    }

    pub(in crate::analyzer) fn len(self) -> usize {
        usize::from(self.chained_base.is_some()) + self.in_parentheses.len()
    }

    pub(in crate::analyzer) fn get(self, index: usize) -> Option<&'a ast::Expr> {
        match (self.chained_base, index) {
            (Some(base), 0) => Some(base),
            (Some(_), index) => self.in_parentheses.get(index - 1),
            (None, index) => self.in_parentheses.get(index),
        }
    }

    pub(in crate::analyzer) fn chained_base(self) -> Option<&'a ast::Expr> {
        self.chained_base
    }

    pub(in crate::analyzer) fn iter(self) -> impl Iterator<Item = &'a ast::Expr> + Clone {
        self.chained_base.into_iter().chain(self.in_parentheses)
    }

    /// How the SQL gives the arguments.
    pub(in crate::analyzer) fn input(self) -> CallInput<'a> {
        let name = |arg: &'a ast::Expr| match arg {
            ast::Expr::NamedArgument { name, .. } => Some(ArgumentName {
                name: name.as_str(),
                span: name.span,
            }),
            _ => None,
        };
        CallInput {
            chained: self.chained_base.is_some(),
            names: if self.iter().any(|arg| name(arg).is_some()) {
                self.iter().map(name).collect()
            } else {
                Vec::new()
            },
        }
    }

    /// Rejects an argument's alias, which no function takes, in a call to `name`. BigQuery reports
    /// it once the arguments match a signature.
    pub(in crate::analyzer) fn reject_alias(self, name: &ast::PathExpression) -> Result<()> {
        let alias = self.iter().find_map(|arg| match arg {
            ast::Expr::ExpressionWithAlias { alias, .. } => Some(alias),
            _ => None,
        });
        match alias {
            Some(alias) => Err(Error::invalid_clause_argument(
                Some(alias.span),
                format!(
                    "Unexpected function call argument alias found at {}",
                    name.to_sql()
                ),
            )),
            None => Ok(()),
        }
    }

    pub(in crate::analyzer) fn starts_with_star(self) -> bool {
        matches!(self.get(0), Some(ast::Expr::Star { .. }))
    }

    pub(in crate::analyzer) fn without_first(self) -> Self {
        let in_parentheses = match self.chained_base {
            Some(_) => self.in_parentheses,
            None => &self.in_parentheses[1..],
        };
        CallArguments::new(None, in_parentheses)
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
    let rejected = if modifiers.group_by.is_some() {
        "multi-level aggregation"
    } else if modifiers.clamped_between.is_some() {
        "CLAMPED BETWEEN"
    } else {
        return Ok(());
    };
    Err(Error::invalid_clause(
        Some(span),
        format!("Chained function call cannot use {rejected}"),
    ))
}

/// The error for a repeated name, or an argument by position after a named one, in a call of a
/// user-defined function as `name`.
fn misplaced_user_defined_argument(
    function: &dyn UserDefinedFunction,
    name: &str,
    misplaced: &functions::Misplaced<'_>,
) -> Error {
    let group = if let Some(group) = function.group() {
        group
    } else if function.templated_body().is_some() {
        "Templated_SQL_Function"
    } else if function.is_sql_function() {
        "Lazy_resolution_function"
    } else {
        return Error::unsupported(format!(
            "a repeated name or a positional argument after a named one in a call to `{name}`: \
             BigQuery's error names the routine's function group, which the catalog does not expose"
        ));
    };
    misplaced.error(&format!("{group}:{name}"))
}

/// The functions a call's name, stripped of `SAFE.`, finds.
pub(in crate::analyzer) struct CalledName<'a> {
    /// The name, when written as one part.
    pub(in crate::analyzer) single: Option<&'a str>,
    pub(in crate::analyzer) function: Function,
}

fn reject_scalar_call_modifiers(function: &Function, call: &UnresolvedCall<'_>) -> Result<()> {
    if call.distinct {
        return Err(functions::distinct_on_non_aggregate(
            function, &call.name, call.span,
        ));
    }
    if let Some(modifiers) = call.modifiers {
        if modifiers.null_handling.is_some() {
            return Err(Error::invalid_clause_argument(
                Some(call.span),
                "IGNORE NULLS and RESPECT NULLS are not supported on scalar functions",
            ));
        }
        if let Some(error) = argument_modifier_on_scalar_call(modifiers) {
            return Err(error);
        }
    }
    Ok(())
}

/// Rejects `WITH REPORT`, `CLAMPED BETWEEN` and `SAFE.` on a call that does not take them.
fn reject_unsupported_modifiers(
    function: &Function,
    call: &UnresolvedCall<'_>,
    privacy_mode: Option<PrivacyMode>,
) -> Result<()> {
    let builtin = match function {
        Function::Builtin(function) => Some(*function),
        Function::UserDefined(_) => None,
    };
    if let Some(modifiers) = call.modifiers
        && (modifiers.with_report.is_some() || modifiers.clamped_between.is_some())
        && builtin.is_none_or(|f| f.is_resolvable() || f == BuiltinFunction::PropertyExists)
    {
        if let Some(function) = builtin
            && privacy_mode != Some(PrivacyMode::DifferentialPrivacy)
        {
            special_args::is_count_star(function, call)?;
        }
        let name = call.path.names[0].name.to_upper();
        let message = if modifiers.with_report.is_some() {
            format!("WITH REPORT is not allowed for function {name}")
        } else {
            format!(
                "The CLAMPED BETWEEN clause is not allowed in the function call arguments \
                 for function {name}"
            )
        };
        return Err(Error::invalid_clause_argument(Some(call.span), message));
    }
    if call.error_mode == r::ErrorMode::SafeErrorMode
        && builtin.is_some_and(|f| {
            !f.supports_safe_error_mode()
                && (f.is_resolvable() && f.kind() != FunctionKind::Analytic
                    || f == BuiltinFunction::PropertyExists)
        })
    {
        return Err(functions::safe_error_mode_not_supported(
            &call.name, call.span,
        ));
    }
    Ok(())
}

/// A function call whose arguments are not resolved.
pub(in crate::analyzer) struct UnresolvedCall<'a> {
    pub(in crate::analyzer) path: &'a ast::PathExpression,
    /// The name errors give the function, which a builtin has yet to put in its own spelling.
    pub(in crate::analyzer) name: Cow<'a, str>,
    pub(in crate::analyzer) args: CallArguments<'a>,
    pub(in crate::analyzer) distinct: bool,
    pub(in crate::analyzer) span: Span,
    pub(in crate::analyzer) error_mode: r::ErrorMode,
    pub(in crate::analyzer) modifiers: Option<&'a ast::CallModifiers>,
    pub(in crate::analyzer) hint_list: Vec<r::ResolvedOption>,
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
        let ast::Expr::FunctionCall {
            hint,
            name,
            chained_base,
            ..
        } = call
        else {
            unreachable!("only a function call reaches this resolver");
        };
        let hint_list = self.resolve_hint(hint.as_deref())?;
        let (function, call) = self.resolve_called_function(call, scope, hint_list)?;
        match function {
            Function::Builtin(BuiltinFunction::PropertyExists) => {
                self.resolve_property_exists(call.args, call.span, scope)
            }
            function if self.calls_as_aggregate(&function) => {
                self.resolve_aggregate_call(function, call, scope)
            }
            function => self.resolve_scalar_call(function, call, scope),
        }
        .map_err(|error| self.suggest_parentheses_on_safe(chained_base.as_deref(), name, error))
    }

    /// Whether a call of `function` without OVER aggregates, as one of an analytic function can
    /// in a differential privacy query.
    fn calls_as_aggregate(&self, function: &Function) -> bool {
        function.kind() == FunctionKind::Aggregate
            || self.privacy_mode() == Some(PrivacyMode::DifferentialPrivacy)
                && matches!(function, Function::Builtin(function)
                    if differential_privacy_form(*function).is_some())
    }

    /// Looks up the function of a call without OVER and rejects the modifiers it does not take.
    fn resolve_called_function<'a>(
        &mut self,
        call: &'a ast::Expr,
        scope: &Scope,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<(Function, UnresolvedCall<'a>)> {
        let ast::Expr::FunctionCall {
            name,
            chained_base: base,
            modifiers,
            span,
            ..
        } = call
        else {
            unreachable!("only `resolve_function_call` calls this");
        };
        let span = call_error_span(base.as_deref(), name, *span);
        if base.is_some() {
            reject_unchainable_modifiers(modifiers.as_deref(), span)?;
        }
        if name.names.len() == 1
            && let Some(error) = element_wrapper_error(&name.names[0].name, span)
        {
            return Err(error);
        }
        let (found, mut call) = self.look_up_call(call, scope)?;
        call.hint_list = hint_list;
        self.reject_unusable_name(&found, &call, scope)?;
        reject_unsupported_modifiers(&found.function, &call, self.privacy_mode())?;
        if let Function::Builtin(builtin) = found.function {
            if builtin == BuiltinFunction::PropertyExists {
                crate::analyzer::graph::property_exists_arity(call.args, call.span)?;
            } else if !builtin.is_resolvable() {
                if builtin == BuiltinFunction::Flatten {
                    // BigQuery counts FLATTEN's arguments before reading them, and reports a call
                    // with one or two as a function it does not have. SHORTCUT: it reads those
                    // arguments first, flattening array paths, so an argument error is reported
                    // instead; resolve them under array path flattening before reporting the name.
                    reject_scalar_call_modifiers(&found.function, &call)?;
                    if !matches!(call.args.len(), 1 | 2) {
                        return Err(Error::no_matching_signature(
                            Some(span),
                            "Number of arguments does not match for function FLATTEN. Supported \
                             signature: FLATTEN(ARRAY, [depth => INT64])",
                        ));
                    }
                }
                return Err(self.unresolvable_builtin_not_found(builtin, &call, scope));
            }
        }
        if !self.calls_as_aggregate(&found.function) {
            reject_scalar_call_modifiers(&found.function, &call)?;
        }
        Ok((found.function, call))
    }

    /// Looks up the function that `call` names.
    pub(in crate::analyzer) fn look_up_call<'a>(
        &mut self,
        call: &'a ast::Expr,
        scope: &Scope,
    ) -> Result<(CalledName<'a>, UnresolvedCall<'a>)> {
        let ast::Expr::FunctionCall {
            name: path,
            chained_base,
            args,
            distinct,
            modifiers,
            hint: _,
            span,
        } = call
        else {
            unreachable!("the caller has a function call");
        };
        let base = chained_base.as_deref();
        let span = call_error_span(base, path, *span);
        special_args::reject_distinct_on_binary_stats(path, *distinct, span)?;
        let is_safe = Self::safe_qualifier(path).is_some();
        let single = match &path.names[usize::from(is_safe)..] {
            [name] => Some(name.name.as_str()),
            _ => None,
        };
        let all_names;
        let names = match &single {
            Some(name) => std::slice::from_ref(name),
            None => {
                all_names = path.name_strs();
                &all_names[usize::from(is_safe)..]
            }
        };
        let Some(function) = self.look_up_function(names, is_safe, span)? else {
            return Err(self.function_not_found(path, base, span, scope));
        };
        let name = match &function {
            Function::Builtin(function) => single.unwrap_or_else(|| function.name()).into(),
            Function::UserDefined(function) => {
                let segments = crate::catalog::path_segments(names);
                let mut name: Vec<_> = function.name_path().iter().map(String::as_str).collect();
                if name.len() == 2 && segments.len() == 3 {
                    name.insert(0, segments[0]);
                }
                name.join(".").into()
            }
        };
        let call = UnresolvedCall {
            path,
            name,
            args: CallArguments::new(base, args),
            distinct: *distinct,
            span,
            error_mode: if is_safe {
                r::ErrorMode::SafeErrorMode
            } else {
                r::ErrorMode::DefaultErrorMode
            },
            modifiers: modifiers.as_deref(),
            hint_list: Vec::new(),
        };
        Ok((CalledName { single, function }, call))
    }

    /// Looks up a call's name, stripped of `SAFE.`, among the builtins and the
    /// catalog's functions.
    fn look_up_function(
        &mut self,
        names: &[&str],
        is_safe: bool,
        span: Span,
    ) -> Result<Option<Function>> {
        if self.expr_context.is_graph_measure
            && let [name] = names
            && name.eq_ignore_case("AGG")
        {
            return Err(Error::unsupported(
                "derived graph measures referencing other measures",
            ));
        }
        if let Some(function) = BuiltinFunction::lookup(names) {
            if self.enclosing.request_option
                && function.definition().constant_expression
                    == crate::bigquery::option_setting::OptionConstantExpressionSupport::Unavailable
            {
                return Err(Error::name_not_found(
                    Some(span),
                    format!("Function not found: {}", function.name().to_upper()),
                ));
            }
            return Ok(Some(Function::Builtin(function)));
        }
        if is_safe && !matches!(names, [name] if !name.contains('.')) {
            return Ok(None);
        }
        let segments = crate::catalog::path_segments(names);
        let function = match (self.templated_functions.default_project, segments.as_ref()) {
            (Some(_), [_]) => return Ok(None),
            (Some(project), [dataset, name]) => {
                self.catalog.find_function(&[project, dataset, name])
            }
            _ => self.catalog.find_function(names),
        };
        let Some(function) = crate::analyzer::catalog_hit(function, None)? else {
            return Ok(None);
        };
        self.uses.stored_body = true;
        self.catalog
            .read_stored_body(crate::catalog::StoredBodyRead::CalledFunction(&*function))?;
        Ok(Some(Function::UserDefined(function)))
    }

    /// Rejects a builtin rejected by name, and a chained `GROUPING`.
    pub(in crate::analyzer) fn reject_unusable_name(
        &mut self,
        found: &CalledName<'_>,
        call: &UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<()> {
        if let Function::Builtin(function) = found.function
            && let Some(error) = crate::bigquery::unimplemented_function(function)
        {
            self.function_name_errors.report(error)?;
        }
        if call.args.chained_base().is_some()
            && let Some(name) = found.single
            && name.eq_ignore_case("grouping")
        {
            let error = Error::invalid_clause_argument(
                Some(call.span),
                format!(
                    "Function {} does not support chained function calls",
                    to_identifier_literal(name)
                ),
            );
            return Err(self.chained_name_error(call.args.chained_base(), name, scope, error));
        }
        Ok(())
    }

    /// The error for a builtin that BigQuery does not have.
    pub(in crate::analyzer) fn unresolvable_builtin_not_found(
        &mut self,
        function: BuiltinFunction,
        call: &UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Error {
        let not_found = Error::name_not_found(
            Some(call.span),
            format!("Function not found: {}", function.name().to_upper()),
        );
        let last = &call.path.names[call.path.names.len() - 1].name;
        self.chained_name_error(call.args.chained_base(), last, scope, not_found)
    }

    /// The error for a call to a name that no function an expression can call has.
    pub(in crate::analyzer) fn function_not_found(
        &mut self,
        name: &ast::PathExpression,
        base: Option<&ast::Expr>,
        span: Span,
        scope: &Scope,
    ) -> Error {
        let written = name.name_strs();
        let (path, _) = Self::strip_safe_prefix(name);
        let is_table_valued = match written[..] {
            [single] if !single.contains('.') => functions::is_builtin_table_function(single),
            _ => {
                is_unsupported_table_function(&written)
                    || self.catalog.find_table_valued_function(&written).is_ok()
            }
        };
        let not_found = if is_table_valued {
            Error::invalid_clause_argument(
                Some(span),
                format!(
                    "Table-valued function is not expected here: {}",
                    path.to_sql()
                ),
            )
        } else {
            functions::function_not_found(&path, Self::safe_qualifier(name), span)
        };
        if base.is_some() {
            self.chained_name_error(base, written[written.len() - 1], scope, not_found)
        } else {
            self.suggest_parentheses_on_input_path(&written, not_found)
        }
    }

    /// Resolves a call without OVER of a function that is no aggregate. A call of an analytic one
    /// is an error for its missing OVER clause once its arguments match.
    fn resolve_scalar_call(
        &mut self,
        function: Function,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let must_not_vary = self.enclosing.stored_column;
        let resolved = match &function {
            Function::Builtin(builtin) => {
                let resolved = self.resolve_call_arguments(*builtin, &call, scope)?;
                if must_not_vary && builtin.is_volatile() {
                    return Err(Error::invalid_clause(
                        Some(call.span),
                        format!(
                            "Function {} is not allowed in expressions that are stored as each \
                             invocation might return a different value",
                            builtin.sql_name()
                        ),
                    ));
                }
                functions::resolve_call(resolved, false)?
            }
            Function::UserDefined(function) => {
                let args = self.resolve_exprs(call.args.iter().map(argument_value), scope)?;
                self.match_user_defined_call(function, &call, args)?
            }
        };
        call.args.reject_alias(call.path)?;
        if function.kind() == FunctionKind::Analytic {
            let base = call.args.chained_base();
            return Err(Error::invalid_clause(
                Some(base.map_or(call.span, ast::Expr::span_with_parentheses)),
                format!(
                    "Analytic function {} cannot be called without an OVER clause",
                    functions::sql_name(&function, &call.name)
                ),
            ));
        }
        Ok(resolved.into_scalar(call.error_mode, call.hint_list))
    }

    /// Matches a call of a user-defined function, whose arguments are resolved as `args`.
    pub(in crate::analyzer) fn match_user_defined_call(
        &mut self,
        function: &Arc<dyn UserDefinedFunction>,
        call: &UnresolvedCall<'_>,
        args: Vec<r::Expr>,
    ) -> Result<functions::ResolvedCall> {
        if function.templated_body().is_some() {
            return self.resolve_templated_function_call(function, call, args);
        }
        let args = self.bind_user_defined_arguments(&**function, call, args)?;
        user_defined_call(Arc::clone(function), args)
    }

    /// Coerces the arguments of a call to the parameters of a user-defined function, in whose
    /// order it returns them.
    pub(in crate::analyzer) fn bind_user_defined_arguments(
        &self,
        function: &dyn UserDefinedFunction,
        call: &UnresolvedCall<'_>,
        args: Vec<r::Expr>,
    ) -> Result<Vec<r::Expr>> {
        let parameters = &function.signature().arguments;
        let spans = functions::ArgumentSpans::Source(call.args);
        functions::reject_measure_arguments(&args, &spans, call.span)?;
        if args.iter().any(|arg| arg.ty().contains_measure()) {
            return Err(Error::unsupported(
                "user-defined function arguments containing graph measures",
            ));
        }
        let input = call.args.input();
        let no_match = |args: &[r::Expr], reason: &str| {
            functions::message::no_matching_user_defined_signature(
                function, &call.name, args, &input, reason, call.span,
            )
        };
        let parameter_of = |name: ArgumentName<'_>| {
            functions::position_of_name(parameters.iter().map(|p| Some(&*p.name)), name.name)
        };
        let mut names = input.names.iter().flatten();
        let (declared, given) = (parameters.len(), args.len());
        if let Some(name) = names.find(|name| parameter_of(**name).is_none()) {
            let reason = functions::does_not_exist_in_signature(name.name);
            return Err(no_match(&args, &reason));
        }
        if declared != given {
            let describe = if given < declared {
                functions::requires_at_least
            } else {
                functions::accepts_at_most
            };
            let reason = describe(declared, given, input.argument_count_note());
            return Err(no_match(&args, &reason));
        }
        if let Some(misplaced) = functions::misplaced_argument(&input.names) {
            return Err(misplaced_user_defined_argument(
                function, &call.name, &misplaced,
            ));
        }
        let mut positions = vec![None; declared];
        for position in 0..given {
            let name = input.name(position);
            let parameter = name.and_then(parameter_of).unwrap_or(position);
            if positions[parameter].replace(position).is_some() {
                let name = name.expect("only a name finds a parameter an argument has filled");
                let reason = functions::duplicates_positional_argument(name.name, parameter);
                return Err(no_match(&args, &reason));
            }
        }
        // As many arguments as parameters, no two for the same one, fill them all.
        let positions: Vec<usize> = positions.into_iter().flatten().collect();
        let mut coerced = Vec::with_capacity(declared);
        for (index, (parameter, &position)) in parameters.iter().zip(&positions).enumerate() {
            let arg = args[position].clone();
            let at = spans.at(position);
            coerced.push(match &parameter.ty {
                None => arg,
                Some(ty) if implicitly_coerces_to(&arg, ty) => {
                    add_cast_or_convert_literal(arg, ty, self.fold_env(), at)?
                }
                Some(ty) => {
                    let found = arg.ty().short_type_name();
                    let reason = functions::unable_to_coerce(&found, &ty.short_type_name());
                    let name = input.name(position).map(|name| name.name);
                    let reason = functions::at_argument(name, index, &reason);
                    return Err(no_match(&args, &reason));
                }
            });
        }
        for (index, (arg, position)) in coerced.iter().zip(positions).enumerate() {
            let at = spans.at(position).unwrap_or(call.span);
            let parameter = &parameters[index];
            if parameter.is_not_aggregate
                && !matches!(
                    functions::remove_wrapping_casts(arg),
                    r::Expr::Literal { .. } | r::Expr::Parameter { .. }
                )
            {
                let label = match input.name(position) {
                    Some(_) => format!("'{}'", parameter.name),
                    None => (index + 1).to_string(),
                };
                return Err(Error::invalid_clause_argument(
                    Some(at),
                    format!(
                        "Argument {label} to {} must be a literal or query parameter",
                        call.name
                    ),
                ));
            }
            if function.is_sql_function() {
                functions::reject_sql_argument_annotations(arg, &parameter.name, at)?;
            }
        }
        Ok(coerced)
    }

    /// The error for the name of a call chained to `base`, where the call or `base` is at fault.
    pub(in crate::analyzer) fn chained_name_error(
        &mut self,
        base: Option<&ast::Expr>,
        name: &str,
        scope: &Scope,
        error: Error,
    ) -> Error {
        let Some(base) = base else {
            return error;
        };
        if let ast::Expr::DotIdentifier { name: field, .. } = base
            && !(field.name.eq_ignore_case(functions::SAFE_PREFIX)
                && name.eq_ignore_case("grouping"))
            && let Some(suggestion) =
                self.parenthesized_function_suggestion(&[], &[field.name.as_str(), name])
        {
            return with_suggestion(error, &suggestion);
        }
        self.resolve_expr(base, scope).err().unwrap_or(error)
    }

    pub(in crate::analyzer) fn suggest_parentheses_on_input_path(
        &self,
        path: &[&str],
        error: Error,
    ) -> Error {
        let suggestion = (1..path.len()).rev().find_map(|split| {
            self.parenthesized_function_suggestion(&path[..split], &path[split..])
        });
        match suggestion {
            Some(suggestion) => with_suggestion(error, &suggestion),
            None => error,
        }
    }

    /// Adds the parentheses of `.(SAFE.function)(...)` to the error for a base without a field
    /// named `SAFE`.
    fn suggest_parentheses_on_safe(
        &self,
        base: Option<&ast::Expr>,
        name: &ast::PathExpression,
        error: Error,
    ) -> Error {
        if let Some(ast::Expr::DotIdentifier { name: field, .. }) = base
            && field.name.eq_ignore_case(functions::SAFE_PREFIX)
            && error.span() == Some(field.span)
            && let [function] = name.name_strs()[..]
            && let Some(suggestion) =
                self.parenthesized_function_suggestion(&[], &[&field.name, function])
        {
            return with_suggestion(error, &suggestion);
        }
        error
    }

    /// Suggests the parentheses that make `input.function(...)` a chained call, when `function`
    /// names a function.
    fn parenthesized_function_suggestion(
        &self,
        input: &[&str],
        function: &[&str],
    ) -> Option<String> {
        let is_safe = |name: &&str| name.eq_ignore_case(functions::SAFE_PREFIX);
        if input.last().is_some_and(is_safe) {
            return None;
        }
        let looked_up = match function {
            [first, rest @ ..] if !rest.is_empty() && is_safe(first) => rest,
            whole => whole,
        };
        let exists = BuiltinFunction::lookup(looked_up).is_some()
            || looked_up.len() > 1 && self.catalog.find_function(looked_up).is_ok();
        if !exists {
            return None;
        }
        let joined = |names: &[&str]| {
            let names: Vec<_> = names
                .iter()
                .map(|name| to_identifier_literal(name))
                .collect();
            names.join(".")
        };
        let (input_path, function_path) = (joined(input), joined(function));
        Some(if function.len() == 1 {
            format!(
                "Chained function calls require parentheses on input paths; Did you mean \
                 ({input_path}).{function_path}(...)?"
            )
        } else {
            format!(
                "Calling multi-part function names in chained call syntax requires parentheses; \
                 Did you mean {input_path}.({function_path})(...)?"
            )
        })
    }

    pub(in crate::analyzer) fn safe_qualifier(name: &ast::PathExpression) -> Option<&str> {
        (name.names.len() > 1 && name.names[0].name.eq_ignore_case(functions::SAFE_PREFIX))
            .then(|| name.names[0].name.as_str())
    }

    pub(in crate::analyzer) fn strip_safe_prefix(
        name: &ast::PathExpression,
    ) -> (Cow<'_, ast::PathExpression>, r::ErrorMode) {
        if Self::safe_qualifier(name).is_none() {
            return (Cow::Borrowed(name), r::ErrorMode::DefaultErrorMode);
        }
        let mut stripped = name.clone();
        stripped.names.remove(0);
        (Cow::Owned(stripped), r::ErrorMode::SafeErrorMode)
    }
}

pub(in crate::analyzer) fn argument_modifier_on_scalar_call(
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

/// The error for calling one of the names that only wrap a position or key in `[...]`.
fn element_wrapper_error(name: &str, span: crate::Span) -> Option<Error> {
    let lowered = ascii::lower(name);
    let lower = lowered.as_str();
    let (kind, argument) = match lower.strip_prefix("safe_").unwrap_or(lower) {
        "offset" | "ordinal" => ("array", "position"),
        "key" => ("map", "key"),
        _ => return None,
    };
    let upper = name.to_upper();
    Some(Error::invalid_clause(
        Some(span),
        format!(
            "{upper} is not a function. It can only be used for {kind} element access using \
             {kind}[{upper}({argument})]"
        ),
    ))
}

fn with_suggestion(mut error: Error, suggestion: &str) -> Error {
    if error.analysis_kind().is_some() {
        error.message_mut().push_str("; ");
        error.message_mut().push_str(suggestion);
    }
    error
}

/// The call of a user-defined function without `ANY TYPE` in its signature, with an argument for
/// each parameter.
pub(in crate::analyzer) fn user_defined_call(
    function: Arc<dyn UserDefinedFunction>,
    args: Vec<r::Expr>,
) -> Result<functions::ResolvedCall> {
    let signature = function.signature();
    let Some(ty) = signature.result.clone() else {
        return Err(Error::unsupported(
            "a call to a function whose signature has no result type and which has no templated_body",
        ));
    };
    let arguments = signature
        .arguments
        .iter()
        .zip(&args)
        .map(|(parameter, arg)| {
            let name = Some(&*parameter.name).filter(|name| !name.is_empty());
            r::SignatureArgument::required(arg.ty().clone()).named(name)
        });
    Ok(functions::ResolvedCall {
        signature: r::CallSignature::of(arguments.collect(), &args),
        function: Function::UserDefined(function),
        alias: None,
        args,
        ty,
        collation_list: r::OperationCollation::default(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_chained_call_suggestion_preserves_the_catalog_cause_and_object_path() {
        let failure =
            crate::catalog::CatalogFailure::from_error(std::io::Error::other("caller failure"));
        let error =
            crate::Error::from_catalog_failure(Some(crate::Span::new(0, 1)), failure.clone())
                .with_object_path(["ds", "t"]);
        let error = super::with_suggestion(error, "use parentheses");
        assert_eq!(error.message(), "caller failure; use parentheses");
        assert_eq!(
            error.object_path().unwrap(),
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
