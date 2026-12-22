use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast;
use crate::ast::visit::Node;
use crate::resolved as r;
use crate::types::Type;

const MODEL_TYPES: &str = "arima arima_plus arima_plus_xreg autoencoder automl_classifier \
     automl_regressor boosted_tree_classifier boosted_tree_regressor contribution_analysis \
     dnn_classifier dnn_linear_combined_classifier dnn_linear_combined_regressor dnn_regressor \
     kmeans linear_reg logistic_reg matrix_factorization onnx pca random_forest_classifier \
     random_forest_regressor tensorflow tensorflow_lite transform_only xgboost";

/// The options that tell what a model is; all but the first make it a remote one.
const TYPE_OPTIONS: [&str; 5] = [
    "model_type",
    "endpoint",
    "hugging_face_model_id",
    "model_garden_model_name",
    "remote_service_type",
];

pub(crate) fn is_model_type(written: &str) -> bool {
    let mut types = MODEL_TYPES.split(' ');
    types.any(|model_type| model_type.eq_ignore_case(written))
}

/// What hyperparameter tuning tries for an option.
#[derive(Clone, Copy)]
pub(crate) enum Hyperparameter {
    Integer,
    Number,
    String,
    Layers,
}

impl Hyperparameter {
    pub(crate) fn of_option(name: &str) -> Option<Self> {
        Some(match crate::ascii::lower(name).as_str() {
            "batch_size"
            | "max_tree_depth"
            | "min_tree_child_weight"
            | "num_clusters"
            | "num_factors"
            | "num_parallel_tree" => Hyperparameter::Integer,
            "colsample_bylevel" | "colsample_bynode" | "colsample_bytree" | "dropout"
            | "l1_reg" | "l1_reg_activation" | "l2_reg" | "learn_rate" | "min_split_loss"
            | "subsample" | "wals_alpha" => Hyperparameter::Number,
            "activation_fn"
            | "booster_type"
            | "dart_normalize_type"
            | "optimizer"
            | "tree_method" => Hyperparameter::String,
            "hidden_units" => Hyperparameter::Layers,
            _ => return None,
        })
    }

    pub(crate) fn takes(self, ty: &Type) -> bool {
        match self {
            Hyperparameter::Integer => *ty == Type::Int64,
            Hyperparameter::Number => ty.is_numeric(),
            Hyperparameter::String => *ty == Type::String,
            Hyperparameter::Layers => matches!(ty, Type::Struct(_)),
        }
    }

    /// What `HPARAM_CANDIDATES` supports for the option, as its error lists it.
    pub(crate) fn candidates(self) -> &'static str {
        match self {
            Hyperparameter::Integer => "ARRAY type: ARRAY<INT64>",
            Hyperparameter::Number => "ARRAY type: ARRAY<INT64>; ARRAY<FLOAT>",
            Hyperparameter::String => "ARRAY type: ARRAY<STRING>",
            Hyperparameter::Layers => "ARRAY type: ARRAY<STRUCT<ARRAY>>",
        }
    }
}

/// The error of a model that lacks what training it needs.
pub(crate) fn missing_training_option(
    stmt: &ast::CreateModelStatement,
    options: &[r::ResolvedOption],
) -> Option<&'static str> {
    let checks_its_connection_first = stmt.is_remote && stmt.with_connection.is_some();
    let sets_its_type = |option: &r::ResolvedOption| {
        TYPE_OPTIONS
            .iter()
            .any(|name| name.eq_ignore_case(&option.name))
            && !option.value.is_null_literal()
    };
    if checks_its_connection_first || options.iter().any(sets_its_type) {
        None
    } else if options.is_empty() {
        Some("training options cannot be empty")
    } else {
        Some("Option MODEL_TYPE must be specified in the model training.")
    }
}

pub(crate) fn queries_of(stmt: &ast::CreateModelStatement) -> impl Iterator<Item = &ast::Query> {
    stmt.query.iter().chain(
        stmt.queries
            .iter()
            .flat_map(|list| list.iter().map(|aliased| &*aliased.query)),
    )
}

pub(crate) fn graphs_read_by(query: &ast::Query) -> impl Iterator<Item = &ast::PathExpression> {
    Node::Query(query)
        .descendants()
        .filter_map(|node| match node {
            Node::GraphTableQuery(graph) => graph.graph.as_ref(),
            Node::GqlGraphPatternQuery(graph) => graph.graph.as_ref(),
            Node::GqlLinearOpsQuery(graph) => graph.graph.as_ref(),
            _ => None,
        })
}

/// Whether the TRANSFORM clause calls a function or repeats an output name, which BigQuery
/// reports ahead of missing training options.
pub(crate) fn has_invalid_transform(stmt: &ast::CreateModelStatement) -> bool {
    let Some(transform) = &stmt.transform else {
        return false;
    };
    let calls_a_function = Node::TransformClause(transform).descendants().any(|node| {
        matches!(
            node,
            Node::Expr(ast::Expr::FunctionCall { .. } | ast::Expr::AnalyticFunctionCall { .. })
        )
    });
    let mut names = NameSet::default();
    let repeats_a_name = transform
        .select_list
        .iter()
        .filter_map(transform_output_name)
        .any(|name| !names.insert(name));
    calls_a_function || repeats_a_name
}

fn transform_output_name(column: &ast::SelectColumn) -> Option<&str> {
    let ast::SelectColumn::Expr { expr, alias, .. } = column else {
        return None;
    };
    match (alias, expr) {
        (Some(alias), _) => Some(alias.name.as_str()),
        (None, ast::Expr::Path(path)) => path.names.last().map(ast::Identifier::as_str),
        (None, _) => None,
    }
}
