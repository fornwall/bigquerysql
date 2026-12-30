use super::option_values::OptionsClause;
use super::*;
use crate::types::StructField;

/// The only model that BigQuery runs itself.
const MODEL: &str = "embeddinggemma-300m";

pub(super) const SEVERAL_EMBEDDINGS: &str =
    "Multiple generated embedding columns are not supported.";

/// Checks the clause of a generated column, which supports only a call of `AI.EMBED`.
pub(super) fn generated_embedding(
    generated: &r::GeneratedColumn,
    is_asynchronous: bool,
) -> Result<()> {
    let r::Expr::FunctionCall {
        function: Function::Builtin(B::AiEmbed),
        args,
        signature,
        ..
    } = &generated.expression
    else {
        reject!("Unsupported generated column expression.");
    };
    embedded_content(&args[0])?;
    let parameters = signature.arguments(args);
    let passed = parameters.iter().filter(|it| it.occurrences > 0).zip(args);
    let argument = |name| {
        let mut passed = passed.clone();
        passed.find_map(|(parameter, value)| (parameter.name() == Some(name)).then_some(value))
    };
    match argument("model").map(r::Expr::as_literal) {
        None if argument("connection_id").is_none() => {
            reject!("connection_id parameter is required for embedding generation.")
        }
        Some(Some(r::Value::String(model))) if !model.eq_ignore_case(MODEL) => {
            reject!("Model {model} is not supported for AI.EMBED.")
        }
        _ => {}
    }
    if !is_asynchronous {
        reject!("Generated embedding column requires asynchronous option to be true");
    }
    if generated.stored_mode != ast::StoredMode::Stored {
        reject!("Generated embedding column requires stored mode to be STORED");
    }
    if generated.generated_mode != ast::GeneratedMode::Always {
        reject!("Generated embedding column only supports GENERATED_ALWAYS mode");
    }
    Ok(())
}

fn embedded_content(content: &r::Expr) -> Result<()> {
    let is_column = |expr: &r::Expr| matches!(expr, r::Expr::ColumnRef { .. });
    if is_column(content) {
        return Ok(());
    }
    let Some((B::Concat | B::InternalConcatOp, parts)) = content.as_builtin_call() else {
        reject!(
            "Generated embedding column requires the first argument of AI.EMBED to be a column \
             reference, or a CONCAT of column references and string literals."
        );
    };
    for part in parts {
        match part.as_literal() {
            Some(r::Value::Null) => reject!(
                "AI.EMBED content argument CONCAT only supports non-null string literals or \
                 column references."
            ),
            None if !is_column(part) => reject!(
                "AI.EMBED content argument CONCAT only supports column references and string \
                 literals."
            ),
            _ => {}
        }
    }
    if !parts.iter().any(is_column) {
        reject!("AI.EMBED content argument CONCAT must contain at least one column reference.");
    }
    Ok(())
}

/// BigQuery takes a field with `asynchronous = FALSE` as a generated embedding column. An earlier
/// rule on the option reports TRUE and a value that fails to evaluate.
fn is_embedding(field: &DeclaredField<'_>, values: &mut OptionValueChecker<'_>) -> Result<bool> {
    let Some(option) = named_option(&field.annotations.option_list, "asynchronous") else {
        return Ok(false);
    };
    let list = OptionsClause::of_field(OptionTarget::Column, &field.path);
    Ok(values.value(option, &list)?.as_deref() == Some(&r::Value::Bool(false)))
}

/// Rejects `field`, which is `column` or in it, if it is a generated embedding column: no
/// expression generates it.
pub(super) fn embedding_column(
    column: &r::ColumnDefinition,
    field: &DeclaredField<'_>,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    if is_embedding(field, values)? {
        return reject_value(embedding_column_error(column, field));
    }
    Ok(())
}

fn embedding_column_error(column: &r::ColumnDefinition, field: &DeclaredField<'_>) -> String {
    let name = field.name;
    if *field.path != *name {
        return format!(
            "Only columns (top level fields) can be generated columns, a sub field in a RECORD \
             cannot be a generated column. Field {name} is a sub-field"
        );
    }
    if column.default_value.is_some() {
        return format!("Field {name} cannot be a generated column and have a default value.");
    }
    let is_not = |field: &StructField, name: &str, ty: Type| {
        field.name.as_deref() != Some(name) || field.ty != ty
    };
    match field.ty.nested_fields() {
        [] => format!(
            "Field {name} is specified as a generated embedding column, but only RECORD type is \
             allowed."
        ),
        [result, _] if is_not(result, "result", Type::Array(Type::Float64.into())) => {
            "The first subfield of a generated embedding column must be a repeated FLOAT and named \
             'result'."
                .into()
        }
        [_, status] if is_not(status, "status", Type::String) => {
            "The second subfield of a generated embedding column must be a STRING and named \
             'status'."
                .into()
        }
        [_, _] => {
            "Generated mode must be set to GENERATED_ALWAYS for generated embedding columns.".into()
        }
        _ => format!(
            "Field {name} is specified as a generated embedding column, but it must have exactly \
             two subfields."
        ),
    }
}

/// The rules on the generated embedding columns that an `ALTER TABLE` adds.
pub(super) fn added_embedding_columns(
    alter: &r::AlterObjectStmt,
    values: &mut OptionValueChecker<'_>,
) -> Result<()> {
    let mut names = Vec::new();
    for field in fields::added_columns(alter).map(DeclaredField::of) {
        if is_embedding(&field, values)? {
            names.push(format!("`{}`", field.name));
        }
    }
    if names.len() > 1 {
        let table = alter.name_path.join(".");
        return reject_value(format!(
            "Table `{}` cannot add generated column {} because only one generated column is allowed \
             per table.",
            table.rsplit('.').next().unwrap_or_default(),
            names.join(", ")
        ));
    }
    for column in fields::added_columns(alter) {
        for field in declared_fields(column) {
            embedding_column(column, &field, values)?;
        }
    }
    Ok(())
}
