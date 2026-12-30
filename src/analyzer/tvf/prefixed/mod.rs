//! The columns of BigQuery's table functions whose name has a prefix, such as `AI.FORECAST`, and
//! what they refuse.

use super::{ResolvedTvfCall, invalid_tvf};
use crate::analyzer::{Analyzer, Scope, SharedNames};
use crate::ascii::{AsciiCase as _, NameSet};
use crate::ast;
use crate::bigquery::table_function::{self, columns};
use crate::catalog::{Column, TableValuedFunctionArgument};
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};

mod model;
mod table;
mod time_series;

const FORECAST_METRICS: &str = "mean_absolute_error FLOAT64, mean_squared_error FLOAT64, \
                                root_mean_squared_error FLOAT64, \
                                mean_absolute_percentage_error FLOAT64, \
                                symmetric_mean_absolute_percentage_error FLOAT64";

const VALIDATION: &str = "input STRING, metric STRING, threshold FLOAT64, value FLOAT64, \
                          is_anomaly BOOL";

/// A call whose arguments match those that its function declares.
#[derive(Clone, Copy)]
struct Call<'a> {
    name: &'static str,
    declared: &'a [TableValuedFunctionArgument],
    arguments: &'a [r::TvfArgument],
}

impl Analyzer<'_> {
    pub(super) fn resolve_prefixed_tvf(
        &mut self,
        signature: &'static str,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<ResolvedTvfCall> {
        let name = table_function::name(signature);
        let declared = table_function::declared(signature);
        if declared.is_empty() {
            return Err(unsupported(name));
        }
        let arguments = self.resolve_tvf_arguments(tvf, scope, &declared, name, input)?;
        let call = Call {
            name,
            declared: &declared,
            arguments: &arguments,
        };
        let written = tvf.name.name_strs().join(".");
        let result_schema = call
            .result()
            .map_err(|error| invalid_tvf(tvf, &written, AnalysisKind::Invalid, error))?;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Prefixed(name),
            arguments,
            result_schema,
        })
    }
}

/// Refuses what BigQuery refuses in the call only once it plans the statement.
pub(super) fn check_planned(name: &'static str, arguments: &[r::TvfArgument]) -> Result<()> {
    let signature = table_function::signature(&[name]).expect("a function by its name");
    let call = Call {
        name,
        declared: &table_function::declared(signature),
        arguments,
    };
    table::check_planned(call)
}

fn unsupported(name: &str) -> Error {
    Error::unsupported(format!("table function {name}"))
}

impl<'a> Call<'a> {
    fn result(self) -> Result<Vec<Column>> {
        for argument in self.arguments {
            if let r::TvfArgument::Expr(settings) = argument
                && let Type::Struct(fields) = settings.ty()
            {
                self.check_settings(settings, fields)?;
            }
        }
        match self.arguments.first() {
            Some(r::TvfArgument::Model(model)) => model::result(self, model),
            _ => table::result(self),
        }
    }

    fn check_settings(self, settings: &r::Expr, fields: &[StructField]) -> Result<()> {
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
        let known = match self.name {
            "ML.ARIMA_EVALUATE" => "show_all_candidate_models",
            "ML.CENTROIDS" | "ML.WEIGHTS" => "standardize",
            "ML.DESCRIBE_DATA" => "num_quantiles num_array_length_quantiles top_k",
            "ML.DETECT_ANOMALIES" => "contamination anomaly_prob_threshold",
            "ML.EVALUATE" => "threshold trial_id perform_aggregation horizon confidence_level",
            "ML.EXPLAIN_FORECAST" | "ML.FORECAST" => "horizon confidence_level",
            "ML.EXPLAIN_PREDICT" => "threshold trial_id top_k_features approx_feature_contrib",
            "ML.GENERATE_EMBEDDING" | "ML.ROC_CURVE" => "trial_id",
            "ML.PREDICT" => "threshold keep_original_columns trial_id",
            "ML.TFDV_DESCRIBE" => {
                "num_histogram_buckets num_quantiles_histogram_buckets \
                 num_values_histogram_buckets num_rank_histogram_buckets"
            }
            "ML.VALIDATE_DATA_DRIFT" | "ML.VALIDATE_DATA_SKEW" => {
                "numerical_default_threshold categorical_default_threshold numerical_metric_type \
                 categorical_metric_type thresholds enable_visualization_link"
            }
            _ => return Ok(()),
        };
        let function = match self.name {
            "ML.CENTROIDS" => "WEIGHTS",
            "ML.EXPLAIN_FORECAST" | "ML.FORECAST" => self.name,
            _ => self.short_name(),
        };
        for (index, field) in fields.iter().enumerate() {
            let name = field.name.as_deref().unwrap_or_default();
            if !known.split(' ').any(|known| known.eq_ignore_case(name)) {
                reject!("Found unsupported setting field `{name}` in function {function}.");
            }
            if setting_named(&fields[..index], name).is_some() {
                reject!("Found duplicated setting field `{name}` in function {function}.");
            }
        }
        Ok(())
    }

    /// The value of a field of the settings.
    fn setting(self, name: &str) -> Option<&'a r::Value> {
        self.arguments.iter().find_map(|argument| {
            let settings = argument.as_expr()?;
            let Type::Struct(fields) = settings.ty() else {
                return None;
            };
            let index = setting_named(fields, name)?;
            match settings {
                r::Expr::MakeStruct { fields, .. } => fields[index].as_literal(),
                _ => match settings.as_literal()? {
                    r::Value::Struct(values) => values.get(index),
                    _ => None,
                },
            }
        })
    }

    /// The argument with this name, unless the call leaves it out or passes NULL.
    fn argument(self, name: &str) -> Option<&'a r::Expr> {
        let is_named =
            |declared: &TableValuedFunctionArgument| declared.name.as_deref() == Some(name);
        let index = self.declared.iter().position(is_named)?;
        let value = self.arguments[index].as_expr()?;
        (!value.is_null_literal()).then_some(value)
    }

    fn string(self, name: &str) -> Option<&'a str> {
        match self.argument(name)?.as_literal()? {
            r::Value::String(value) => Some(value),
            _ => None,
        }
    }

    fn integer(self, name: &str) -> Option<i64> {
        match self.argument(name)?.as_literal()? {
            r::Value::Int64(value) => Some(*value),
            _ => None,
        }
    }

    /// The columns of the tables that the call passes.
    fn tables(self) -> impl Iterator<Item = &'a [Column]> {
        let tables = self
            .arguments
            .iter()
            .filter_map(r::TvfArgument::as_relation);
        tables.map(|table| &table.schema[..])
    }

    fn table(self) -> &'a [Column] {
        self.tables()
            .next()
            .expect("the signature requires a table")
    }

    /// The number of arguments that the call has.
    fn passed(self) -> usize {
        let arguments = self.arguments.iter();
        arguments.filter(|argument| !argument.is_omitted()).count()
    }

    /// The name without its prefix, as errors about a model or its input give it.
    fn short_name(self) -> &'static str {
        self.name.split_once('.').expect("a prefix").1
    }

    fn duplicate_column(self) -> Option<&'a str> {
        self.tables().find_map(|table| {
            let mut seen = NameSet::default();
            let mut names = table.iter().map(|column| &*column.name);
            names.find(|name| !name.is_empty() && !seen.insert(name))
        })
    }

    fn reject_duplicate_columns(self, function: &str) -> Result<()> {
        self.duplicate_column().map_or(Ok(()), |name| {
            reject!("Duplicate columns are not allowed in the input data to {function}: {name}")
        })
    }

    /// Like [`Call::reject_duplicate_columns`], for functions that describe each column.
    fn reject_duplicate_expanded_columns(self) -> Result<()> {
        self.duplicate_column().map_or(Ok(()), |name| {
            reject!(
                "Duplicate expanded column '{name}' was found in the input data of {}.",
                self.name
            )
        })
    }
}

fn setting_named(fields: &[StructField], name: &str) -> Option<usize> {
    let is_named = |field: &StructField| {
        let known = field.name.as_deref();
        known.is_some_and(|known| known.eq_ignore_case(name))
    };
    fields.iter().position(is_named)
}

fn column_named<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    columns
        .iter()
        .find(|column| column.name.eq_ignore_case(name))
}
