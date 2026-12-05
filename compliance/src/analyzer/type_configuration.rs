use crate::analyzer::corpus::{Case, Expected, Mode};
use crate::feature::LanguageFeature;
use bigquerysql::ast::{TypeKind, visit::Node};

pub(super) fn recorded_type_gate_bigquery_does_not_expose(case: &Case) -> Option<String> {
    if case.mode != Mode::Type {
        return None;
    }
    let Expected::Error {
        message,
        position: Some(position),
        ..
    } = case.expected.as_ref()?
    else {
        return None;
    };
    let ty = bigquerysql::parse_type(&case.sql).ok()?;
    let feature = Node::Type(&ty).descendants().find_map(|node| {
        let Node::Type(ty) = node else {
            return None;
        };
        let (features, start): (&[LanguageFeature], usize) =
            if message == "ERROR: Parameterized types are not supported" {
                (
                    &[LanguageFeature::ParameterizedTypes],
                    ty.parameters.as_ref()?.span.start,
                )
            } else {
                let TypeKind::Simple(path) = &ty.kind else {
                    return None;
                };
                let [name] = path.names.as_slice() else {
                    return None;
                };
                if message.strip_prefix("ERROR: Type not found: ")? != name.name {
                    return None;
                }
                let features = match name.name.to_ascii_lowercase().as_str() {
                    "numeric" => &[LanguageFeature::NumericType][..],
                    "bignumeric" => &[LanguageFeature::BigNumericType][..],
                    "decimal" => &[LanguageFeature::NumericType, LanguageFeature::DecimalAlias][..],
                    "bigdecimal" => &[
                        LanguageFeature::BigNumericType,
                        LanguageFeature::DecimalAlias,
                    ][..],
                    "time" | "datetime" => &[LanguageFeature::CivilTime][..],
                    "geography" => &[LanguageFeature::Geography][..],
                    "json" => &[LanguageFeature::JsonType][..],
                    _ => return None,
                };
                (features, ty.span.start)
            };
        let at = bigquerysql::Position::in_source(&case.sql, start);
        if *position != format!("{}:{}", at.line, at.column) {
            return None;
        }
        features
            .iter()
            .copied()
            .find(|feature| feature.enabled() && !case.config.features.contains(feature))
    })?;
    Some(format!(
        "standalone type recording rejects FEATURE_{}, disabled in this case but always \
         available in BigQuery; the recorded gate is at the parsed type or parameter list. \
         CREATE TABLE dry runs against bigquerytest-503519 on 2026-11-03 accepted NUMERIC, \
         BIGNUMERIC, DECIMAL, BIGDECIMAL, TIME, DATETIME, GEOGRAPHY, JSON and STRING(10); \
         STRING(0) instead reached its positive-length check",
        feature.upstream_name(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::corpus::Config;

    fn case(sql: &str, recorded: &str, features: &[LanguageFeature]) -> Case {
        Case {
            file: "type_configuration.test".to_string(),
            sql: sql.to_string(),
            substitution: None,
            occurrence: 1,
            mode: Mode::Type,
            config: Config {
                features: features.iter().copied().collect(),
                ..Default::default()
            },
            expected: Some(Expected::error(recorded)),
            recorded_group: true,
        }
    }

    #[test]
    fn absent_builtin_type_feature_is_scoped_to_its_written_type_and_position() {
        for (sql, recorded, enabled) in [
            (
                "numeric",
                "ERROR: Type not found: numeric [at 1:1]",
                &[][..],
            ),
            (
                "array<bignumeric>",
                "ERROR: Type not found: bignumeric [at 1:7]",
                &[],
            ),
            (
                "struct<n decimal>",
                "ERROR: Type not found: decimal [at 1:10]",
                &[LanguageFeature::NumericType],
            ),
            (
                "bigdecimal",
                "ERROR: Type not found: bigdecimal [at 1:1]",
                &[LanguageFeature::DecimalAlias],
            ),
            (
                "array<\n BIGNUMERIC(1, 99)>",
                "ERROR: Type not found: BIGNUMERIC [at 2:2]",
                &[],
            ),
            ("time", "ERROR: Type not found: time [at 1:1]", &[]),
            ("datetime", "ERROR: Type not found: datetime [at 1:1]", &[]),
            (
                "geography",
                "ERROR: Type not found: geography [at 1:1]",
                &[],
            ),
            ("json", "ERROR: Type not found: json [at 1:1]", &[]),
        ] {
            assert!(
                recorded_type_gate_bigquery_does_not_expose(&case(sql, recorded, enabled))
                    .is_some(),
                "{sql}"
            );
        }
        for (sql, recorded, enabled) in [
            (
                "numeric",
                "ERROR: Type not found: numeric [at 1:1]",
                &[LanguageFeature::NumericType][..],
            ),
            (
                "array<numeric>",
                "ERROR: Type not found: numeric [at 1:1]",
                &[],
            ),
            (
                "struct<numeric string>",
                "ERROR: Type not found: numeric [at 1:8]",
                &[],
            ),
            (
                "catalog.numeric",
                "ERROR: Type not found: catalog.numeric [at 1:1]",
                &[],
            ),
            ("numeric", "ERROR: Type not found: bignumeric [at 1:1]", &[]),
            ("unknown", "ERROR: Type not found: unknown [at 1:1]", &[]),
            ("numeric(", "ERROR: Type not found: numeric [at 1:1]", &[]),
            ("numeric", "ERROR: Type not found: numeric", &[]),
        ] {
            assert!(
                recorded_type_gate_bigquery_does_not_expose(&case(sql, recorded, enabled))
                    .is_none(),
                "{sql}: {recorded}"
            );
        }
        let mut expression = case("numeric", "ERROR: Type not found: numeric [at 1:1]", &[]);
        expression.mode = Mode::Expression;
        assert!(recorded_type_gate_bigquery_does_not_expose(&expression).is_none());
    }

    #[test]
    fn parameter_gate_requires_disabled_feature_and_the_parameter_list_position() {
        for (sql, position) in [
            ("string(0)", "1:7"),
            ("array<bytes(4)>", "1:12"),
            ("struct<string>(3)", "1:15"),
        ] {
            let recorded = format!("ERROR: Parameterized types are not supported [at {position}]");
            assert!(
                recorded_type_gate_bigquery_does_not_expose(&case(sql, &recorded, &[])).is_some(),
                "{sql}"
            );
            assert!(
                recorded_type_gate_bigquery_does_not_expose(&case(
                    sql,
                    &recorded,
                    &[LanguageFeature::ParameterizedTypes]
                ))
                .is_none(),
                "{sql}"
            );
        }
        for (sql, recorded) in [
            (
                "string(0)",
                "ERROR: Parameterized types are not supported [at 1:1]",
            ),
            (
                "string",
                "ERROR: Parameterized types are not supported [at 1:7]",
            ),
            (
                "string(0)",
                "ERROR: STRING length must be greater than 0 [at 1:7]",
            ),
            (
                "numeric(30)",
                "ERROR: In NUMERIC(P), P must be between 1 and 29 [at 1:8]",
            ),
        ] {
            assert!(
                recorded_type_gate_bigquery_does_not_expose(&case(sql, recorded, &[])).is_none(),
                "{sql}: {recorded}"
            );
        }
    }
}
