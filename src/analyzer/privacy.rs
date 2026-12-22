use super::{Analyzer, ExprContext, PrivacyMode, Scope, types};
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
    pub(super) fn privacy_mode_of(&self, select: &ast::Select) -> Result<Option<PrivacyMode>> {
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
        let mut resolved = Vec::with_capacity(entries.len());
        let mut names = crate::ascii::NameSet::default();
        for entry in entries {
            let name: &str = &entry.name.name;
            let key = crate::ascii::lower(name);
            if !names.insert(name) {
                return Err(Error::invalid_clause_argument(
                    Some(entry.name.span),
                    format!("Duplicate {} specified for '{name}'", mode.option_clause()),
                ));
            }
            let ty = match (mode, key.as_str()) {
                (_, "privacy_unit_column") => None,
                (_, "max_groups_contributed" | "max_rows_contributed")
                | (PrivacyMode::AggregationThreshold, "threshold")
                | (PrivacyMode::DifferentialPrivacy, "min_privacy_units_per_group") => {
                    Some(Type::Int64)
                }
                (
                    PrivacyMode::DifferentialPrivacy,
                    "delta" | "epsilon" | "group_selection_epsilon",
                ) => Some(Type::Float64),
                (PrivacyMode::DifferentialPrivacy, "group_selection_strategy") => {
                    Some(types::differential_privacy_group_selection_strategy_type())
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
            let value = self.in_context(context, |analyzer| match ty {
                Some(ty) => analyzer.resolve_option_as(&entry.value, &ty, &coercion_message),
                None => {
                    let value = entry.value.unparenthesized();
                    if !matches!(value, ast::Expr::Path(_)) {
                        return Err(Error::invalid_clause_argument(
                            Some(value.span()),
                            format!("{} option must be a path expression", mode.sentence_label()),
                        ));
                    }
                    analyzer.resolve_expr(value, from_scope)
                }
            })?;
            resolved.push(r::ResolvedOption {
                qualifier: None,
                name: entry.name.name.clone(),
                value,
                assignment_op: entry.op,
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
        let mut options = PrivacyOptions {
            resolved,
            list_error: exclusive_bounds,
            value_error: None,
        };
        if mode == PrivacyMode::DifferentialPrivacy {
            options.list_error = options
                .list_error
                .or_else(|| privacy_option::unsupported_contribution_option(entries));
            options.value_error = privacy_option::option_value_not_enabled(
                entries,
                &options.resolved,
                self.enclosing.projecting_query,
            );
        }
        Ok(options)
    }

    /// Defers the error in a privacy clause that BigQuery reports only after the query resolves.
    pub(super) fn defer_privacy_clause_error(
        &mut self,
        mode: PrivacyMode,
        select: &ast::Select,
        input: &r::Scan,
        options: &mut PrivacyOptions,
    ) {
        let reads_a_policy = self.privacy_policy.read_by(input);
        let resolved = &options.resolved;
        let (priority, error) = match mode {
            PrivacyMode::AggregationThreshold => (
                ErrorPriority::PrivacyPolicy,
                privacy_option::aggregation_threshold_error(resolved, reads_a_policy),
            ),
            PrivacyMode::DifferentialPrivacy if reads_a_policy => (
                ErrorPriority::PrivacyPolicy,
                resolved
                    .iter()
                    .find_map(privacy_option::differential_privacy_option_error),
            ),
            PrivacyMode::DifferentialPrivacy => (
                ErrorPriority::DifferentialPrivacy,
                options.value_error.take().or_else(|| {
                    privacy_option::missing_privacy_unit_column(
                        resolved,
                        self.enclosing.projecting_query,
                    )
                }),
            ),
        };
        if let Some(error) = error {
            self.deferred_errors
                .defer_error_at(priority, select.span.start, error);
        }
    }

    /// Resolves an option value as a `ty`, which may be the name of an enum value.
    fn resolve_option_as(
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
    /// The error for the option list as a whole, reported after the query resolves.
    pub(super) list_error: Option<Error>,
    value_error: Option<Error>,
}
