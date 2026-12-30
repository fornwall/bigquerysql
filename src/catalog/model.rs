use super::Column;

/// A BigQuery ML model, as far as the columns of the table functions over it follow from it.
/// The fields are named after those of the model that BigQuery's API describes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    /// The full name, such as `dataset.model`.
    pub full_name: String,
    /// The type as the API spells it, such as `LINEAR_REGRESSION`. Calls that need it are not
    /// supported for a type that analysis does not know.
    pub model_type: String,
    /// The columns the model was trained on, before its `TRANSFORM` clause.
    pub feature_columns: Vec<Column>,
    /// The columns it predicts, by names such as `predicted_label`. The API leaves out that of a
    /// matrix factorization, `predicted_rating` for the training option `rating_col='rating'`.
    pub label_columns: Vec<Column>,
    /// The columns its `TRANSFORM` clause computes, by which it may also pass on labels.
    pub transform_columns: Vec<Column>,
    /// The labels that a classification model tells apart, as text.
    pub class_labels: Vec<String>,
    /// The columns that tell apart the time series of a time series model.
    pub time_series_id_columns: Vec<Column>,
    /// The name of the column with the times of a time series model.
    pub time_series_timestamp_column: String,
    /// The name of the column with the values of a time series model.
    pub time_series_data_column: String,
    /// The number of components of a principal component analysis.
    pub num_principal_components: usize,
    /// Whether the training explained the whole model, for `ML.GLOBAL_EXPLAIN`.
    pub enable_global_explain: bool,
}
