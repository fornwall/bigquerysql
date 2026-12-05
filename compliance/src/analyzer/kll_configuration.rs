use bigquerysql::ast::{Expr, visit::Node};

use crate::analyzer::corpus::{Case, Mode, split_position};
use crate::analyzer::outcome::Evaluation;

pub(super) fn unavailable_builtin(case: &Case, evaluation: &Evaluation) -> Option<String> {
    if case.mode != Mode::Statement {
        return None;
    }
    let (sentence, position) = split_position(&evaluation.actual);
    let missing = sentence.strip_prefix("ERROR: Function not found: ")?;
    let missing = missing
        .split_once("; Did you mean ")
        .map_or(missing, |(name, _)| name);
    let lower = missing.to_ascii_lowercase();
    let function = lower.strip_prefix("kll_quantiles.")?;
    let (operation, suffix) = function.rsplit_once('_')?;
    let unavailable = match operation {
        "init" | "merge" | "extract" | "merge_point" | "extract_point" => {
            matches!(suffix, "double" | "uint64")
        }
        "extract_relative_rank" | "merge_relative_rank" => {
            matches!(suffix, "int64" | "float64" | "double" | "uint64")
        }
        _ => false,
    };
    if !unavailable {
        return None;
    }
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let rejected_call = Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_expr)
        .any(|expr| {
            let Expr::FunctionCall {
                name,
                chained_base: None,
                ..
            } = expr
            else {
                return false;
            };
            let [namespace, written] = name.names.as_slice() else {
                return false;
            };
            let at = bigquerysql::Position::in_source(&case.sql, name.span.start);
            namespace.name.eq_ignore_ascii_case("kll_quantiles")
                && written.name.eq_ignore_ascii_case(function)
                && position == format!("{}:{}", at.line, at.column)
        });
    rejected_call.then(|| {
        format!(
            "{missing} belongs to upstream's internal DOUBLE/UINT64 KLL names or its \
             relative-rank feature (builtin_function_sketches.cc); BigQuery dry runs reject \
             all eighteen names with Function not found and accept the five FLOAT64 \
             controls (bigquerytest-503519, 2026-11-04); the refusal must name the actual \
             call at its exact source position"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::corpus::{Config, Expected};
    use crate::analyzer::outcome::Reason;

    fn case(sql: &str) -> Case {
        Case {
            file: "approx_aggregate_functions.test".into(),
            sql: sql.into(),
            substitution: None,
            occurrence: 0,
            mode: Mode::Statement,
            config: Config::default(),
            expected: Some(Expected::Tree("recorded tree".into())),
            recorded_group: true,
        }
    }

    fn mismatch(actual: &str) -> Evaluation {
        Evaluation {
            reason: Some(Reason::NoTree),
            expected: "recorded tree".into(),
            actual: actual.into(),
        }
    }

    #[test]
    fn each_measured_unavailable_kll_name_requires_its_own_call() {
        for operation in [
            "init",
            "merge",
            "extract",
            "merge_point",
            "extract_point",
            "extract_relative_rank",
            "merge_relative_rank",
        ] {
            for suffix in ["int64", "float64", "double", "uint64"] {
                let name = format!("kll_quantiles.{operation}_{suffix}");
                let sql = format!("SELECT {name}(NULL, 1)");
                let error = format!("ERROR: Function not found: {name} [at 1:8]");
                let want =
                    operation.contains("relative_rank") || matches!(suffix, "double" | "uint64");
                assert_eq!(
                    unavailable_builtin(&case(&sql), &mismatch(&error)).is_some(),
                    want,
                    "{name}",
                );
            }
        }
    }

    #[test]
    fn unavailable_kll_names_do_not_hide_other_analysis_failures() {
        let sql = "SELECT kll_quantiles.init_double(1)";
        for error in [
            "ERROR: Function not found: kll_quantiles.init_double",
            "ERROR: Function not found: kll_quantiles.init_double [at 1:9]",
            "ERROR: Function not found: kll_quantiles.merge_double [at 1:8]",
            "ERROR: Unrecognized name: missing [at 1:8]",
            "(resolved successfully)",
        ] {
            assert!(unavailable_builtin(&case(sql), &mismatch(error)).is_none());
        }
        let error = mismatch("ERROR: Function not found: kll_quantiles.init_double [at 1:8]");
        for sql in [
            "SELECT 'kll_quantiles.init_double(1)'",
            "SELECT 1 /* kll_quantiles.init_double(1) */",
            "SELECT custom.kll_quantiles.init_double(1)",
            "SELECT kll_quantiles.init_double_typo(1)",
            "SELECT kll_quantiles.init_float64(1)",
        ] {
            assert!(unavailable_builtin(&case(sql), &error).is_none(), "{sql}");
        }
    }
}
