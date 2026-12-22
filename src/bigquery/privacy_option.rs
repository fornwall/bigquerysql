use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::lower;
use crate::ast;
use crate::bigquery::post_resolver::has_option;
use crate::error::{Error, Span};
use crate::resolved::{self as r, visit::Node};
use crate::types::Type;

pub(crate) fn unsupported_option(clause: &str, name: &str) -> String {
    format!("Unsupported option for SELECT WITH {clause}: {name}")
}

/// The first error BigQuery reports for a SELECT WITH AGGREGATION_THRESHOLD.
pub(crate) fn aggregation_threshold_error(
    options: &[r::ResolvedOption],
    reads_a_policy: bool,
) -> Option<Error> {
    let error = |message: &str| Some(Error::bigquery_restriction(None, message));
    for option in options {
        match (lower(&option.name).as_str(), &option.value) {
            (name @ ("max_groups_contributed" | "max_rows_contributed"), _) => {
                return error(&unsupported_option("AGGREGATION_THRESHOLD", name));
            }
            ("threshold", r::Expr::Literal { value, .. }) => {
                if !matches!(value, r::Value::Int64(1..)) {
                    return error("Aggregation threshold option must be non-null and > 0.");
                }
            }
            ("threshold", _) => {
                return error("Aggregation threshold option must be an INT64 literal.");
            }
            _ => {}
        }
    }
    if reads_a_policy
        || has_option(options, "threshold") && has_option(options, "privacy_unit_column")
    {
        return None;
    }
    error(
        "SELECT WITH AGGREGATION_THRESHOLD must query at least one table with privacy policy or \
         specify threshold and privacy_unit_column options.",
    )
}

pub(crate) fn missing_privacy_unit_column(
    options: &[r::ResolvedOption],
    projecting_query: Option<Span>,
) -> Option<Error> {
    (!has_option(options, "privacy_unit_column")).then(|| {
        Error::bigquery_restriction(
            projecting_query,
            "A SELECT WITH DIFFERENTIAL_PRIVACY query must query data with a specified privacy \
             unit column",
        )
    })
}

pub(crate) fn differential_privacy_option_error(option: &r::ResolvedOption) -> Option<Error> {
    let message = match option.name.as_str() {
        "privacy_unit_column" => return None,
        "epsilon" => match &option.value {
            r::Expr::Literal { value, .. }
                if matches!(value, r::Value::Null)
                    || matches!(value, r::Value::Float64(epsilon) if *epsilon <= 0.0) =>
            {
                "Differential Privacy Epsilon option must be non-null and > 0."
            }
            r::Expr::Literal { .. } => return None,
            _ => "Differential Privacy Epsilon option must be a FLOAT64 literal.",
        }
        .to_owned(),
        name => unsupported_option("DIFFERENTIAL_PRIVACY", name),
    };
    Some(Error::bigquery_restriction(None, message))
}

pub(crate) fn option_value_error(option: &r::ResolvedOption) -> Option<String> {
    let name = lower(&option.name);
    let name = name.as_str();
    if name == "max_groups_contributed" {
        return matches!(
            option.value,
            r::Expr::Literal {
                value: r::Value::Int64(bound),
                ..
            } if bound > 82000
        )
        .then(|| "Anonymization option kappa must be an integer between 1 and 82000".to_owned());
    }
    if name != "epsilon" && name != "delta" {
        return None;
    }
    let r::Expr::Literal { value, .. } = &option.value else {
        return Some(format!(
            "Differential privacy option {} must be a literal.",
            option.name
        ));
    };
    let value = match value {
        r::Value::Null => return Some(unset_option(&name.to_upper())),
        r::Value::Float64(value) => *value,
        _ => return None,
    };
    let range = match name {
        "epsilon" if !(value.is_finite() && value > 0.0) => {
            "Epsilon must be finite and positive, but is"
        }
        "delta" if !(value.is_finite() && value > 0.0 && value <= 1.0) => {
            "Delta must be finite, positive, and no greater than 1 but is"
        }
        _ => return None,
    };
    Some(format!(
        "{range} {}",
        crate::encoding::double::six_digits(value)
    ))
}

pub(crate) fn unset_option(name: &str) -> String {
    format!("Differential privacy option {name} must be set and non-NULL.")
}

pub(crate) fn unsupported_contribution_option(list: &ast::OptionsList) -> Option<Error> {
    ["max_rows_contributed", "min_privacy_units_per_group"]
        .into_iter()
        .find_map(|name| {
            let entry = list
                .iter()
                .find(|entry| entry.name.name.eq_ignore_case(name))?;
            Some(Error::bigquery_restriction(
                Some(Span::new(list.span.start, list.span.start)),
                format!("{} is not supported", entry.name.name),
            ))
        })
}

pub(crate) fn option_value_not_enabled(
    list: &ast::OptionsList,
    resolved: &[r::ResolvedOption],
    projecting_query: Option<Span>,
) -> Option<Error> {
    let named = |name: &str| {
        list.iter()
            .zip(resolved)
            .find(|(entry, _)| entry.name.name.eq_ignore_case(name))
    };
    if let Some((entry, option)) = named("max_groups_contributed")
        && !is_a_contribution_bound(&option.value)
    {
        return Some(Error::bigquery_restriction(
            Some(entry.name.span),
            "Option MAX_GROUPS_CONTRIBUTED must be an INT64 literal between 1 and 2147483647",
        ));
    }
    if let Some((entry, option)) = named("group_selection_strategy") {
        let problem = match (&option.value, option.value.ty()) {
            (
                r::Expr::Literal {
                    value: r::Value::Enum(number),
                    ..
                },
                Type::Enum(strategies),
            ) => (strategies.find_name(*number) == Some("PUBLIC_GROUPS"))
                .then_some("PUBLIC_GROUPS has not been enabled"),
            _ => Some("must be a non-NULL enum literal"),
        };
        if let Some(problem) = problem {
            return Some(Error::bigquery_restriction(
                Some(entry.name.span),
                format!("Differential privacy option group_selection_strategy {problem}"),
            ));
        }
    }
    named("group_selection_epsilon").map(|(entry, _)| {
        Error::bigquery_restriction(
            projecting_query,
            format!("Option {} is not supported", entry.name.name),
        )
    })
}

fn is_a_contribution_bound(value: &r::Expr) -> bool {
    match value {
        r::Expr::Literal {
            value: r::Value::Null,
            ..
        } => true,
        r::Expr::Literal {
            value: r::Value::Int64(bound),
            ..
        } => (1..=i64::from(i32::MAX)).contains(bound),
        _ => false,
    }
}

/// Whether the rows of `scan` come from a table with a privacy unit column or from one of the
/// `WITH` entries `policy_entries`, other than through an aggregation that enforces privacy.
pub(crate) fn reads_privacy_policy<S: AsRef<str>>(scan: &r::Scan, policy_entries: &[S]) -> bool {
    let mut stack = vec![Node::Scan(scan)];
    while let Some(node) = stack.pop() {
        match node {
            Node::Scan(r::Scan::Table(table)) => {
                if table
                    .table
                    .anonymization_user_id_column_name_path()
                    .is_some()
                {
                    return true;
                }
            }
            Node::Scan(r::Scan::WithRef(reference)) => {
                if policy_entries
                    .iter()
                    .any(|name| name.as_ref().eq_ignore_case(&reference.with_query_name))
                {
                    return true;
                }
            }
            Node::Scan(
                r::Scan::DifferentialPrivacyAggregate(_)
                | r::Scan::AggregationThresholdAggregate(_)
                | r::Scan::Tvf(_),
            )
            | Node::Expr(_)
            | Node::WithEntry(_)
            | Node::ResolvedOption(_) => {}
            _ => node.children(&mut stack),
        }
    }
    false
}
