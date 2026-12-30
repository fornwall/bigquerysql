use crate::error::{Result, Span};
use crate::resolved as r;
use crate::types::Type;

pub(super) fn reject_unreturnable_types(statement: &r::Statement, span: Span) -> Result<()> {
    if let r::Statement::CreateFunction(create) = statement {
        let result = create.signature.result.iter();
        return { result }.try_for_each(|ty| reject_type(ty, span));
    }
    let query = statement.query();
    let mut columns = query.into_iter().flat_map(|query| &query.output_columns);
    columns.try_for_each(|output| reject_type(&output.column.ty, span))
}

fn reject_type(ty: &Type, span: Span) -> Result<()> {
    let mut remaining = Vec::new();
    let mut next = Some(ty);
    while let Some(ty) = next.take().or_else(|| remaining.pop()) {
        match ty {
            Type::GraphElement(_) | Type::GraphPath(_) => {
                reject!(
                    span,
                    "Returning expressions of type {} is not allowed",
                    ty.internal_name()
                );
            }
            Type::Measure(_) => reject!(
                span,
                "Returning expressions of type MEASURE is not allowed. Use AGG to aggregate \
                 MEASURE types."
            ),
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
