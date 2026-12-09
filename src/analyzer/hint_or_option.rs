use super::expr::literal::parse_int_literal;
use super::{Analyzer, ExprContext, Scope, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{AnalysisKind, Error, Result};
use crate::lexer::keyword::to_identifier_literal;
use crate::product::ddl_option::{self, DdlOption, OptionSite};
use crate::product::option_setting::failed_to_set;
use crate::product::rejection_priority::RejectionPriority;
use crate::product::routine_language::library_is_mistyped;
use crate::resolved as r;
use crate::types::Type;

const HINT_CLAUSE: &str = "hint";
const NUM_SHARDS: &str = "num_shards";
pub(super) const OPTION_CLAUSE: &str = "option";

#[derive(Clone, Copy)]
enum HintOrOption {
    Hint,
    Option(Option<OptionSite>),
    OpenOption(OptionSite),
    EvaluatedOption(OptionSite),
}

impl HintOrOption {
    fn clause(self) -> &'static str {
        match self {
            HintOrOption::Hint => HINT_CLAUSE,
            HintOrOption::Option(_)
            | HintOrOption::OpenOption(_)
            | HintOrOption::EvaluatedOption(_) => OPTION_CLAUSE,
        }
    }

    fn site(self) -> Option<OptionSite> {
        match self {
            HintOrOption::Hint => None,
            HintOrOption::Option(site) => site,
            HintOrOption::OpenOption(site) | HintOrOption::EvaluatedOption(site) => Some(site),
        }
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_options_list(
        &mut self,
        list: Option<&ast::OptionsList>,
        option_names_are_measured_at: Option<OptionSite>,
    ) -> Result<Vec<r::ResolvedOption>> {
        self.resolve_option_entries(list, HintOrOption::Option(option_names_are_measured_at))
    }

    pub(super) fn resolve_evaluated_option(
        &mut self,
        entry: &ast::OptionsEntry,
        site: OptionSite,
    ) -> Result<r::ResolvedOption> {
        self.enclosed(
            |enclosure| enclosure.request_option = true,
            |analyzer| {
                analyzer.resolve_hint_or_option(
                    HintOrOption::EvaluatedOption(site),
                    None,
                    &entry.name,
                    &entry.value,
                    entry.op,
                )
            },
        )
    }

    pub(super) fn resolve_routine_options_list(
        &mut self,
        list: Option<&ast::OptionsList>,
        site: OptionSite,
    ) -> Result<Vec<r::ResolvedOption>> {
        self.resolve_option_entries(list, HintOrOption::OpenOption(site))
    }

    pub(super) fn reject_mistyped_library(
        &mut self,
        list: Option<&ast::OptionsList>,
    ) -> Result<()> {
        let Some(list) = list else {
            return Ok(());
        };
        for entry in &list.entries {
            if !entry.name.name.eq_ignore_case("library") {
                continue;
            }
            let option = self.resolve_hint_or_option(
                HintOrOption::OpenOption(OptionSite::Function),
                None,
                &entry.name,
                &entry.value,
                entry.op,
            )?;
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
                    return Err(Error::product_restriction(
                        Some(entry.name.span),
                        library_is_mistyped(ty),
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

    fn resolve_option_entries(
        &mut self,
        list: Option<&ast::OptionsList>,
        kind: HintOrOption,
    ) -> Result<Vec<r::ResolvedOption>> {
        let Some(list) = list else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(list.entries.len());
        for entry in &list.entries {
            if let HintOrOption::OpenOption(site) = kind
                && ddl_option::lookup(site, &entry.name.name).is_none()
            {
                self.collected_rejections.note_error(
                    RejectionPriority::RoutineOptionName,
                    Error::product_restriction(
                        Some(entry.name.span),
                        unknown_option_message(&entry.name),
                    ),
                );
            }
            out.push(self.resolve_hint_or_option(
                kind,
                None,
                &entry.name,
                &entry.value,
                entry.op,
            )?);
        }
        Ok(out)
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
                value: resolve_num_shards(shard_count)?,
                assignment_op: r::AssignmentOp::DefaultAssign,
            });
        }
        for entry in &hint.entries {
            options.push(self.resolve_hint_or_option(
                HintOrOption::Hint,
                entry.qualifier.as_ref(),
                &entry.name,
                &entry.value,
                ast::AssignmentOp::Assign,
            )?);
        }
        Ok(options)
    }

    fn resolve_hint_or_option(
        &mut self,
        kind: HintOrOption,
        qualifier: Option<&ast::Identifier>,
        name: &ast::Identifier,
        value: &ast::Expr,
        op: ast::AssignmentOp,
    ) -> Result<r::ResolvedOption> {
        let declared = kind
            .site()
            .and_then(|site| ddl_option::lookup(site, &name.name));
        if matches!(kind, HintOrOption::Option(Some(_))) && declared.is_none() {
            return Err(Error::invalid_clause_argument(
                Some(name.span),
                unknown_option_message(name),
            ));
        }
        let resolved = self.resolve_option_value(
            value,
            kind.clause(),
            !matches!(kind, HintOrOption::EvaluatedOption(_)),
        )?;
        let resolved = match (kind.site(), declared) {
            (Some(site), Some(option)) => {
                self.coerce_option_value(resolved, name, value, option, site)?
            }
            _ => resolved,
        };
        if let (Some(site), Some(option)) = (kind.site(), declared)
            && op != ast::AssignmentOp::Assign
            && !(site.allows_alter_array_operators() && option.allow_alter_array)
        {
            return Err(assignment_operators_not_allowed(name));
        }
        Ok(r::ResolvedOption {
            qualifier: qualifier.map(|qualifier| qualifier.name.clone()),
            name: name.name.clone(),
            value: resolved,
            assignment_op: resolved_assignment_op(op),
        })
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
                self.option_identifier_value(value, path.names[0].name.clone())
            }
            _ => self.in_context(ExprContext::clause(clause), |analyzer| {
                analyzer.resolve_expr(value, &Scope::empty())
            }),
        }
    }

    fn option_identifier_value(&self, value: &ast::Expr, name: String) -> Result<r::Expr> {
        if self.catalog.find_constant(&[name.as_str()]).is_ok() {
            return Err(Error::invalid_clause_argument(
                Some(value.span()),
                format!(
                    "Unable to determine if {name} is a string or expression.  If a string \
                     is intended, please enclose it with quotation marks.  If an expression \
                     is intended, please enclose it with parentheses."
                ),
            ));
        }
        Ok(types::lit(r::Value::String(name), Type::String))
    }

    pub(super) fn coerce_option_value(
        &self,
        value: r::Expr,
        name: &ast::Identifier,
        ast_value: &ast::Expr,
        option: &'static DdlOption,
        site: OptionSite,
    ) -> Result<r::Expr> {
        let Some(target) = option.ty.coercion_target() else {
            return Ok(value);
        };
        let value = types::coerce_null(value, &target, self.fold_env());
        self.coerce_expr_to_type(
            value,
            &target,
            types::CoercionMode::ImplicitCoercion,
            Some(ast_value.span()),
            AnalysisKind::TypeMismatch,
            &|expected, found| {
                if option.fails_to_set_at(site) {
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
    site: Option<OptionSite>,
    entries: &[ast::OptionsEntry],
) -> Result<()> {
    let Some(site) = site else {
        return Ok(());
    };
    for entry in entries {
        if ddl_option::lookup(site, &entry.name.name).is_some() {
            continue;
        }
        if let Some(sentence) = site.unknown_name_rejection(&entry.name.name) {
            return Err(Error::product_restriction(None, sentence));
        }
    }
    Ok(())
}

pub(super) fn unknown_option_message(name: &ast::Identifier) -> String {
    format!("Unknown option: {}", to_identifier_literal(&name.name))
}

pub(super) fn resolved_assignment_op(op: ast::AssignmentOp) -> r::AssignmentOp {
    match op {
        ast::AssignmentOp::Assign => r::AssignmentOp::DefaultAssign,
        ast::AssignmentOp::AddAssign => r::AssignmentOp::AddAssign,
        ast::AssignmentOp::SubAssign => r::AssignmentOp::SubAssign,
    }
}

pub(super) fn assignment_operators_not_allowed(name: &ast::Identifier) -> Error {
    Error::invalid_clause_argument(
        Some(name.span),
        format!(
            "Operators '+=' and '-=' are not allowed for option {}",
            name.name
        ),
    )
}

fn resolve_num_shards(expr: &ast::Expr) -> Result<r::Expr> {
    let ast::Expr::IntLiteral { text, span } = expr else {
        unreachable!("the parser restricts @N to an integer literal")
    };
    let value = parse_int_literal(text, false).ok_or_else(|| {
        Error::invalid_literal(
            Some(*span),
            format!("Invalid INT64 literal in @{NUM_SHARDS} hint: {text}"),
        )
    })?;
    Ok(types::lit(r::Value::Int64(value), Type::Int64))
}
