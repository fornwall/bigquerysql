//! The STRUCT of settings that a table function may take.

use super::{Call, column_named, columns};
use crate::ascii::AsciiCase as _;
use crate::bigquery::table_function;
use crate::error::Result;
use crate::resolved as r;
use crate::types::{StructField, Type};

impl<'a> Call<'a> {
    fn settings(self) -> Option<(&'a r::Expr, &'a [StructField])> {
        self.arguments.iter().find_map(|argument| {
            let settings = argument.as_expr()?;
            match settings.ty() {
                Type::Struct(fields) => Some((settings, &fields[..])),
                _ => None,
            }
        })
    }

    /// The value of a field of the settings.
    pub(super) fn setting(self, name: &str) -> Option<&'a r::Value> {
        let (settings, fields) = self.settings()?;
        let index = setting_named(fields, name)?;
        match settings {
            r::Expr::MakeStruct { fields, .. } => fields[index].as_literal(),
            _ => match settings.as_literal()? {
                r::Value::Struct(values) => values.get(index),
                _ => None,
            },
        }
    }

    /// Checks the settings against those that the function has below `key`. The model of the
    /// function, if it has one, has a type and tells apart a number of classes.
    pub(super) fn check_settings(self, key: &str, model_type: &str, classes: usize) -> Result<()> {
        let Some((settings, fields)) = self.settings() else {
            return Ok(());
        };
        let is_constant = |setting: &r::Expr| {
            let value = setting.as_literal();
            value.is_some_and(|value| *value != r::Value::Null)
        };
        let are_constant = match settings {
            r::Expr::MakeStruct { fields, .. } => fields.iter().all(is_constant),
            _ => match settings.as_literal() {
                Some(r::Value::Struct(values)) => !values.contains(&r::Value::Null),
                _ => false,
            },
        };
        if !are_constant {
            reject!(
                "Table Valued Function expects the settings struct to have literal constant values"
            );
        }
        let Some(known) = table_function::result(self.name, key) else {
            return Ok(());
        };
        let known = columns(known);
        let function = match self.name {
            "ML.CENTROIDS" => "WEIGHTS",
            "ML.EXPLAIN_FORECAST" | "ML.FORECAST" => self.name,
            _ => self.short_name(),
        };
        for (index, StructField { name, ty, .. }) in fields.iter().enumerate() {
            let name = name.as_deref().unwrap_or_default().to_lower();
            let Some(known) = column_named(&known, &name) else {
                reject!("Found unsupported setting field `{name}` in function {function}.");
            };
            if setting_named(&fields[..index], &name).is_some() {
                reject!("Found duplicated setting field `{name}` in function {function}.");
            }
            let fits = match (&known.ty, ty) {
                (Type::Float64, ty) => ty.is_numeric(),
                (Type::Array(_), Type::Array(element)) => match element.struct_fields() {
                    Some([column, threshold]) => {
                        column.ty == Type::String && threshold.ty.is_numeric()
                    }
                    _ => false,
                },
                (Type::Array(_), _) => reject!(
                    "Found field `{name}` is array but value is not in function {function}."
                ),
                (known, ty) => known == ty,
            };
            if !fits {
                reject!(
                    "Found unsupported type {} of setting field `{name}` in function {function}.",
                    ty.short_type_name()
                );
            }
        }
        for name in known.iter().map(|known| &*known.name) {
            let number = match self.setting(name) {
                None => continue,
                Some(r::Value::Int64(value)) => *value as f64,
                Some(r::Value::Float64(value)) => *value,
                Some(r::Value::String(metric)) => {
                    let (valid, choices) = match name {
                        "categorical_metric_type" => {
                            ("choices are", "l_infty, jensen_shannon_divergence")
                        }
                        _ => ("choice is", "jensen_shannon_divergence"),
                    };
                    if !choices
                        .split(", ")
                        .any(|known| known.eq_ignore_case(metric))
                    {
                        reject!("Invalid {name}: {metric}. Valid {valid}: {choices}");
                    }
                    continue;
                }
                // Of a BOOL, only whether the call has it matters.
                Some(_) => 1.0,
            };
            self.check_setting(name, number, function, model_type, classes)?;
        }
        Ok(())
    }

    fn check_setting(
        self,
        name: &str,
        number: f64,
        function: &str,
        model_type: &str,
        classes: usize,
    ) -> Result<()> {
        let is_series = model_type.starts_with("ARIMA");
        let is_probability = (0.0..1.0).contains(&number);
        match name {
            "keep_original_columns" if model_type != "PCA" => reject!(
                "Setting field `{name}` only applies to PCA and AUTOENCODER models but got \
                 {model_type} in function {}.",
                self.name
            ),
            "threshold" if model_type != "LOGISTIC_REG" => reject!(
                "Setting field `{name}` only applies to classification models, but was \
                 {model_type} in function {function}."
            ),
            "threshold" if classes > 2 => reject!(
                "Setting field `{name}` does not apply to multiclass models in function {function}."
            ),
            "threshold" if !(0.0..=1.0).contains(&number) => reject!(
                "Setting field `{name}` must be between 0 and 1, but was {number} in function \
                 {function}."
            ),
            "approx_feature_contrib" => reject!(
                "Approximate feature contibution method is not unsupported for {}.",
                if model_type == "LINEAR_REG" { 1 } else { 2 }
            ),
            "class_level_explain" if model_type != "LOGISTIC_REG" => reject!(
                "Setting field `{name}` only applies to classification models in function \
                 {function}."
            ),
            "anomaly_prob_threshold" if !is_series => reject!(
                "detect_anomalies settings for '{name}' only applies to model type ARIMA_PLUS or \
                 ARIMA_PLUS_XREG but got {model_type}."
            ),
            "anomaly_prob_threshold" if !is_probability => reject!(
                "detect_anomalies settings for '{name}' must be within [0, 1), but was {number}."
            ),
            "contamination" if is_series => reject!(
                "detect_anomalies settings for '{name}' does not apply to model type {model_type}."
            ),
            "contamination" if !(0.0..=0.5).contains(&number) => reject!(
                "detect_anomalies settings for '{name}' must be within [0, 0.5], but was {number}."
            ),
            "horizon" if number <= 0.0 => reject!(
                "Setting field `{name}` must be positive, but got {number} in function {function}."
            ),
            "confidence_level" if !is_probability => reject!(
                "Setting field `{name}` must be within [0, 1), but was {number} in function \
                 {function}."
            ),
            "top_k_features" if number <= 0.0 && self.name == "ML.EXPLAIN_PREDICT" => reject!(
                "explain_predict setting for '{name}' must be a positive integer, but was {number}."
            ),
            "top_k_features" if number <= 0.0 => reject!(
                "Setting field `{name}` must be a positive number but the value is {number}."
            ),
            "categorical_default_threshold" | "numerical_default_threshold" if !is_probability => {
                reject!("{name} should be in the range of [0, 1), but was given {number}")
            }
            _ => {}
        }
        let most = match name {
            "top_k" | "num_rank_histogram_buckets" => 1e4,
            "num_quantiles" | "num_array_length_quantiles" => 1e5,
            _ if name.starts_with("num_") => 1e3,
            _ => return Ok(()),
        };
        if !(1.0..=most).contains(&number) {
            reject!(
                "Setting field '{name}' of {} must be an integer between [1, {most}], but the \
                 value is {number}.",
                self.name
            );
        }
        Ok(())
    }
}

fn setting_named(fields: &[StructField], name: &str) -> Option<usize> {
    let is_named = |field: &StructField| {
        let known = field.name.as_deref();
        known.is_some_and(|known| known.eq_ignore_case(name))
    };
    fields.iter().position(is_named)
}
