use super::*;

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
    let is_unreturnable = |ty: &Type| {
        matches!(
            ty,
            Type::GraphElement(_) | Type::GraphPath(_) | Type::Measure(_)
        )
    };
    match ty.find_leaf(true, &mut { is_unreturnable }) {
        None => Ok(()),
        Some(Type::Measure(_)) => Err(invalid!(
            span,
            "Returning expressions of type MEASURE is not allowed. Use AGG to aggregate MEASURE \
             types."
        )),
        Some(ty) => Err(invalid!(
            span,
            "Returning expressions of type {} is not allowed",
            ty.internal_name()
        )),
    }
}
