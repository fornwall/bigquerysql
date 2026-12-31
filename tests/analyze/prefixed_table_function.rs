use crate::schema::columns;
use bigquerysql::SimpleCatalog;
use bigquerysql::catalog::Model;
use bigquerysql::resolved::Statement;

/// The models that the recorded answers are about, by what BigQuery's API says of them.
pub(crate) fn catalog() -> SimpleCatalog {
    let model = |name: &str, model_type: &str| Model {
        full_name: format!("ds.{name}"),
        model_type: model_type.to_owned(),
        ..Model::default()
    };
    let labels = |labels: &[&str]| labels.iter().map(|&label| label.to_owned()).collect();
    let time_series = |name: &str, model_type: &str| Model {
        time_series_timestamp_column: "t".to_owned(),
        time_series_data_column: "v".to_owned(),
        ..model(name, model_type)
    };
    let models = [
        Model {
            feature_columns: columns("x INT64, s STRING"),
            label_columns: columns("predicted_y INT64"),
            enable_global_explain: true,
            ..model("linear", "LINEAR_REGRESSION")
        },
        Model {
            feature_columns: columns("x INT64"),
            label_columns: columns("predicted_y STRING"),
            class_labels: labels(&["a", "b"]),
            ..model("logistic", "LOGISTIC_REGRESSION")
        },
        Model {
            feature_columns: columns("x INT64"),
            label_columns: columns("predicted_label BOOL"),
            ..model("logistic_bool", "LOGISTIC_REGRESSION")
        },
        Model {
            feature_columns: columns("x INT64, z FLOAT64"),
            label_columns: columns("predicted_label INT64"),
            transform_columns: columns("x2 INT64, z1 FLOAT64, label INT64"),
            class_labels: labels(&["0", "1", "2"]),
            enable_global_explain: true,
            ..model("multiclass", "LOGISTIC_REGRESSION")
        },
        Model {
            label_columns: columns("predicted_label STRING"),
            class_labels: labels(&["9e", "a b", "c-d"]),
            ..model("words", "LOGISTIC_REGRESSION")
        },
        Model {
            feature_columns: columns("userId INT64, movieId INT64"),
            label_columns: columns("predicted_rating FLOAT64"),
            ..model("recommender", "MATRIX_FACTORIZATION")
        },
        Model {
            feature_columns: columns("x INT64, s STRING"),
            ..model("kmeans", "KMEANS")
        },
        Model {
            feature_columns: columns("x INT64, z INT64, w INT64"),
            num_principal_components: 2,
            ..model("pca", "PCA")
        },
        time_series("arima", "ARIMA_PLUS"),
        Model {
            time_series_id_columns: columns("id INT64, k STRING"),
            ..time_series("arima_by_id", "ARIMA_PLUS")
        },
        Model {
            feature_columns: columns("f INT64"),
            ..time_series("arima_xreg", "ARIMA_PLUS_XREG")
        },
        model("contribution", "CONTRIBUTION_ANALYSIS"),
        Model {
            feature_columns: columns("x INT64, z FLOAT64"),
            transform_columns: columns("x2 INT64, z1 FLOAT64"),
            ..model("transform", "TRANSFORM_ONLY")
        },
        model("remote", "MODEL_TYPE_UNSPECIFIED"),
    ];
    models
        .into_iter()
        .fold(crate::catalog(), SimpleCatalog::with_model)
}

/// The columns of the query, as `CREATE TABLE` lists them.
pub(crate) fn result(sql: &str, catalog: &SimpleCatalog) -> bigquerysql::Result<String> {
    let analysis = crate::request(sql, catalog)?;
    let Statement::Query(query) = analysis.statement() else {
        panic!("`{sql}` is a query");
    };
    let columns = query.output_columns.iter();
    let columns: Vec<_> = columns
        .map(|output| format!("{} {}", output.name, output.column.ty))
        .collect();
    Ok(columns.join(", "))
}

#[test]
fn a_label_is_predicted_from_at_most_128_columns() {
    let predict = |count: usize| {
        let features = (0..count).map(|index| format!("1 AS f{index}"));
        let features = features.collect::<Vec<_>>().join(", ");
        let sql = format!(
            "SELECT predicted_v FROM AI.PREDICT((SELECT {features}, 2 AS v), (SELECT {features}), \
             label_col => 'v')"
        );
        result(&sql, &SimpleCatalog::new())
    };
    assert_eq!(predict(128).unwrap(), "predicted_v FLOAT64");
    assert_eq!(
        predict(129).unwrap_err().to_string(),
        "The number of features 129 exceeds the maximum allowed number of features 128."
    );
}
