use std::sync::Arc;

use crate::analyzer::{Analyzer, NamedColumn};
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn quantify_graph_names(
        &mut self,
        names: &[NamedColumn],
    ) -> (Vec<NamedColumn>, Vec<r::GraphMakeArrayVariable>) {
        let mut group_names = Vec::with_capacity(names.len());
        let mut variables = Vec::with_capacity(names.len());
        for named in names {
            let array = self.new_column(
                named.column.table_name.as_ref(),
                named.name.as_ref(),
                Type::Array(Arc::new(named.column.ty.clone())),
            );
            variables.push(r::GraphMakeArrayVariable {
                element: named.column.clone(),
                array: array.clone(),
            });
            group_names.push(NamedColumn::explicit(named.name.clone(), array));
        }
        (group_names, variables)
    }

    pub(super) fn graph_path_endpoint(&mut self, name: &str, ty: Type) -> r::ResolvedColumn {
        let column = self.new_column("$path_scan", name, ty);
        self.recorded_column_access.insert(column.id);
        column
    }
}
