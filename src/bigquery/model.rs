use crate::ascii::{EqIgnoreCase as _, NameSet};
use crate::ast;
use crate::ast::visit::Node;
use crate::error::{Error, Result};
use crate::function::{BuiltinFunction, FunctionKind};
use crate::resolved as r;
use crate::stable_sort;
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

/// The error of a model that cannot be trained, which BigQuery gives once the tables are found.
pub(crate) fn training_error(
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
    if checks_its_connection_first {
        None
    } else if options.is_empty() {
        Some("training options cannot be empty")
    } else if stmt.transform.is_some() && stmt.queries.is_some() {
        Some("TRANSFORM clause cannot be used with aliased query list.")
    } else if !options.iter().any(sets_its_type) {
        Some("Option MODEL_TYPE must be specified in the model training.")
    } else {
        None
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

/// The error of the clauses that BigQuery checks before it reads the training query.
pub(crate) fn clause_error(stmt: &ast::CreateModelStatement) -> Option<Error> {
    let transform = stmt.transform.as_ref().map_or(Ok(()), check_transform);
    transform.err().or_else(|| repeated_alias(stmt))
}

fn check_transform(transform: &ast::TransformClause) -> Result<()> {
    let mut has_subquery = false;
    let mut unsupported = Vec::new();
    let mut pending = vec![Node::TransformClause(transform)];
    while let Some(node) = pending.pop() {
        match node {
            Node::Query(_) => {
                has_subquery = true;
                continue;
            }
            Node::Expr(ast::Expr::FunctionCall { name, span, .. }) if !is_transform(name) => {
                unsupported.push((span.end, name.to_sql().trim_matches('`').to_owned()));
            }
            _ => {}
        }
        node.children(&mut pending);
    }
    let mut refused = Vec::new();
    if has_subquery {
        refused.push("Subquery is not supported in TRANSFORM clause".to_owned());
    }
    if !unsupported.is_empty() {
        stable_sort::sort_by(&mut unsupported, Ord::cmp);
        let mut names: Vec<&str> = Vec::new();
        for (_, name) in &unsupported {
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let names = names.join(", ");
        refused.push(format!(
            "Functions '{names}' are not supported in TRANSFORM clause"
        ));
    }
    if !refused.is_empty() {
        reject!("{}", refused.join(". "));
    }
    let mut seen = NameSet::default();
    for column in &*transform.select_list {
        if let Some(name) = column_name(column)
            && !seen.insert(name)
        {
            reject!(
                column.span(),
                "Duplicate column names in the TRANSFORM clause are not supported. Found \
                 duplicate: {name}"
            );
        }
    }
    Ok(())
}

fn column_name(column: &ast::SelectColumn) -> Option<&str> {
    let ast::SelectColumn::Expr { expr, alias, .. } = column else {
        return None;
    };
    match (alias, expr.unparenthesized()) {
        (Some(alias), _) => Some(alias.name.as_str()),
        (None, ast::Expr::Path(path)) => path.names.last().map(ast::Identifier::as_str),
        (None, _) => None,
    }
}

/// Whether a TRANSFORM clause may call the function: one that computes from a single row, or a
/// preprocessing function of `ML`. Each function of the registry was measured.
fn is_transform(path: &ast::PathExpression) -> bool {
    let names = path.name_strs();
    let names = match &names[..] {
        [safe, function @ ..] if !function.is_empty() && safe.eq_ignore_case("SAFE") => function,
        names => names,
    };
    let Some(function) = BuiltinFunction::lookup(names) else {
        return false;
    };
    let name = names.join(".").to_ascii_lowercase();
    match name.split_once('.') {
        Some(("ml", name)) => !matches!(
            name,
            "convert_color_space"
                | "convert_image_type"
                | "decode_image"
                | "distance"
                | "lp_norm"
                | "normalizer"
                | "resize_image"
                | "tfdv_validate"
        ),
        Some(("ai", name)) => name == "if",
        Some(("obj", _)) => false,
        _ => {
            function.kind() == FunctionKind::Scalar
                && !matches!(
                    name.as_str(),
                    "bag_of_words"
                        | "contains_substr"
                        | "dlp_deterministic_decrypt"
                        | "dlp_deterministic_encrypt"
                        | "dlp_key_chain"
                        | "search"
                        | "st_regionstats"
                )
        }
    }
}

fn repeated_alias(stmt: &ast::CreateModelStatement) -> Option<Error> {
    let mut aliases = NameSet::default();
    let mut names = stmt.queries.iter().flatten().map(|aliased| &aliased.name);
    let repeated = names.find(|alias| !aliases.insert(&alias.name))?;
    let alias = &repeated.name;
    Some(invalid!(
        repeated.span,
        "Duplicate alias {alias} for aliased query list"
    ))
}
