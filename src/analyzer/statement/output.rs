use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;

pub(super) fn reject_unreturnable_types(statement: &r::Statement, span: Span) -> Result<()> {
    let columns = match statement {
        r::Statement::Query(query) => &query.output_columns,
        r::Statement::CreateTableAsSelect(create) => &create.output_column_list,
        r::Statement::CreateView(create) => &create.base.output_column_list,
        r::Statement::CreateMaterializedView(create) => &create.base.output_column_list,
        r::Statement::CreateTableFunction(create) => &create.output_column_list,
        r::Statement::ExportData(export) => &export.output_column_list,
        r::Statement::CreateFunction(create) => return reject_type(&create.return_type, span),
        r::Statement::Insert(_)
        | r::Statement::Delete(_)
        | r::Statement::Update(_)
        | r::Statement::Merge(_)
        | r::Statement::Truncate(_)
        | r::Statement::CreateTable(_)
        | r::Statement::CreateExternalTable(_)
        | r::Statement::CreateModel(_)
        | r::Statement::CreateSnapshotTable(_)
        | r::Statement::CreateSchema(_)
        | r::Statement::CreateProcedure(_)
        | r::Statement::CreatePropertyGraph(_)
        | r::Statement::CreateRowAccessPolicy(_)
        | r::Statement::Drop(_)
        | r::Statement::DropFunction(_)
        | r::Statement::DropTableFunction(_)
        | r::Statement::DropMaterializedView(_)
        | r::Statement::DropSnapshotTable(_)
        | r::Statement::DropRowAccessPolicy(_)
        | r::Statement::Grant(_)
        | r::Statement::Revoke(_)
        | r::Statement::AlterObject(_)
        | r::Statement::AlterTableSetOptions(_)
        | r::Statement::CreateEntity(_)
        | r::Statement::AlterEntity(_)
        | r::Statement::CreateIndex(_)
        | r::Statement::AlterIndex(_)
        | r::Statement::DropIndex(_)
        | r::Statement::ExportModel(_)
        | r::Statement::LoadData(_)
        | r::Statement::CreateConnection(_)
        | r::Statement::CreateExternalSchema(_)
        | r::Statement::Undrop(_)
        | r::Statement::Assert(_)
        | r::Statement::Call(_)
        | r::Statement::Begin(_)
        | r::Statement::Commit(_)
        | r::Statement::Rollback(_) => return Ok(()),
    };
    reject_columns(columns, span)
}

fn reject_columns(columns: &[r::OutputColumn], span: Span) -> Result<()> {
    for column in columns {
        reject_type(&column.column.ty, span)?;
    }
    Ok(())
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
