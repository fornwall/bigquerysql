use crate::ascii::{AsciiCase as _, NameSet};
use crate::ast;
use crate::ast::visit::Node;
use crate::error::{Error, Result};
use crate::function::{BuiltinFunction, FunctionKind};
use crate::stable_sort;
use crate::types::Type;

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
        Some(match name.to_lower().as_str() {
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

/// The error of syntax that BigQuery does not know when it parses the statement once more to train
/// the model. What it cannot parse comes before what it does not support.
pub(crate) fn unknown_syntax(stmt: &ast::CreateModelStatement) -> Option<Error> {
    use ast::BinaryOp::{IsDistinctFrom, IsNotDistinctFrom};
    let nodes = Node::CreateModelStatement(stmt).descendants();
    let found = nodes.filter_map(|node| {
        Some(match node {
            Node::FromQuery(query) => (false, query.span.start, "Syntax error: Unexpected FROM"),
            // SHORTCUT: the token that ends the text differs in parentheses and after an alias.
            Node::MatchRecognizeClause(clause) => (
                false,
                clause.span.start,
                "Syntax error: Expected end of input but got \"(\"",
            ),
            Node::GraphTableQuery(graph) if graph.graph.is_some() => (
                false,
                graph.span.start,
                "Syntax error: Expected \")\" but got keyword MATCH",
            ),
            Node::Expr(ast::Expr::Binary {
                op: IsDistinctFrom | IsNotDistinctFrom,
                span,
                ..
            }) => (true, span.end, "IS DISTINCT FROM is not supported"),
            Node::Select(select) if select.from.is_some() => {
                let qualify = select.qualify.as_ref()?;
                (true, qualify.span.end, "QUALIFY is not supported")
            }
            _ => return None,
        })
    });
    let (.., message) = found.min_by_key(|(is_parsed, at, _)| (*is_parsed, *at))?;
    Some(invalid!("{message}"))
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
            Node::FunctionCall(call) if !is_transform(&call.name) => {
                let name = call.name.to_sql();
                unsupported.push((call.span.end, name.trim_matches('`').to_owned()));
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
    for column in &*transform.list.0.select_list {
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
