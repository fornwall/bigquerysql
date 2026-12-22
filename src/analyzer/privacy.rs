use super::{Analyzer, ExprContext, PrivacyMode, Scope, hint_or_option, types};
use crate::ast;
use crate::bigquery::deferred_errors::ErrorPriority;
use crate::bigquery::privacy_option;
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use crate::types::Type;

#[inline(never)]
pub(super) fn reject_privacy_query_without_grouping(
    select: &ast::Select,
    privacy_mode: PrivacyMode,
    aggregates: bool,
) -> Result<()> {
    if !aggregates {
        return Err(Error::invalid_clause(
            select.select_list.first().map(ast::SelectColumn::span),
            format!(
                "You must use GROUP BY or aggregation function in a SELECT WITH {} query, \
                 but it was absent",
                privacy_mode.keyword(),
            ),
        ));
    }
    if privacy_mode == PrivacyMode::DifferentialPrivacy
        && let Some(ast::GroupBy {
            kind: ast::GroupByKind::Items(items),
            ..
        }) = &select.group_by
        && let Some((kind, span)) = items.iter().find_map(|item| match &item.kind {
            ast::GroupingItemKind::RollupOrCube(group) => Some((group.kind.keyword(), group.span)),
            ast::GroupingItemKind::GroupingSets(sets) => Some(("GROUPING SETS", sets.span)),
            ast::GroupingItemKind::Empty | ast::GroupingItemKind::Expr(_) => None,
        })
    {
        return Err(Error::invalid_clause(
            Some(span),
            format!("GROUP BY {kind} is not supported in anonymization queries"),
        ));
    }
    Ok(())
}

/// The privacy-policy tables the statement reads, directly or through WITH entries.
#[derive(Default)]
pub(super) struct PrivacyPolicyReads {
    /// Whether a table scanned so far carries a privacy policy.
    pub(super) any_table: bool,
    /// The WITH entries whose bodies read such a table.
    pub(super) with_entries: Vec<String>,
}

impl PrivacyPolicyReads {
    pub(super) fn read_by(&self, scan: &r::Scan) -> bool {
        self.any_table && privacy_option::reads_privacy_policy(scan, &self.with_entries)
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_select_with_mode(
        &self,
        select: &ast::Select,
    ) -> Result<Option<PrivacyMode>> {
        let Some(with) = &select.with_modifier else {
            return Ok(None);
        };
        let Some(mode) = PrivacyMode::of_keyword(&with.kind.name) else {
            return Err(Error::invalid_clause(
                Some(with.kind.span),
                format!(
                    "Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, \
                     AGGREGATION_THRESHOLD but got: {}",
                    with.kind.name
                ),
            ));
        };
        if select.distinct {
            return Err(Error::invalid_clause(
                Some(select.span),
                format!("SELECT WITH {} does not support DISTINCT", mode.keyword(),),
            ));
        }
        if select.from.is_none() {
            return Err(Error::invalid_clause(
                Some(select.span),
                format!(
                    "SELECT without FROM clause cannot specify WITH {}",
                    mode.keyword(),
                ),
            ));
        }
        Ok(Some(mode))
    }

    pub(super) fn resolve_privacy_options(
        &mut self,
        modifier: Option<&ast::WithModifier>,
        mode: PrivacyMode,
        from_scope: &Scope,
    ) -> Result<PrivacyOptions> {
        let Some(entries) = modifier.and_then(|with| with.options.as_ref()) else {
            return Ok(PrivacyOptions::default());
        };
        let mut resolved = Vec::with_capacity(entries.entries.len());
        let mut names = crate::ascii::NameSet::default();
        for entry in &entries.entries {
            let name: &str = &entry.name.name;
            let key = crate::ascii::lower(name);
            if !names.insert(name) {
                return Err(Error::invalid_clause_argument(
                    Some(entry.name.span),
                    format!("Duplicate {} specified for '{name}'", mode.option_clause()),
                ));
            }
            let expected = match (mode, key.as_str()) {
                (PrivacyMode::DifferentialPrivacy, "delta" | "epsilon") => {
                    OptionValue::Coerced(Type::Float64)
                }
                (PrivacyMode::AggregationThreshold, "threshold") => {
                    OptionValue::Coerced(Type::Int64)
                }
                (_, "max_groups_contributed" | "max_rows_contributed")
                | (PrivacyMode::DifferentialPrivacy, "min_privacy_units_per_group") => {
                    OptionValue::Coerced(Type::Int64)
                }
                (PrivacyMode::DifferentialPrivacy, "group_selection_epsilon") => {
                    OptionValue::Coerced(Type::Float64)
                }
                (
                    PrivacyMode::DifferentialPrivacy | PrivacyMode::AggregationThreshold,
                    "privacy_unit_column",
                ) => OptionValue::PrivacyUnitColumn,
                (PrivacyMode::DifferentialPrivacy, "group_selection_strategy") => {
                    OptionValue::OpaqueEnum(
                        types::differential_privacy_group_selection_strategy_type(),
                    )
                }
                _ => {
                    return Err(Error::invalid_clause_argument(
                        Some(entry.name.span),
                        format!("Unknown {}: {name}", mode.option_clause()),
                    ));
                }
            };
            let coercion_message = |expected: &str, found: &str| {
                format!(
                    "{} option {name} value has type {found} which cannot be coerced to expected \
                     type {expected}",
                    mode.sentence_label(),
                )
            };
            let context = ExprContext::clause(mode.option_clause());
            let value = self.in_context(context, |analyzer| match expected {
                OptionValue::PrivacyUnitColumn => {
                    let value = entry.value.unparenthesized();
                    if !matches!(value, ast::Expr::Path(_)) {
                        return Err(Error::invalid_clause_argument(
                            Some(value.span()),
                            format!("{} option must be a path expression", mode.sentence_label()),
                        ));
                    }
                    analyzer.resolve_expr(value, from_scope)
                }
                OptionValue::OpaqueEnum(ty) => {
                    analyzer.resolve_opaque_enum_argument(&entry.value, &ty, &coercion_message)
                }
                OptionValue::Coerced(ty) => {
                    let empty = Scope::default();
                    let value = analyzer.resolve_expr(&entry.value, &empty)?;
                    analyzer.coerce_expr_to_type(
                        value,
                        &ty,
                        types::CoercionMode::ImplicitCoercion,
                        Some(entry.value.span()),
                        AnalysisKind::InvalidClauseArgument,
                        &coercion_message,
                    )
                }
            })?;
            resolved.push(r::ResolvedOption {
                qualifier: None,
                name: entry.name.name.clone(),
                value,
                assignment_op: hint_or_option::resolved_assignment_op(entry.op),
            });
        }

        let exclusive_bounds = (names.contains("max_groups_contributed")
            && names.contains("max_rows_contributed"))
        .then(|| {
            let message = match mode {
                PrivacyMode::DifferentialPrivacy => {
                    "At most one of the options max_groups_contributed or max_rows_contributed \
                     may be specified in differential privacy options, instead got: \
                     max_groups_contributed, max_rows_contributed"
                }
                PrivacyMode::AggregationThreshold => {
                    "The aggregation threshold options specify mutually exclusive options \
                     max_rows_contributed and max_groups_contributed"
                }
            };
            Error::invalid_clause_argument(Some(entries.span), message)
        });
        let list_rejection = match mode {
            PrivacyMode::DifferentialPrivacy => exclusive_bounds
                .or_else(|| privacy_option::unsupported_contribution_option(entries)),
            PrivacyMode::AggregationThreshold => exclusive_bounds,
        };
        let value_rejection = match mode {
            PrivacyMode::DifferentialPrivacy => {
                privacy_option::option_value_not_enabled(entries, &resolved)
            }
            PrivacyMode::AggregationThreshold => None,
        };
        Ok(PrivacyOptions {
            resolved,
            list_rejection,
            value_rejection,
        })
    }

    pub(super) fn note_privacy_option_rejection(
        &mut self,
        mode: PrivacyMode,
        select: &ast::Select,
        input: &r::Scan,
        options: &PrivacyOptions,
    ) {
        if mode != PrivacyMode::DifferentialPrivacy {
            return;
        }
        let rejection = if self.privacy_policy.read_by(input) {
            options
                .resolved
                .iter()
                .find_map(privacy_option::differential_privacy_option_error)
                .map(|rejection| (ErrorPriority::PrivacyPolicyOption, rejection))
        } else {
            options
                .value_rejection
                .clone()
                .map(|rejection| (ErrorPriority::DifferentialPrivacyOptionValue, rejection))
        };
        if let Some((priority, rejection)) = rejection {
            self.deferred_errors
                .defer_error_at(priority, select.span.start, rejection);
        }
    }

    fn resolve_opaque_enum_argument(
        &mut self,
        expr: &ast::Expr,
        ty: &Type,
        make_error: &dyn Fn(&str, &str) -> String,
    ) -> Result<r::Expr> {
        if let Type::Enum(enum_type) = ty
            && let ast::Expr::Path(path) = expr
            && let [identifier] = path.names.as_slice()
        {
            let Some(number) = enum_type.find_number(&identifier.name) else {
                return Err(Error::invalid_clause_argument(
                    Some(identifier.span),
                    format!(
                        "Invalid enum value {} for type {}",
                        identifier.name,
                        enum_type.descriptor_name(),
                    ),
                ));
            };
            return Ok(types::lit(r::Value::Enum(number), ty.clone()));
        }
        let empty = Scope::default();
        let resolved = self.resolve_expr(expr, &empty)?;
        self.coerce_expr_to_type(
            resolved,
            ty,
            types::CoercionMode::ImplicitCoercion,
            Some(expr.span()),
            AnalysisKind::InvalidClauseArgument,
            make_error,
        )
    }
}

#[derive(Default)]
pub(super) struct PrivacyOptions {
    pub(super) resolved: Vec<r::ResolvedOption>,
    pub(super) list_rejection: Option<Error>,
    value_rejection: Option<Error>,
}

enum OptionValue {
    Coerced(Type),
    OpaqueEnum(Type),
    PrivacyUnitColumn,
}
