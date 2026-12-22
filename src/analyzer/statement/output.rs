use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

pub(super) fn reject_unreturnable_types(statement: &r::Statement, span: Span) -> Result<()> {
    if let r::Statement::CreateFunction(create) = statement {
        let result = create.signature.result.iter();
        return { result }.try_for_each(|ty| reject_type(ty, span));
    }
    let mut columns = statement.output_columns().iter();
    columns.try_for_each(|output| reject_type(&output.column.ty, span))
}

fn reject_type(ty: &Type, span: Span) -> Result<()> {
    let mut remaining = Vec::new();
    let mut next = Some(ty);
    while let Some(ty) = next.take().or_else(|| remaining.pop()) {
        match ty {
            Type::GraphElement(_) | Type::GraphPath(_) | Type::Measure(_) => {
                return Err(Error::invalid_clause(
                    Some(span),
                    format!(
                        "Returning expressions of type {} is not allowed",
                        ty.internal_name()
                    ),
                ));
            }
            Type::Array(element) => next = Some(element),
            Type::Struct(fields) => {
                if let Some((first, rest)) = fields.split_first() {
                    next = Some(&first.ty);
                    remaining.extend(rest.iter().rev().map(|field| &field.ty));
                }
            }
            _ => {}
        }
    }
    Ok(())
}
