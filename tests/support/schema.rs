//! Tables whose columns are written as in `CREATE TABLE`.

use bigquerysql::types::{Collation, StructField};
use bigquerysql::{Column, SimpleTable, Type, analyze_type, parse_type};

/// The table `name` with the columns of `schema`, as in `x INT64, label STRING`.
#[track_caller]
pub(crate) fn table(name: &str, schema: &str) -> SimpleTable {
    SimpleTable::new(name, columns(schema))
}

#[track_caller]
pub(crate) fn columns(schema: &str) -> Vec<Column> {
    let sql = format!("STRUCT<{schema}>");
    let row = parse_type(&sql).and_then(|ty| analyze_type(&ty, &sql));
    let row = row.unwrap_or_else(|error| panic!("`{sql}`: {error}"));
    let Type::Struct(fields) = row.ty else {
        panic!("`{sql}` is a struct");
    };
    let collations = match row.collation {
        Collation::Children(collations) => collations.to_vec(),
        _ => vec![Collation::Unspecified; fields.len()],
    };
    let mut parameters = row.type_parameters.children;
    parameters.resize_with(fields.len(), Default::default);
    let column = |((field, collation), parameters): ((&StructField, _), _)| {
        Column::new(field.name.as_deref().expect("a name"), field.ty.clone())
            .with_collation(collation)
            .with_type_parameter_tree(parameters)
    };
    let modifiers = fields.iter().zip(collations).zip(parameters);
    modifiers.map(column).collect()
}
