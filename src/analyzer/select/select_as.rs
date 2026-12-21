use crate::analyzer::scope::NamedColumn;
use crate::analyzer::{Analyzer, is_internal_alias, project_scan, types};
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::{StructField, Type};
use std::sync::Arc;

const MAKE_STRUCT_PRODUCER: &str = "$make_struct";
const STRUCT_COLUMN: &str = "$struct";
const VALUE_COLUMN: &str = "$value_column";

pub(in crate::analyzer) fn is_value_table(namelist: &[NamedColumn]) -> bool {
    matches!(namelist, [only] if only.is_value_table_column)
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn resolve_select_as(
        &mut self,
        select_as: &ast::SelectAs,
        scan: r::Scan,
        namelist: Vec<NamedColumn>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        match &select_as.mode {
            ast::SelectAsMode::Struct => {
                if namelist
                    .iter()
                    .any(|column| matches!(column.column.ty, Type::Measure(_)))
                {
                    return Err(Error::invalid_clause(
                        Some(select_as.span),
                        "SELECT AS STRUCT cannot contain MEASURE",
                    ));
                }
                Ok(self.convert_scan_to_struct(scan, &namelist))
            }
            ast::SelectAsMode::Value => {
                let [only] = &namelist[..] else {
                    return Err(Error::invalid_clause(
                        Some(select_as.span),
                        "SELECT AS VALUE query must have exactly one column",
                    ));
                };
                let column = only.column.clone();
                Ok((scan, vec![NamedColumn::value_table(VALUE_COLUMN, column)]))
            }
            ast::SelectAsMode::TypeName(path) => {
                let ty = types::resolve_type_path(
                    path,
                    path.span,
                    self.catalog,
                    crate::bigquery::type_name::TypeNames::WithInt64Aliases,
                )?;
                Err(Error::invalid_clause(
                    Some(path.span),
                    if matches!(ty, Type::Struct(_)) {
                        "Constructing named STRUCT types in subqueries not implemented yet"
                    } else {
                        "SELECT AS TypeName can only be used for type STRUCT"
                    },
                ))
            }
        }
    }

    pub(in crate::analyzer) fn make_struct_from_namelist(
        &mut self,
        namelist: &[NamedColumn],
    ) -> (r::Expr, r::ResolvedColumn) {
        let fields: Vec<StructField> = namelist
            .iter()
            .map(|nc| StructField {
                name: (!is_internal_alias(&nc.name)).then(|| nc.name.to_string()),
                ty: nc.column.ty.clone(),
            })
            .collect();
        let field_exprs: Vec<r::Expr> = namelist
            .iter()
            .map(|nc| self.column_ref(&nc.column))
            .collect();
        let make_struct = r::Expr::MakeStruct {
            fields: field_exprs,
            ty: Type::Struct(Arc::new(fields)),
        };
        let column = self.new_column_for_expr(MAKE_STRUCT_PRODUCER, STRUCT_COLUMN, &make_struct);
        (make_struct, column)
    }

    fn convert_scan_to_struct(
        &mut self,
        scan: r::Scan,
        namelist: &[NamedColumn],
    ) -> (r::Scan, Vec<NamedColumn>) {
        let (make_struct, column) = self.make_struct_from_namelist(namelist);
        let computed = r::ComputedColumn {
            column: column.clone(),
            expr: make_struct,
        };
        let scan = project_scan(scan, vec![computed], vec![column.clone()]);
        (scan, vec![NamedColumn::value_table(STRUCT_COLUMN, column)])
    }
}
