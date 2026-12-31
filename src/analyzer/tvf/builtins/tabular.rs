//! `AI.PREDICT`, and `AI.EVALUATE` of a label: both learn from one table what a column of another
//! one holds.

use super::*;

/// Whether `call` is about a label, not a time series.
pub(super) fn is_tabular(call: Call<'_>) -> bool {
    let is_set = |argument| call.argument(argument).is_some();
    match call.name {
        "AI.EVALUATE" => is_set("label_col") && !is_set("timestamp_col") && !is_set("data_col"),
        name => name == "AI.PREDICT",
    }
}

pub(super) fn result(call: Call<'_>) -> Result<Vec<Column>> {
    let name = call.name;
    let is_prediction = name == "AI.PREDICT";
    let label = match call.argument("label_col").map(r::Expr::as_literal) {
        None => "label",
        Some(Some(r::Value::String(label))) => label,
        Some(_) if is_prediction => {
            reject!(
                "{name} expects the third argument to be a string literal but STRING was passed."
            )
        }
        Some(_) => reject!(
            "{name} expects the label_col to be a STRING literal value but STRING was passed."
        ),
    };
    for argument in ["horizon", "id_cols"] {
        if call.argument(argument).is_some() {
            reject!("{name} doesn't support {argument} as an argument for TabularFM.");
        }
    }
    check_model(call)?;
    if is_prediction {
        check_ensembles(call)?;
    }
    call.reject_duplicate_columns(name)?;
    let label_type = label_type(call, label)?;
    if !is_prediction {
        check_ensembles(call)?;
    }
    let is_class = matches!(label_type, Type::String | Type::Bool);
    let ty = if is_class { label_type } else { &Type::Float64 };
    let predicted = Column::new(format!("predicted_{label}"), ty.clone());
    let probabilities = model::probabilities(&predicted.name, Type::String);
    if is_prediction {
        for column in rows(call) {
            if column.name.eq_ignore_case(&predicted.name) {
                reject!(
                    "{} is a reserved column name for the output of {name}.",
                    predicted.name
                );
            }
            if is_class && column.name.eq_ignore_case(&probabilities.name) {
                reject!(
                    "{} is a reserved column name for classification tasks of the output of {name}.",
                    probabilities.name
                );
            }
        }
    }
    let key = if is_class { "class" } else { "number" };
    let columns = call.result(key, |part| match part {
        "$rows" => rows(call).to_vec(),
        "$predicted" => vec![predicted.clone()],
        _ => vec![probabilities.clone()],
    });
    columns.ok_or_else(|| unsupported(name))
}

/// The second table, whose label the call predicts or compares with what it predicts.
fn rows(call: Call<'_>) -> &[Column] {
    let table = call.tables().nth(1);
    table.expect("the signature requires two tables")
}

fn check_model(call: Call<'_>) -> Result<()> {
    let name = call.name;
    match call.argument("model").map(r::Expr::as_literal) {
        None => Ok(()),
        Some(Some(r::Value::String(model))) => {
            let models = ["TabFM 1.0", "TabFM 1.1"];
            if models.iter().any(|known| known.eq_ignore_case(model)) {
                return Ok(());
            }
            reject!(
                "model of {name} is expected to be a STRING literal with value 'TabFM 1.0' or \
                 'TabFM 1.1', but value '{model}' was passed."
            )
        }
        Some(_) => {
            reject!("model of {name} is expected to be a STRING literal, but STRING was passed.")
        }
    }
}

fn check_ensembles(call: Call<'_>) -> Result<()> {
    let name = call.name;
    match call.argument("n_ensembles").map(r::Expr::as_literal) {
        None => Ok(()),
        Some(Some(r::Value::Int64(count))) if *count >= 1 => Ok(()),
        Some(Some(r::Value::Int64(count))) => {
            reject!("n_ensembles for {name} must be greater than or equal to 1, but got {count}.")
        }
        Some(_) => {
            reject!("{name} expects the argument 'n_ensembles' to be an integer literal.")
        }
    }
}

/// The type of the label in the first table, once the second one has the same columns.
fn label_type<'a>(call: Call<'a>, label: &str) -> Result<&'a Type> {
    let name = call.name;
    let (training, rows) = (call.table(), rows(call));
    // What is to be predicted need not be there, and is ignored if it is.
    let needs_label = name == "AI.EVALUATE";
    let (mut missing, mut mismatched, mut unsupported) = (Vec::new(), Vec::new(), Vec::new());
    for column in training {
        let Column { name, ty, .. } = column;
        if !ty.is_numeric() && !matches!(ty, Type::String | Type::Bool) {
            unsupported.push(name.to_string());
        }
        if !needs_label && name.eq_ignore_case(label) {
            continue;
        }
        match column_named(rows, name) {
            None => missing.push(name.to_string()),
            Some(found) if found.ty != *ty => mismatched.push(format!(
                "{name} ({} vs {})",
                ty.debug_string(),
                found.ty.debug_string()
            )),
            Some(_) => {}
        }
    }
    let mut problems = Vec::new();
    for (problem, columns) in [
        ("in training table not found in inference table", missing),
        ("with type mismatches", mismatched),
        ("with unsupported types", unsupported),
    ] {
        if !columns.is_empty() {
            problems.push(format!("Column(s) {problem}: {}", columns.join(", ")));
        }
    }
    let found = column_named(training, label);
    let is_evaluated = !needs_label || column_named(rows, label).is_some();
    for (is_found, table) in [(found.is_some(), "training"), (is_evaluated, "inference")] {
        if !is_found {
            problems.push(format!(
                "Label column \"{label}\" not found in {table} table"
            ));
        }
    }
    match found {
        Some(column) if problems.is_empty() => Ok(&column.ty),
        _ => reject!(
            "Incompatible table schemas for {name}: {}.",
            problems.join("; ")
        ),
    }
}

pub(super) fn check_planned(call: Call<'_>) -> Result<()> {
    let model = call.string("model").unwrap_or("TabFM 1.1");
    if let Some(count) = call.integer("n_ensembles") {
        if model.eq_ignore_case("TabFM 1.0") {
            reject!("Ensemble is not supported for model {model}.");
        }
        if count > 32 {
            reject!("n_ensembles for {model} must be less than or equal to 32, but got {count}.");
        }
    }
    // All columns but the label.
    match call.table().len() - 1 {
        0 => reject!("Training table must contain at least one feature column."),
        1..=128 => Ok(()),
        count => reject!(
            "The number of features {count} exceeds the maximum allowed number of features 128."
        ),
    }
}
