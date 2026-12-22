use super::{Analyzer, Scope, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::ddl_option::{self, DdlOption, OptionTarget};
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::bigquery::option_setting::failed_to_set;
use crate::bigquery::routine_language::library_type_error;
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
                if target
                    .is_some_and(|target| ddl_option::lookup(target, &entry.name.name).is_none())
                {
                    return Err(Error::invalid_clause_argument(
                        Some(entry.name.span),
                        unknown_option_message(&entry.name),
                    ));
                }
                self.resolve_option(entry, target, true)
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
                if ddl_option::lookup(target, &entry.name.name).is_none() {
                    self.deferred_errors.defer_error(
                        ErrorPriority::RoutineOptionName,
                        Error::bigquery_restriction(
                            Some(entry.name.span),
                            unknown_option_message(&entry.name),
                        ),
                    );
                }
                self.resolve_option(entry, Some(target), true)
            })
            .collect()
    }

    pub(super) fn resolve_evaluated_option(
        &mut self,
        entry: &ast::OptionsEntry,
        target: OptionTarget,
    ) -> Result<r::ResolvedOption> {
        self.enclosed(
            |enclosing| enclosing.request_option = true,
            |analyzer| analyzer.resolve_option(entry, Some(target), false),
        )
    }

    /// Resolves one option, coerced to the type that `target` declares for it.
    fn resolve_option(
        &mut self,
        entry: &ast::OptionsEntry,
        target: Option<OptionTarget>,
        identifiers_are_strings: bool,
    ) -> Result<r::ResolvedOption> {
        let name = &entry.name;
        let mut value =
            self.resolve_option_value(&entry.value, OPTION_CLAUSE, identifiers_are_strings)?;
        if let Some(target) = target
            && let Some(option) = ddl_option::lookup(target, &name.name)
        {
            value = self.coerce_option_value(value, name, &entry.value, &option)?;
            if entry.op != ast::AssignmentOp::Assign
                && !(self.enclosing.altered_option && name.name.eq_ignore_case("tags"))
            {
                return Err(Error::invalid_clause_argument(
                    Some(name.span),
                    format!(
                        "Operators '+=' and '-=' are not allowed for option {}",
                        name.name
                    ),
                ));
            }
        }
        Ok(r::ResolvedOption {
            qualifier: None,
            name: name.name.clone(),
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
            let option = self.resolve_option(entry, Some(OptionTarget::Function), true)?;
            let ty = option.value.ty();
            if *ty == Type::String
                || matches!(ty, Type::Array(element) if **element == Type::String)
            {
                continue;
            }
            match &option.value {
                r::Expr::Literal {
                    value: r::Value::Null,
                    ..
                } => {}
                r::Expr::Literal { .. } => {
                    return Err(Error::bigquery_restriction(
                        Some(entry.name.span),
                        library_type_error(ty),
                    ));
                }
                _ => {
                    return Err(Error::unsupported(
                        "a mistyped library option computed by an expression (BigQuery accepts \
                         it when the expression evaluates to NULL)",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(in crate::analyzer) fn resolve_hint(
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
                    .map(|qualifier| qualifier.name.clone()),
                name: entry.name.name.clone(),
                value: self.resolve_option_value(&entry.value, HINT_CLAUSE, true)?,
                assignment_op: ast::AssignmentOp::Assign,
            });
        }
        Ok(options)
    }

    /// Resolves an option or hint value in `clause`. Where `identifiers_are_strings`, a bare
    /// identifier is the string it spells, and is rejected as ambiguous if a constant shares
    /// its name.
    pub(super) fn resolve_option_value(
        &mut self,
        value: &ast::Expr,
        clause: &'static str,
        identifiers_are_strings: bool,
    ) -> Result<r::Expr> {
        match value {
            ast::Expr::Path(path) if path.names.len() == 1 && identifiers_are_strings => {
                let name = &path.names[0].name;
                if self.catalog.find_constant(&[name]).is_ok() {
                    return Err(Error::invalid_clause_argument(
                        Some(value.span()),
                        format!(
                            "Unable to determine if {name} is a string or expression.  If a \
                             string is intended, please enclose it with quotation marks.  If an \
                             expression is intended, please enclose it with parentheses."
                        ),
                    ));
                }
                Ok(types::lit(r::Value::String(name.clone()), Type::String))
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
        self.coerce_expr_to_type(
            value,
            &ty,
            Some(ast_value.span()),
            AnalysisKind::TypeMismatch,
            &|expected, found| {
                if option.fails_to_set {
                    expected_type_failed_to_set(expected, found, option.name)
                } else {
                    format!(
                        "Option {} value has type {found} which cannot be coerced to expected \
                         type {expected}",
                        name.name
                    )
                }
            },
        )
    }
}

pub(super) fn expected_type_failed_to_set(expected: &str, found: &str, option: &str) -> String {
    format!(
        "{}; {}",
        types::expected_type_found(expected, found),
        failed_to_set(option)
    )
}

pub(super) fn reject_unpositioned_option_names(
    target: OptionTarget,
    entries: &[ast::OptionsEntry],
) -> Result<()> {
    let mut names = entries.iter().map(|entry| &entry.name.name);
    match names.find(|name| ddl_option::lookup(target, name).is_none()) {
        Some(name) if target.is_set_before_analysis() => Err(Error::bigquery_restriction(
            None,
            format!("unsupported option {name}"),
        )),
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
            Error::invalid_literal(
                Some(*span),
                format!(
                    "Invalid INT64 literal in @{NUM_SHARDS} hint: {}",
                    span.text(src)
                ),
            )
        })?;
    Ok(types::lit(r::Value::Int64(value), Type::Int64))
}
