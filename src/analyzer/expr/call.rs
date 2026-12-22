use super::special_args;
use crate::analyzer::functions::builtins::Dispatch;
use crate::analyzer::functions::{ArgumentName, argument_value};
use crate::analyzer::types::{add_cast_or_convert_literal, implicitly_coerces_to};
use crate::analyzer::{Analyzer, Scope, functions};
use crate::ascii;
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::table_function::is_unsupported_table_function;
use crate::catalog::UserDefinedFunctionSignature;
use crate::encoding::literal::to_identifier_literal;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function, FunctionKind, UserDefinedFunction};
use crate::resolved as r;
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

    pub(in crate::analyzer) fn names(self) -> Vec<Option<ArgumentName<'a>>> {
        self.iter()
            .map(|arg| match arg {
                ast::Expr::NamedArgument { name, .. } => Some(ArgumentName {
                    name: name.as_str(),
                    span: name.span,
                }),
                _ => None,
            })
            .collect()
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

pub(in crate::analyzer) struct UserDefinedMatch {
    pub(in crate::analyzer) args: Vec<r::Expr>,
    pub(in crate::analyzer) signature: r::CallSignature,
    pub(in crate::analyzer) ty: crate::types::Type,
    /// The parameters that take only a literal or query parameter.
    pub(in crate::analyzer) not_aggregate: Vec<usize>,
    /// The position in the SQL of each argument.
    pub(in crate::analyzer) source_positions: Vec<usize>,
}

fn misplaced_user_defined_argument(
    function: &dyn UserDefinedFunction,
    misplaced: &functions::Misplaced<'_>,
) -> Error {
    if let Some(name) = function.name_in_errors() {
        return misplaced.error(&name.full_name(&function.name_path().join(".")));
    }
    let problem = match misplaced {
        functions::Misplaced::RepeatedName(_) => "a named argument repeated",
        functions::Misplaced::PositionalAfterNamed { .. } => {
            "a positional argument after a named one"
        }
    };
    Error::unsupported(format!(
        "{problem} in a call to user-defined function `{}`: BigQuery's error names the \
         routine's function group (`Lazy_resolution_function`, `js` or \
         `Templated_SQL_Function`), which the catalog does not expose",
        function.name_path().join("."),
    ))
}

fn no_matching_user_defined_signature(
    function: &dyn UserDefinedFunction,
    args: &[r::Expr],
    names: &[Option<ArgumentName<'_>>],
    mismatches: &[String],
    span: Span,
) -> Error {
    let path = function.name_path().join(".");
    let name = function.sql_name();
    let signature_name = function
        .name_in_errors()
        .map_or_else(|| path.clone(), |name| name.signature_name(&path));
    let kind = match function.kind() {
        FunctionKind::Scalar => "function",
        FunctionKind::Analytic => "analytic function",
        FunctionKind::Aggregate => "aggregate function",
    };
    let mut message = functions::message::no_matching_user_defined_call(kind, &name, args, names);
    let by_name = names.iter().any(Option::is_some);
    for (signature, mismatch) in function.signatures().iter().zip(mismatches) {
        functions::message::push_user_defined_signature(
            &mut message,
            &signature_name,
            signature
                .arguments
                .iter()
                .map(|argument| (argument.name.as_deref(), argument.ty.short_type_name())),
            by_name,
            mismatch,
        );
    }
    Error::no_matching_signature(Some(span), message)
}

enum CallTarget {
    PropertyExists,
    Aggregate(BuiltinFunction),
    /// A scalar builtin, or an analytic one called without OVER.
    Scalar(BuiltinFunction),
    UserAggregate(Arc<dyn UserDefinedFunction>),
    /// A user-defined scalar function, or an analytic one called without OVER.
    UserDefined(Arc<dyn UserDefinedFunction>),
}

impl CallTarget {
    fn user_defined(
        function: Arc<dyn UserDefinedFunction>,
        call: &UnresolvedCall<'_>,
    ) -> Result<Self> {
        Ok(match function.kind() {
            FunctionKind::Aggregate => CallTarget::UserAggregate(function),
            FunctionKind::Analytic => CallTarget::UserDefined(function),
            FunctionKind::Scalar => {
                if call.distinct {
                    return Err(Error::invalid_clause_argument(
                        Some(call.span),
                        format!(
                            "Non-aggregate function {} cannot be called with DISTINCT",
                            function.sql_name()
                        ),
                    ));
                }
                reject_modifiers_on_scalar_call(call)?;
                CallTarget::UserDefined(function)
            }
        })
    }

    fn builtin(
        function: BuiltinFunction,
        call: &UnresolvedCall<'_>,
        path: &ast::PathExpression,
        dp_aggregate: bool,
    ) -> Result<Self> {
        let not_ported = || {
            Error::unsupported(format!(
                "function call `{path}` (builtin signature resolution not ported)"
            ))
        };
        if dp_aggregate {
            return Ok(CallTarget::Aggregate(function));
        }
        match function.dispatch() {
            Dispatch::Aggregate => Ok(CallTarget::Aggregate(function)),
            Dispatch::Operator => Err(not_ported()),
            Dispatch::Scalar | Dispatch::AnalyticOnly => {
                reject_scalar_call_modifiers(function, call)?;
                Ok(CallTarget::Scalar(function))
            }
        }
    }
}

/// Rejects the DISTINCT, null handling and argument modifiers BigQuery rejects on a scalar
/// call, before any argument resolves.
fn reject_scalar_call_modifiers(
    function: BuiltinFunction,
    call: &UnresolvedCall<'_>,
) -> Result<()> {
    if call.distinct {
        return Err(functions::distinct_on_non_aggregate(
            function, call.name, call.span,
        ));
    }
    reject_modifiers_on_scalar_call(call)
}

fn reject_modifiers_on_scalar_call(call: &UnresolvedCall<'_>) -> Result<()> {
    if let Some(modifiers) = call.modifiers {
        if modifiers.null_handling.is_some() {
            return Err(Error::invalid_clause_argument(
                Some(call.span),
                "IGNORE NULLS and RESPECT NULLS are not supported on scalar functions",
            ));
        }
        if let Some(err) = argument_modifier_on_scalar_call(modifiers) {
            return Err(err);
        }
    }
    Ok(())
}

/// The functions a call's name, stripped of `SAFE.`, finds.
struct CalledName<'p> {
    /// The name, when written as one part.
    single: Option<&'p str>,
    builtin: Option<BuiltinFunction>,
    user_defined: Option<Arc<dyn UserDefinedFunction>>,
}

/// Rejects `WITH REPORT`, `CLAMPED BETWEEN`, `SAFE.` and null handling on a
/// call that does not take them.
fn reject_unsupported_modifiers(
    found: &CalledName<'_>,
    call: &UnresolvedCall<'_>,
    dp_aggregate: bool,
) -> Result<()> {
    let count_star = found
        .single
        .is_some_and(|n| special_args::is_count_star(n, call.args));
    if let Some(modifiers) = call.modifiers
        && (modifiers.with_report.is_some() || modifiers.clamped_between.is_some())
        && (found
            .builtin
            .is_some_and(|f| f.is_resolvable() || f == BuiltinFunction::PropertyExists)
            || found.user_defined.is_some())
    {
        if count_star && !dp_aggregate {
            special_args::count_star_rewrite("count", call.args, call.distinct, call.span)?;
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
    let builtin = found.builtin;
    let user_defined = found.user_defined.as_ref().map(|function| function.kind());
    let is_aggregate = builtin.is_some_and(BuiltinFunction::is_aggregate_call)
        || user_defined == Some(FunctionKind::Aggregate);
    if call.error_mode == r::ErrorMode::SafeErrorMode
        && (is_aggregate
            || count_star
            || builtin.is_some_and(BuiltinFunction::is_scalar_call)
            || builtin == Some(BuiltinFunction::PropertyExists))
        && builtin.is_some_and(|function| !function.supports_safe_error_mode())
    {
        return Err(functions::safe_error_mode_not_supported(
            call.name, call.span,
        ));
    }
    let rejected_with_the_scalar_modifiers = builtin.is_some_and(|f| {
        (f.is_resolvable() || f == BuiltinFunction::PropertyExists)
            && matches!(f.dispatch(), Dispatch::Scalar | Dispatch::AnalyticOnly)
    }) || user_defined == Some(FunctionKind::Scalar);
    if call.modifiers.is_some_and(|m| m.null_handling.is_some())
        && !(is_aggregate || count_star || rejected_with_the_scalar_modifiers)
    {
        return Err(Error::unsupported(
            "`IGNORE NULLS` / `RESPECT NULLS` on a call this catalog does not hold as \
            an aggregate",
        ));
    }
    Ok(())
}

/// A function call whose name and arguments are not resolved.
pub(in crate::analyzer) struct UnresolvedCall<'a> {
    pub(in crate::analyzer) path: &'a ast::PathExpression,
    pub(in crate::analyzer) name: &'a str,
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
        let ast::Expr::FunctionCall { hint, .. } = call else {
            unreachable!("only a function call reaches this resolver");
        };
        let hint_list = self.resolve_hint(hint.as_deref())?;
        let (target, call) = self.resolve_call_target(call, scope, hint_list)?;
        self.resolve_call_of(target, call, scope)
    }

    fn resolve_call_target<'a>(
        &mut self,
        call: &'a ast::Expr,
        scope: &Scope,
        hint_list: Vec<r::ResolvedOption>,
    ) -> Result<(CallTarget, UnresolvedCall<'a>)> {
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
        let base = chained_base.as_deref();
        let span = call_error_span(base, name, *span);
        if base.is_some() {
            reject_unchainable_modifiers(modifiers, span)?;
        }
        special_args::reject_distinct_on_binary_stats(name, *distinct, span)?;
        if name.names.len() == 1
            && let Some(error) = element_wrapper_error(&name.names[0].name, span)
        {
            return Err(error);
        }
        let (path, error_mode) = Self::strip_safe_prefix(name);
        let found = self.look_up_called_name(&path, error_mode, span)?;
        let call = UnresolvedCall {
            path: name,
            name: match found.single {
                Some(_) => {
                    let last = name.names.last().expect("a call name has a component");
                    last.name.as_str()
                }
                None => found.builtin.map_or("", BuiltinFunction::name),
            },
            args: CallArguments::new(base, args),
            distinct: *distinct,
            span,
            error_mode,
            modifiers,
            hint_list,
        };
        if found.builtin.is_none() && found.user_defined.is_none() {
            return Err(self.function_not_found(name, base, span, scope));
        }
        self.reject_unusable_name(&found, &call, scope)?;
        let dp_aggregate = self.privacy_mode()
            == Some(crate::analyzer::aggregate::PrivacyMode::DifferentialPrivacy)
            && found
                .builtin
                .and_then(crate::analyzer::aggregate::differential_privacy_form)
                .is_some();
        reject_unsupported_modifiers(&found, &call, dp_aggregate)?;
        if found.single.is_some() && found.builtin == Some(BuiltinFunction::PropertyExists) {
            crate::analyzer::graph::property_exists_arity(call.args, call.span)?;
            reject_scalar_call_modifiers(BuiltinFunction::PropertyExists, &call)?;
            return Ok((CallTarget::PropertyExists, call));
        }
        if found.builtin == Some(BuiltinFunction::Flatten) {
            // BigQuery counts FLATTEN's arguments before reading them, and reports a call with
            // one or two as a function it does not have. SHORTCUT: it reads those arguments
            // first, flattening array paths, so an argument error is reported instead; resolve
            // them under array path flattening before reporting the name.
            reject_scalar_call_modifiers(BuiltinFunction::Flatten, &call)?;
            if !matches!(call.args.len(), 1 | 2) {
                return Err(Error::no_matching_signature(
                    Some(span),
                    "Number of arguments does not match for function FLATTEN. Supported \
                     signature: FLATTEN(ARRAY, [depth => INT64])",
                ));
            }
        }
        if let Some(unported) = found.builtin.filter(|function| !function.is_resolvable()) {
            let not_found = functions::unresolvable_builtin_not_found(unported, span);
            let last = &path.names[path.names.len() - 1].name;
            return Err(self.chained_name_error(base, last, scope, not_found));
        }
        let target = match (found.user_defined, found.builtin) {
            (Some(function), _) => CallTarget::user_defined(function, &call)?,
            (None, Some(builtin)) => CallTarget::builtin(builtin, &call, &path, dp_aggregate)?,
            (None, None) => unreachable!("a name without a function is an error above"),
        };
        Ok((target, call))
    }

    /// Looks up a call's name, stripped of `SAFE.`, among the builtins and the
    /// catalog's functions.
    fn look_up_called_name<'p>(
        &mut self,
        path: &'p ast::PathExpression,
        error_mode: r::ErrorMode,
        span: Span,
    ) -> Result<CalledName<'p>> {
        let single = (path.names.len() == 1).then(|| path.names[0].name.as_str());
        if self.expr_context.is_graph_measure
            && single.is_some_and(|name| name.eq_ignore_case("AGG"))
        {
            return Err(Error::unsupported(
                "derived graph measures referencing other measures",
            ));
        }
        let qualified = single
            .is_none_or(|name| name.contains('.'))
            .then(|| crate::analyzer::name_strs(path));
        let names: &[&str] = match (&qualified, &single) {
            (Some(names), _) => names,
            (None, Some(name)) => std::slice::from_ref(name),
            (None, None) => unreachable!("an unqualified name has exactly one part"),
        };
        let builtin = BuiltinFunction::lookup(names);
        if self.enclosing.request_option
            && let Some(function) = builtin
            && function.definition().constant_expression
                == crate::bigquery::option_setting::OptionConstantExpressionSupport::Unavailable
        {
            return Err(Error::name_not_found(
                Some(span),
                format!("Function not found: {}", function.name().to_upper()),
            ));
        }
        let user_defined = if builtin.is_some()
            || qualified.is_some() && error_mode == r::ErrorMode::SafeErrorMode
        {
            None
        } else {
            let segments = crate::catalog::written_path_segments(names);
            match (self.templated_functions.default_project, segments.as_ref()) {
                (Some(_), [_]) => None,
                (Some(project), [dataset, name]) => crate::analyzer::catalog_hit(
                    self.catalog.find_function(&[project, dataset, name]),
                    None,
                )?,
                _ => crate::analyzer::catalog_hit(self.catalog.find_function(names), None)?,
            }
        };
        if let Some(function) = &user_defined {
            self.uses.stored_body = true;
            self.catalog
                .read_stored_body(crate::catalog::StoredBodyRead::CalledFunction(&**function))?;
        }
        Ok(CalledName {
            single,
            builtin,
            user_defined,
        })
    }

    /// Rejects a builtin rejected by name, and a chained `GROUPING`.
    fn reject_unusable_name(
        &mut self,
        found: &CalledName<'_>,
        call: &UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<()> {
        if let Some(error) = found
            .builtin
            .and_then(crate::bigquery::unimplemented_function)
        {
            self.function_name_errors.report(error)?;
        }
        if let Some(n) = found.single {
            self.reject_chained_grouping(call.args.chained_base(), n, scope, call.span)?;
        }
        Ok(())
    }

    /// The error for a call to a name that no function an expression can call has.
    pub(in crate::analyzer) fn function_not_found(
        &mut self,
        name: &ast::PathExpression,
        base: Option<&ast::Expr>,
        span: Span,
        scope: &Scope,
    ) -> Error {
        let written = crate::analyzer::name_strs(name);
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

    fn resolve_call_of(
        &mut self,
        target: CallTarget,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        match target {
            CallTarget::PropertyExists => self.resolve_property_exists(call.args, call.span, scope),
            CallTarget::Aggregate(function) => self.resolve_aggregate_call(function, call, scope),
            CallTarget::UserAggregate(function) => {
                self.resolve_user_defined_aggregate_call(function, call, scope)
            }
            CallTarget::UserDefined(function) => {
                self.resolve_user_defined_call_without_over(function, call, scope)
            }
            CallTarget::Scalar(function) => self.resolve_scalar_call(function, call, scope),
        }
    }

    /// Resolves a call to a scalar builtin. A call to an analytic one is an error for its missing
    /// OVER clause once its arguments match.
    fn resolve_scalar_call(
        &mut self,
        function: BuiltinFunction,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let resolved = self.resolve_call_arguments(function, &call, scope)?;
        if function.dispatch() == Dispatch::AnalyticOnly {
            functions::match_analytic_call(resolved, call.distinct)?;
            call.args.reject_alias(call.path)?;
            return Err(functions::analytic_called_without_over(
                function, call.name, call.span,
            ));
        }
        let resolved = functions::resolve_builtin_call(resolved, call.error_mode)?;
        call.args.reject_alias(call.path)?;
        attach_call_hints(resolved, call.hint_list)
    }

    /// Resolves a call to a user-defined scalar function. A call to an analytic one is rejected
    /// for its missing OVER clause once its arguments match.
    fn resolve_user_defined_call_without_over(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        call: UnresolvedCall<'_>,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let resolved_args = call
            .args
            .iter()
            .map(|arg| self.resolve_expr(argument_value(arg), scope))
            .collect::<Result<Vec<_>>>()?;
        let names = call.args.names();
        if function.kind() == FunctionKind::Analytic {
            self.match_user_defined_call(&function, resolved_args, &names, call.span)?;
            call.args.reject_alias(call.path)?;
            return Err(Error::invalid_clause(
                Some(call.span),
                format!(
                    "Analytic function {} cannot be called without an OVER clause",
                    function.sql_name()
                ),
            ));
        }
        let spans: Vec<_> = call
            .args
            .iter()
            .map(|arg| argument_value(arg).span())
            .collect();
        let mut resolved = self.resolve_user_defined_call(
            function,
            call.path,
            resolved_args,
            &names,
            &spans,
            call.span,
        )?;
        call.args.reject_alias(call.path)?;
        if let r::Expr::FunctionCall { error_mode, .. } = &mut resolved {
            *error_mode = call.error_mode;
        }
        attach_call_hints(resolved, call.hint_list)
    }

    fn resolve_user_defined_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        path: &ast::PathExpression,
        args: Vec<r::Expr>,
        names: &[Option<ArgumentName<'_>>],
        argument_spans: &[Span],
        span: Span,
    ) -> Result<r::Expr> {
        functions::reject_measure_arguments(
            None,
            &args,
            &|index| {
                names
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
            let path_names = crate::catalog::written_path_segments(&path_names);
            let mut name: Vec<_> = function.name_path().iter().map(String::as_str).collect();
            if name.len() == 2 && path_names.len() == 3 {
                name.insert(0, path_names[0]);
            }
            let name = name.join(".");
            return self.resolve_templated_function_call(
                function,
                &name,
                args,
                names,
                argument_spans,
                span,
            );
        }
        let matched = self.match_user_defined_call(&function, args, names, span)?;
        if let Some((index, argument)) = matched
            .args
            .iter()
            .enumerate()
            .find(|(_, argument)| argument.value_collation().is_specified())
            && function.is_sql_function()
        {
            let at = matched.source_positions[index];
            functions::reject_sql_argument_annotations(
                argument,
                function.sql_parameter_name(index),
                names[at].map_or(argument_spans[at], |name| name.span),
            )?;
        }
        Ok(r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: Function::UserDefined(function),
            alias: None,
            signature: matched.signature,
            args: matched.args,
            ty: matched.ty,
            error_mode: r::ErrorMode::DefaultErrorMode,
            collation_list: Default::default(),
        })
    }

    pub(in crate::analyzer) fn match_user_defined_call(
        &self,
        function: &Arc<dyn UserDefinedFunction>,
        args: Vec<r::Expr>,
        names: &[Option<ArgumentName<'_>>],
        span: Span,
    ) -> Result<UserDefinedMatch> {
        let mut mismatches = Vec::with_capacity(function.signatures().len());
        for signature in function.signatures() {
            match self.match_user_defined_signature(function.as_ref(), signature, &args, names)? {
                Ok(matched) => return Ok(matched),
                Err(reason) => mismatches.push(reason),
            }
        }
        Err(no_matching_user_defined_signature(
            function.as_ref(),
            &args,
            names,
            &mismatches,
            span,
        ))
    }

    /// Matches a call against one signature; the inner error is why it does not match.
    fn match_user_defined_signature(
        &self,
        function: &dyn UserDefinedFunction,
        signature: &UserDefinedFunctionSignature,
        args: &[r::Expr],
        names: &[Option<ArgumentName<'_>>],
    ) -> Result<std::result::Result<UserDefinedMatch, String>> {
        use crate::catalog::UserDefinedArgumentType as ArgumentType;
        use crate::function::ArgumentCardinality as Cardinality;

        let parameters = &signature.arguments;
        let count = |cardinality| {
            let cardinalities = parameters.iter().map(|parameter| parameter.cardinality);
            cardinalities.filter(|given| *given == cardinality).count()
        };
        let (required, repeated) = (count(Cardinality::Required), count(Cardinality::Repeated));
        let in_order = parameters.is_sorted_by_key(|parameter| match parameter.cardinality {
            Cardinality::Required => 0,
            Cardinality::Optional => 1,
            Cardinality::Repeated => 2,
        });
        if repeated > 1 || !in_order {
            return Err(Error::unsupported(format!(
                "a signature of user-defined function `{}` whose optional and repeated \
                 arguments bigquerysql cannot lay out",
                function.name_path().join("."),
            )));
        }
        let declared: Vec<_> = parameters.iter().map(|p| p.name.as_deref()).collect();
        if let Err(reason) =
            functions::check_names_and_arity(names, &declared, required, repeated > 0)
        {
            return Ok(Err(reason));
        }
        if let Some(misplaced) = functions::misplaced_argument(names) {
            return Err(misplaced_user_defined_argument(function, &misplaced));
        }
        if names.iter().any(Option::is_some) && required < parameters.len() {
            return Ok(Err(format!(
                "bigquerysql binds a named argument only to a required parameter, and `{}` \
                 declares one that is optional or repeated",
                function.name_path().join(".")
            )));
        }
        let source_positions = match functions::bind_declared_names(names, &declared) {
            Ok(source_positions) => source_positions,
            Err(reason) => return Ok(Err(reason)),
        };
        let parameter = |index: usize| &parameters[index.min(parameters.len() - 1)];
        let templated: Vec<&r::Expr> = source_positions
            .iter()
            .enumerate()
            .filter(|(index, _)| parameter(*index).ty == ArgumentType::Any1)
            .map(|(_, position)| &args[*position])
            .collect();
        let any1 = match functions::unify_any1_arguments(&templated) {
            Ok(any1) => any1,
            Err(reason) => return Ok(Err(reason)),
        };
        let mut coerced = Vec::with_capacity(source_positions.len());
        for (index, &position) in source_positions.iter().enumerate() {
            let arg = &args[position];
            let target = match &parameter(index).ty {
                ArgumentType::Concrete(ty) => ty,
                ArgumentType::Any1 => &any1,
            };
            if implicitly_coerces_to(arg, target)?
                && let Ok(arg) =
                    add_cast_or_convert_literal(arg.clone(), target, self.fold_env(), None)
            {
                coerced.push(arg);
                continue;
            }
            return Ok(Err(functions::at_argument(
                names[position].map(|name| name.name),
                index,
                &functions::unable_to_coerce(
                    &arg.ty().short_type_name(),
                    &target.short_type_name(),
                ),
            )));
        }
        let concrete = parameters.iter().enumerate().map(|(index, parameter)| {
            let ty = match (coerced.get(index), &parameter.ty) {
                (Some(arg), _) => Some(arg.ty()),
                (None, ArgumentType::Concrete(ty)) => Some(ty),
                (None, ArgumentType::Any1) => None,
            };
            let occurrences = match parameter.cardinality {
                Cardinality::Required => 1,
                Cardinality::Optional => usize::from(index < coerced.len()),
                Cardinality::Repeated => coerced.len().saturating_sub(index),
            };
            match ty {
                Some(ty) => {
                    r::SignatureArgument::typed(ty.clone(), parameter.cardinality, occurrences)
                }
                None => r::SignatureArgument::any_type(parameter.cardinality),
            }
            .named(parameter.name.as_deref())
        });
        Ok(Ok(UserDefinedMatch {
            signature: r::CallSignature::of(concrete.collect(), &coerced),
            not_aggregate: (0..parameters.len())
                .filter(|index| parameters[*index].is_not_aggregate)
                .collect(),
            args: coerced,
            source_positions,
            ty: signature.result_type.clone(),
        }))
    }

    pub(in crate::analyzer) fn reject_chained_grouping(
        &mut self,
        base: Option<&ast::Expr>,
        name: &str,
        scope: &Scope,
        span: Span,
    ) -> Result<()> {
        if base.is_none() || !name.eq_ignore_case("grouping") {
            return Ok(());
        }
        let error = Error::invalid_clause_argument(
            Some(span),
            format!(
                "Function {} does not support chained function calls",
                to_identifier_literal(name)
            ),
        );
        Err(self.chained_name_error(base, name, scope, error))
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
    ) -> (std::borrow::Cow<'_, ast::PathExpression>, r::ErrorMode) {
        use std::borrow::Cow;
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

pub(in crate::analyzer) fn attach_call_hints(
    mut resolved: r::Expr,
    hint_list: Vec<r::ResolvedOption>,
) -> Result<r::Expr> {
    if hint_list.is_empty() {
        return Ok(resolved);
    }
    let slot = match &mut resolved {
        r::Expr::FunctionCall {
            hint_list: slot, ..
        } => slot,
        r::Expr::AggregateFunctionCall(call) => &mut call.hint_list,
        r::Expr::AnalyticFunctionCall(call) => &mut call.hint_list,
        r::Expr::Literal { .. }
        | r::Expr::ColumnRef { .. }
        | r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::Cast { .. }
        | r::Expr::MakeStruct { .. }
        | r::Expr::MakeProto { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_)
        | r::Expr::GetStructField { .. }
        | r::Expr::GetProtoField { .. }
        | r::Expr::GetJsonField { .. }
        | r::Expr::ArrayAggregate(_)
        | r::Expr::GraphGetElementProperty(_) => {
            return Err(Error::unsupported(
                "a hint on a call that resolves to something other than a function call, such \
                 as a CAST (GoogleSQL attaches a hint to function calls only)",
            ));
        }
    };
    *slot = hint_list;
    Ok(resolved)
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
