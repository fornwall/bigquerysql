use super::*;
use crate::bigquery::type_name::TypeNames;

const MAKE_STRUCT_PRODUCER: &str = "$make_struct";
const STRUCT_COLUMN: &str = "$struct";
const VALUE_COLUMN: &str = "$value_column";

impl Analyzer<'_> {
    pub(crate) fn resolve_select_as(
        &mut self,
        select_as: &ast::SelectAs,
        scan: r::Scan,
        namelist: &[NamedColumn],
    ) -> Result<(r::Scan, SharedNames)> {
        match &select_as.mode {
            ast::SelectAsMode::Struct => {
                let mut types = namelist.iter().map(|named| &named.column.ty);
                if types.any(|ty| matches!(ty, Type::Measure(_))) {
                    reject!(select_as.span, "SELECT AS STRUCT cannot contain MEASURE");
                }
                let computed = self.make_struct_from_namelist(namelist);
                let column = computed.column.clone();
                let scan = project_scan(scan, vec![computed], vec![column.clone()]);
                let named = NamedColumn::value_table(STRUCT_COLUMN, column);
                Ok((scan, shared_names([named])))
            }
            ast::SelectAsMode::Value => {
                let [only] = namelist else {
                    reject!(
                        select_as.span,
                        "SELECT AS VALUE query must have exactly one column"
                    );
                };
                let named = NamedColumn::value_table(VALUE_COLUMN, only.column.clone());
                Ok((scan, shared_names([named])))
            }
            ast::SelectAsMode::TypeName(path) => {
                types::resolve_type_path(path, path.span, TypeNames::WithInt64Aliases)?;
                Err(invalid!(
                    path.span,
                    "SELECT AS TypeName can only be used for type STRUCT"
                ))
            }
        }
    }

    pub(crate) fn make_struct_from_namelist(
        &mut self,
        namelist: &[NamedColumn],
    ) -> r::ComputedColumn {
        let columns = namelist.iter();
        let defined = columns.clone().map(|nc| StructField {
            name: (!is_internal_alias(&nc.name)).then(|| nc.name.to_string()),
            ty: nc.column.ty.clone(),
        });
        let make_struct = r::Expr::MakeStruct {
            fields: columns.map(|nc| self.column_ref(&nc.column)).collect(),
            ty: Type::Struct(Arc::new(defined.collect())),
        };
        self.compute_column(MAKE_STRUCT_PRODUCER, STRUCT_COLUMN.into(), make_struct)
    }
}
