//! The table functions BigQuery has that this crate does not support.

use crate::ascii::EqIgnoreCase as _;

/// Their names by dataset, as BigQuery named them in dry runs of 2026-12-22.
const UNSUPPORTED: [(&str, &[&str]); 4] = [
    (
        "AI",
        &[
            "DETECT_ANOMALIES",
            "EVALUATE",
            "FORECAST",
            "GENERATE_EMBEDDING",
            "GENERATE_TABLE",
            "GENERATE_TEXT",
            "KEY_DRIVERS",
            "PREDICT",
            "RANK",
            "SEARCH",
            "TRANSCRIBE",
        ],
    ),
    (
        "ML",
        &[
            "ADVANCED_WEIGHTS",
            "ANNOTATE_IMAGE",
            "ARIMA_COEFFICIENTS",
            "ARIMA_EVALUATE",
            "CENTROIDS",
            "CONFUSION_MATRIX",
            "DESCRIBE_DATA",
            "DETECT_ANOMALIES",
            "ENTITY_FEATURES_AT_TIME",
            "EVALUATE",
            "EXPLAIN_FORECAST",
            "EXPLAIN_PREDICT",
            "FEATURES_AT_TIME",
            "FEATURE_IMPORTANCE",
            "FEATURE_INFO",
            "FORECAST",
            "GENERATE_EMBEDDING",
            "GENERATE_TABLE",
            "GENERATE_TEXT",
            "GENERATE_TEXT_EMBEDDING",
            "GET_INSIGHTS",
            "GLOBAL_EXPLAIN",
            "HOLIDAY_INFO",
            "PREDICT",
            "PRINCIPAL_COMPONENTS",
            "PRINCIPAL_COMPONENT_INFO",
            "PROCESS_DOCUMENT",
            "RECOMMEND",
            "RECONSTRUCTION_LOSS",
            "ROC_CURVE",
            "TFDV_DESCRIBE",
            "TRAINING_INFO",
            "TRANSCRIBE",
            "TRANSFORM",
            "TRANSLATE",
            "TRIAL_INFO",
            "UNDERSTAND_TEXT",
            "VALIDATE_DATA_DRIFT",
            "VALIDATE_DATA_SKEW",
            "WEIGHTS",
        ],
    ),
    ("OBJ", &["LIST"]),
    ("VECTOR_INDEX", &["STATISTICS"]),
];

pub(crate) fn is_unsupported_table_function(path: &[&str]) -> bool {
    let [dataset, name] = path else {
        return false;
    };
    UNSUPPORTED.iter().any(|(unsupported_in, names)| {
        dataset.eq_ignore_case(unsupported_in)
            && names.iter().any(|known| name.eq_ignore_case(known))
    })
}
