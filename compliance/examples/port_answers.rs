#![forbid(unsafe_code)]

use bigquerysql::catalog::{
    GraphNodeTable, InstalledGraphElementLabel, InstalledGraphElementTable,
    InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, SimplePropertyGraph,
};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};
use bigquerysql_compliance::corpus::format::{escape_one_line, unescape_one_line};
use std::sync::Arc;

/// `sq_scratch.g2`, the fixture graph whose one node table `g_person(id INT64, name STRING)`
/// is keyed by `id` and labeled `Person`, so a sweep can ask about GQL.
fn person_graph() -> SimplePropertyGraph {
    let path = ["sq_scratch", "g2"];
    let properties: Vec<_> = [("id", Type::Int64), ("name", Type::String)]
        .into_iter()
        .map(|(name, ty)| Arc::new(InstalledGraphPropertyDeclaration::new(name, ty)))
        .collect();
    let label = Arc::new(InstalledGraphElementLabel::new(
        "Person",
        properties.clone(),
    ));
    let input = Arc::new(SimpleTable::new(
        "g_person",
        properties
            .iter()
            .map(|property| Column::new(property.name(), property.ty().clone()))
            .collect(),
    ));
    let definitions = properties
        .iter()
        .enumerate()
        .map(|(index, property)| {
            InstalledGraphPropertyDefinition::from_input_column(Arc::clone(property), index)
        })
        .collect();
    let node = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        "g_person",
        path,
        input,
        vec![0],
        vec![Arc::clone(&label)],
        definitions,
    )));
    SimplePropertyGraph::with_schema(path, properties, vec![label], vec![node], Vec::new())
}

fn catalog() -> SimpleCatalog {
    let arr = |t: Type| Type::Array(Arc::new(t));
    SimpleCatalog::new()
        .with_property_graph(person_graph())
        .with_table(SimpleTable::new(
            "sweep",
            vec![
                Column::new("c_bool", Type::Bool),
                Column::new("c_int64", Type::Int64),
                Column::new("c_float64", Type::Float64),
                Column::new("c_numeric", Type::Numeric),
                Column::new("c_bignumeric", Type::BigNumeric),
                Column::new("c_string", Type::String),
                Column::new("c_bytes", Type::Bytes),
                Column::new("c_date", Type::Date),
                Column::new("c_datetime", Type::Datetime),
                Column::new("c_time", Type::Time),
                Column::new("c_timestamp", Type::Timestamp),
                Column::new("c_interval", Type::Interval),
                Column::new("c_json", Type::Json),
                Column::new("c_arr_int64", arr(Type::Int64)),
                Column::new("c_arr_string", arr(Type::String)),
                Column::new("c_arr_float64", arr(Type::Float64)),
                Column::new(
                    "c_struct",
                    Type::Struct(Arc::new(vec![bigquerysql::types::StructField {
                        name: Some("x".into()),
                        ty: Type::Int64,
                    }])),
                ),
            ],
        ))
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: port_answers <cases>");
    let text = std::fs::read_to_string(&path).expect("read cases");
    let catalog = catalog();

    let mut out = String::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let sql = unescape_one_line(line);
        let (verdict, message) = match analyze(&sql, &catalog) {
            Ok(_) => ("ACCEPTS", String::new()),
            Err(e) => {
                let kind = match e.kind() {
                    bigquerysql::ErrorKind::Lex => "LEX",
                    bigquerysql::ErrorKind::Parse => "PARSE",
                    bigquerysql::ErrorKind::Analysis => "ANALYSIS",
                    bigquerysql::ErrorKind::Unsupported => "UNSUPPORTED",
                };
                (kind, e.bigquery_string())
            }
        };
        out.push_str(&escape_one_line(&sql));
        out.push('\t');
        out.push_str(verdict);
        out.push('\t');
        out.push_str(&escape_one_line(&message));
        out.push('\n');
    }
    print!("{out}");
}
