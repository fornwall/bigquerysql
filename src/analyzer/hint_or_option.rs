use super::{Analyzer, POSITIONAL_PARAMETERS, Scope, types};
use crate::AnalyzeOptions;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::{DdlOption, OptionTarget, lookup};
use crate::bigquery::deferred_errors::Before;
use crate::bigquery::file_options::value_error;
use crate::bigquery::option_setting::{constant_value_set_before_analysis, failed_to_set};
use crate::bigquery::routine_language::library_type_error;
use crate::catalog::{ConstantEvaluation, ConstantEvaluator};
use crate::error::{AnalysisKind, Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::Type;

const HINT_CLAUSE: &str = "hint";
const NUM_SHARDS: &str = "num_shards";
pub(super) const OPTION_CLAUSE: &str = "option";

/// The entries of an `OPTIONS` clause, none if the statement has no such clause.
pub(super) fn option_entries(list: Option<&ast::OptionsList>) -> &[ast::OptionsEntry] {
    list.map_or(&[], |list| list)
}

impl Analyzer<'_> {
    /// Resolves the options of a list, rejecting a name that `target` does not have.
    pub(super) fn resolve_options_list(
        &mut self,
        list: Option<&ast::OptionsList>,
        target: Option<OptionTarget>,
    ) -> Result<Vec<r::ResolvedOption>> {
        option_entries(list)
            .iter()
            .map(|entry| {
                if target.is_some_and(|target| lookup(target, &entry.name.name).is_none()) {
                    reject!(entry.name.span, "{}", unknown_option_message(&entry.name));
                }
                self.resolve_option(entry, target)
            })
            .collect()
    }

    pub(super) fn resolve_altered_options(
        &mut self,
        list: &ast::OptionsList,
        target: OptionTarget,
    ) -> Result<Vec<r::ResolvedOption>> {
        self.enclosed(
            |enclosing| enclosing.altered_option = true,
            |analyzer| analyzer.resolve_options_list(Some(list), Some(target)),
        )
    }

    /// Resolves the options of a routine, whose unknown names BigQuery reports after resolution.
    pub(super) fn resolve_routine_options_list(
        &mut self,
        list: Option<&ast::OptionsList>,
        target: OptionTarget,
    ) -> Result<Vec<r::ResolvedOption>> {
        option_entries(list)
            .iter()
            .map(|entry| {
                if lookup(target, &entry.name.name).is_none() {
                    self.deferred_errors.defer(
                        Before::Declaration,
                        invalid!(entry.name.span, "{}", unknown_option_message(&entry.name)),
                    );
                }
                self.resolve_option(entry, Some(target))
            })
            .collect()
    }

    /// Resolves an option that BigQuery [sets before analysis](DdlOption::is_set_before_analysis),
    /// where no name is in scope, and evaluates its value: `None` if the catalog does not.
    pub(super) fn set_option(
        &mut self,
        entry: &ast::OptionsEntry,
        target: OptionTarget,
        option: &DdlOption,
    ) -> Result<(r::Expr, Option<r::Value>)> {
        if target == OptionTarget::CreateModel
            && let Some(space) = self.resolve_search_space(entry)?
        {
            return Ok((space, None));
        }
        let resolved = self.enclosed(
            |enclosing| enclosing.option_set_before_analysis = true,
            |analyzer| {
                let scope = Scope::default();
                let value =
                    analyzer.resolve_expr_in("standalone expression", &entry.value, &scope)?;
                analyzer.coerce_option_value(value, &entry.name, &entry.value, option)
            },
        );
        let resolved = resolved
            .map_err(|error| failure_to_set(error, entry, option.name, self.analyze_options))?;
        constant_value_set_before_analysis(option.name, &resolved)?;
        let value = match option.name {
            // The request or the rule on the option evaluates it.
            "kms_key_name" | "location" => None,
            name => self.evaluated_option(name, &resolved)?,
        };
        if let Some(value) = &value
            && let Some(message) = value_error(target, option.name, value, option.name, "OPTIONS()")
        {
            reject!(entry.name.span, "{message}");
        }
        Ok((resolved, value))
    }

    /// The value of the option `name`, or `None` if the catalog does not evaluate it.
    pub(super) fn evaluated_option(&self, name: &str, value: &r::Expr) -> Result<Option<r::Value>> {
        if let r::Expr::Literal { value, .. } = value {
            return Ok(Some(value.clone()));
        }
        match crate::catalog::evaluated_constant(self.catalog, value, ConstantEvaluator::Request)? {
            ConstantEvaluation::Evaluated(value) => Ok(Some(value)),
            ConstantEvaluation::EvaluationError(error) => {
                Err(invalid!("{error}; {}", failed_to_set(name)))
            }
            ConstantEvaluation::NotEvaluated => Ok(None),
        }
    }

    /// Resolves one option, coerced to the type that `target` declares for it.
    pub(super) fn resolve_option(
        &mut self,
        entry: &ast::OptionsEntry,
        target: Option<OptionTarget>,
    ) -> Result<r::ResolvedOption> {
        let name = &entry.name;
        let option = target.and_then(|target| Some((target, lookup(target, &name.name)?)));
        let value = match &option {
            Some((target, option)) if option.is_set_before_analysis => {
                self.set_option(entry, *target, option)?.0
            }
            Some((_, option)) => {
                let value = self.resolve_option_value(&entry.value, OPTION_CLAUSE)?;
                self.coerce_option_value(value, name, &entry.value, option)?
            }
            None => self.resolve_option_value(&entry.value, OPTION_CLAUSE)?,
        };
        if option.is_some()
            && entry.op != ast::AssignmentOp::Assign
            && !(self.enclosing.altered_option && name.name.eq_ignore_case("tags"))
        {
            reject!(
                name.span,
                "Operators '+=' and '-=' are not allowed for option {}",
                name.name
            );
        }
        Ok(r::ResolvedOption {
            qualifier: None,
            name: name.name.to_string(),
            value,
            assignment_op: entry.op,
        })
    }

    pub(super) fn reject_mistyped_library(
        &mut self,
        list: Option<&ast::OptionsList>,
    ) -> Result<()> {
        for entry in option_entries(list) {
            if !entry.name.name.eq_ignore_case("library") {
                continue;
            }
            let option = self.resolve_option(entry, Some(OptionTarget::Function))?;
            if let Some(error) = library_type_error(&option.value)? {
                reject!(entry.name.span, "{error}; {}", failed_to_set("library"));
            }
        }
        Ok(())
    }

    pub(crate) fn resolve_hint(
        &mut self,
        hint: Option<&ast::Hint>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let Some(hint) = hint else {
            return Ok(Vec::new());
        };
        let mut options =
            Vec::with_capacity(hint.entries.len() + usize::from(hint.shard_count.is_some()));
        if let Some(shard_count) = &hint.shard_count {
            options.push(r::ResolvedOption {
                qualifier: None,
                name: NUM_SHARDS.to_string(),
                value: resolve_num_shards(shard_count, self.src)?,
                assignment_op: ast::AssignmentOp::Assign,
            });
        }
        for entry in &hint.entries {
            options.push(r::ResolvedOption {
                qualifier: entry
                    .qualifier
                    .as_ref()
                    .map(|qualifier| qualifier.name.to_string()),
                name: entry.name.name.to_string(),
                value: self.resolve_option_value(&entry.value, HINT_CLAUSE)?,
                assignment_op: ast::AssignmentOp::Assign,
            });
        }
        Ok(options)
    }

    /// Resolves an option or hint value in `clause`. A bare identifier is the string it spells,
    /// and is rejected as ambiguous if a constant shares its name.
    pub(super) fn resolve_option_value(
        &mut self,
        value: &ast::Expr,
        clause: &'static str,
    ) -> Result<r::Expr> {
        match value {
            ast::Expr::Path(path) if path.names.len() == 1 => {
                let name = &path.names[0].name;
                if self.catalog.find_constant(name).is_ok() {
                    reject!(
                        value.span(),
                        "Unable to determine if {name} is a string or expression.  If a string is \
                         intended, please enclose it with quotation marks.  If an expression is \
                         intended, please enclose it with parentheses."
                    );
                }
                Ok(r::Expr::literal(
                    r::Value::String(name.to_string()),
                    Type::String,
                ))
            }
            _ => self.resolve_expr_in(clause, value, &Scope::default()),
        }
    }

    pub(super) fn coerce_option_value(
        &self,
        value: r::Expr,
        name: &ast::Identifier,
        ast_value: &ast::Expr,
        option: &DdlOption,
    ) -> Result<r::Expr> {
        let Some(ty) = option.ty.coercion_target() else {
            return Ok(value);
        };
        let value = types::coerce_null(value, &ty, self.fold_env());
        let mismatch = |expected: &str, found: &str| {
            if option.is_set_before_analysis {
                let problem = types::expected_type_found(expected, found);
                format!("{problem}; {}", failed_to_set(option.name))
            } else {
                format!(
                    "Option {} value has type {found} which cannot be coerced to expected type \
                     {expected}",
                    name.name
                )
            }
        };
        self.coerce_expr_to_type(value, &ty, Some(ast_value.span()), &mismatch)
            .map_err(|error| error.reclassified_as(AnalysisKind::Invalid))
    }
}

/// `error` of the option `name`, set before analysis to the value of `entry`, as BigQuery says it.
fn failure_to_set(
    mut error: Error,
    entry: &ast::OptionsEntry,
    name: &str,
    analyze_options: &AnalyzeOptions,
) -> Error {
    if error.analysis_kind() == Some(AnalysisKind::ParameterNotFound)
        && let crate::QueryParameters::Positional(declared) = analyze_options.query_parameters()
    {
        let mut missing = None;
        let mut provided = 0;
        for node in Node::Expr(&entry.value).descendants() {
            if let Some(ast::Expr::PositionalParameter { position, span }) = node.as_expr() {
                if Some(*span) == error.span() {
                    missing = Some(position);
                }
                if *position as usize <= declared.len() {
                    provided = provided.max(*position);
                }
            }
        }
        if let Some(position) = missing {
            *error.message_mut() =
                format!("Query parameter number {position} is not defined ({provided} provided)");
        }
    }
    if error.message() == POSITIONAL_PARAMETERS {
        return error;
    }
    let suffix = format!("; {}", failed_to_set(name));
    if error.analysis_kind().is_some() && !error.message().contains(&suffix) {
        error.message_mut().push_str(&suffix);
    }
    error
}

pub(super) fn reject_unpositioned_option_names(
    target: OptionTarget,
    entries: &[ast::OptionsEntry],
) -> Result<()> {
    let mut names = entries.iter().map(|entry| &entry.name.name);
    match names.find(|name| lookup(target, name).is_none()) {
        Some(name) if target.is_set_before_analysis() => Err(invalid!("unsupported option {name}")),
        _ => Ok(()),
    }
}

pub(super) fn unknown_option_message(name: &ast::Identifier) -> String {
    format!("Unknown option: {}", to_identifier_literal(&name.name))
}

fn resolve_num_shards(expr: &ast::Expr, src: &str) -> Result<r::Expr> {
    let ast::Expr::IntLiteral { value, span } = expr else {
        unreachable!("the parser restricts @N to an integer literal")
    };
    let value = value
        .and_then(|value| i64::try_from(value).ok())
        .ok_or_else(|| {
            invalid!(
                *span,
                "Invalid INT64 literal in @{NUM_SHARDS} hint: {}",
                span.text(src)
            )
        })?;
    Ok(r::Expr::literal(r::Value::Int64(value), Type::Int64))
}
