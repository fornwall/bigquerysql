//! GoogleSQL's sample catalog, read from `sample_catalog.txt`.

use crate::corpus::format::Expected;
use crate::harness::outcome::Reason;
use bigquerysql::ast::{self, TypeKind};
use bigquerysql::catalog::{
    CatalogFunctionOptions, GraphEdgeTable, GraphElementLabel, GraphElementTable,
    GraphNodeTableReference, GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyValue,
    PropertyGraph, SimpleTableValuedFunction, Table, TableKind, TableValuedFunctionArgument,
    TableValuedFunctionOutput, TableValuedFunctionResult, TableValuedFunctionSignature,
    UserDefinedFunction, WindowOrdering, WindowSupport,
};
use bigquerysql::resolved::{FunctionKind, FunctionSignature, FunctionSignatureArgument, Value};
use bigquerysql::types::{AnalyzedType, Collation, MeasureType, StructField, TypeParameterTree};
use bigquerysql::{Catalog, Column, Error, SimpleCatalog, SimpleTable, Type};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

/// The object of one line, `<kind> <name>(<rest>`.
struct Entry {
    line: &'static str,
    kind: &'static str,
    name: &'static str,
    rest: &'static str,
}

static ENTRIES: LazyLock<Vec<Entry>> =
    LazyLock::new(|| entries(include_str!("sample_catalog.txt")));

/// The objects that `text` describes in the format of sample_catalog.txt.
fn entries(text: &str) -> Vec<Entry> {
    let text = text.replace("\n    ", " ").leak();
    let lines = text
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    lines
        .map(|line| {
            let (head, rest) = line.split_once('(').expect(line);
            let (kind, name) = head
                .split_once(" `")
                .or_else(|| head.rsplit_once(' '))
                .expect(line);
            Entry {
                line,
                kind,
                name: name.trim_end_matches('`'),
                rest,
            }
        })
        .collect()
}

/// An object of GoogleSQL's sample catalog that [`sample_catalog`] lacks.
#[derive(Debug)]
pub struct MissingObject {
    pub kind: &'static str,
    pub name: &'static str,
    /// Why BigQuery cannot have the object, if so.
    pub reason: Option<Reason>,
}

pub static MISSING: LazyLock<Vec<MissingObject>> = LazyLock::new(|| {
    let missing = |entry: &'static Entry| {
        let kind = entry.kind.strip_prefix("missing ")?;
        let (why, names) = entry.rest.split_once("): ").expect(entry.line);
        let reason = match why {
            "BigQuery lacks the type" => Some(Reason::CatalogObjectTypeBigQueryLacks),
            "BigQuery lacks the feature" => Some(Reason::CatalogObjectCapabilityBigQueryLacks),
            "to do" => None,
            _ => panic!("{}", entry.line),
        };
        Some(
            names
                .split_whitespace()
                .map(move |name| MissingObject { kind, name, reason }),
        )
    };
    ENTRIES.iter().filter_map(missing).flatten().collect()
});

pub fn missing_object(kind: &str, name: &str) -> Option<&'static MissingObject> {
    let mut missing = MISSING.iter();
    missing.find(|object| object.kind == kind && object.name.eq_ignore_ascii_case(name))
}

pub fn sample_catalog() -> SimpleCatalog {
    let mut catalog = catalog(&ENTRIES);
    // GoogleSQL's `recursive_catalog` contains itself.
    let mut nested = vec!["nested_catalog", "NestedKeyValue"];
    for _ in 0..4 {
        catalog = catalog.with_table_alias(&nested, "KeyValue");
        nested.insert(0, "recursive_catalog");
    }
    catalog
}

/// The catalog that `text` describes in the format of sample_catalog.txt.
pub fn read_catalog(text: &str) -> SimpleCatalog {
    catalog(&entries(text))
}

fn catalog(entries: &[Entry]) -> SimpleCatalog {
    let mut catalog = SimpleCatalog::new();
    let belongs_together = |_: &Entry, next: &Entry| ["label", "node", "edge"].contains(&next.kind);
    for entries in entries.chunk_by(belongs_together) {
        let Entry { kind, name, .. } = entries[0];
        catalog = match kind {
            "model" => catalog.with_model(name),
            "connection" => catalog.with_connection(name),
            "table" | "value table" | "view" => catalog.with_table(table(&entries[0])),
            "table-valued function" => {
                catalog.with_table_valued_function(table_valued_function(&entries[0]))
            }
            "graph" => {
                let graph = property_graph(&catalog, entries);
                catalog.with_property_graph(graph)
            }
            "parameter" => catalog,
            kind if kind.starts_with("missing ") => catalog,
            _ => catalog.with_function(SampleFunction::new(&entries[0])),
        };
    }
    catalog
}

impl Entry {
    /// What the first parentheses contain, for the kinds that have none inside them.
    fn list(&self) -> &'static str {
        self.rest.split_once(')').expect(self.line).0
    }

    /// The name and the list of ` <word> <name>(<list>)`, or of ` <word>(<list>)`.
    fn clause(&self, word: &str) -> Option<(&'static str, &'static str)> {
        let mut words = self.rest.match_indices(word);
        let rest = words.find_map(|(at, _)| {
            let rest = &self.rest[at + word.len()..];
            (self.rest[..at].ends_with(' ') && rest.starts_with([' ', '('])).then_some(rest)
        })?;
        let (name, list) = rest.split_once('(')?;
        Some((name.trim(), list.split_once(')')?.0))
    }
}

/// The parts of `list` between the commas that no bracket encloses.
fn split_list(list: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    list.split(move |c| {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            _ => {}
        }
        c == ',' && depth == 0
    })
    .map(str::trim)
    .filter(|part| !part.is_empty())
}

/// Analyzes a type that can have GoogleSQL's names of the types BigQuery lacks.
fn analyze_type(sql: &str) -> Result<AnalyzedType, Error> {
    resolve_type(&bigquerysql::parse_type(sql)?, sql)
}

/// Builds the types with one of these names, and leaves all others to the library.
fn resolve_type(ty: &ast::Type, sql: &str) -> Result<AnalyzedType, Error> {
    let error = match bigquerysql::analyze_type(ty, sql) {
        Ok(analyzed) => return Ok(analyzed),
        Err(error) => error,
    };
    let measure = |result| Type::Measure(Arc::new(MeasureType::new(result)));
    let (ty, collations) = match &ty.kind {
        TypeKind::Simple(path) => {
            let ty = match path.to_string().to_ascii_uppercase().as_str() {
                "INT32" | "UINT32" | "UINT64" => Type::Int64,
                "FLOAT" | "DOUBLE" => Type::Float64,
                "MEASURE_INT64" => measure(Type::Int64),
                "MEASURE_DOUBLE" => measure(Type::Float64),
                _ => return Err(error),
            };
            (ty, Vec::new())
        }
        TypeKind::Array(element) => {
            let element = resolve_type(element, sql)?;
            (Type::Array(Arc::new(element.ty)), vec![element.collation])
        }
        TypeKind::Struct(fields) => {
            let mut collations = Vec::new();
            let mut resolve_field = |field: &ast::StructField| {
                let resolved = resolve_type(&field.ty, sql)?;
                collations.push(resolved.collation);
                let name = field.name.as_ref().map(|name| name.name.clone());
                Ok(StructField {
                    name,
                    ty: resolved.ty,
                })
            };
            let fields = fields.iter().map(&mut resolve_field);
            let fields: Vec<_> = fields.collect::<Result<_, Error>>()?;
            (Type::Struct(fields.into()), collations)
        }
        _ => return Err(error),
    };
    let has_collation = collations.iter().any(Collation::is_specified);
    Ok(AnalyzedType {
        ty,
        type_parameters: TypeParameterTree::default(),
        collation: if has_collation {
            Collation::Children(collations.into())
        } else {
            Collation::Unspecified
        },
    })
}

/// GoogleSQL's `answer` with the types that `resolve_type` gives in place of the 32-bit and the
/// unsigned ones. An error that quotes the statement stays as it is.
pub fn with_bigquery_types(answer: &Expected) -> Expected {
    match answer {
        Expected::Tree(tree) => Expected::Tree(with_bigquery_type_names(tree)),
        Expected::Error(error)
            if error.starts_with("ERROR: Type not found: ")
                || error.starts_with("ERROR: Syntax error: ") =>
        {
            answer.clone()
        }
        Expected::Error(error) => Expected::Error(with_bigquery_type_names(error)),
    }
}

/// GoogleSQL's `answer` with the functions of its sample catalog, which its errors write in upper
/// case after their group, named as they are declared, which is how BigQuery names a function.
pub fn with_declared_names(answer: Expected) -> Expected {
    static NAMES: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
        let functions = ENTRIES
            .iter()
            .filter(|entry| entry.kind.ends_with("function"));
        let parts = functions.flat_map(|entry| entry.name.split('.'));
        parts
            .map(|name| (name.to_ascii_uppercase(), name))
            .collect()
    });
    match answer {
        Expected::Tree(_) => answer,
        Expected::Error(error) => {
            let error = error.replace("SAMPLE_FUNCTIONS:", "");
            // BigQuery writes this group only in the errors about a misplaced named argument.
            let error = if error.contains(" to function ") {
                error
            } else {
                error.replace("function Lazy_resolution_function:", "function ")
            };
            Expected::Error(map_words(&error, |word| NAMES.get(word).copied()))
        }
    }
}

pub fn with_bigquery_type_names(text: &str) -> String {
    map_words(text, |word| match word {
        "INT32" | "UINT32" | "UINT64" => Some("INT64"),
        "FLOAT32" => Some("FLOAT64"),
        "FLOAT" => Some("DOUBLE"),
        _ => None,
    })
}

/// `text` with each word that `map` gives another for replaced.
fn map_words(text: &str, map: impl Fn(&str) -> Option<&'static str>) -> String {
    let is_separator = |c: char| !c.is_ascii_alphanumeric() && c != '_';
    let words = text.split_inclusive(is_separator).map(|word| {
        let name = word.trim_end_matches(is_separator);
        map(name).map_or_else(|| word.to_owned(), |other| word.replace(name, other))
    });
    words.collect()
}

/// The query parameters that the analyzer tests declare.
pub fn parameters() -> impl Iterator<Item = (&'static str, Type)> {
    let parameters = ENTRIES.iter().filter(|entry| entry.kind == "parameter");
    parameters.map(|entry| {
        let ty = entry.rest.strip_suffix(')').expect(entry.line);
        (entry.name, analyze_type(ty).expect(ty).ty)
    })
}

/// The types of a `[positional_parameter_types=...]` option, which GoogleSQL's test driver splits
/// at every comma. `None` if one is not a type then, or has type parameters or a collation.
pub fn positional_parameter_types(option: &str) -> Option<Vec<Type>> {
    let types = option.split(',').map(str::trim);
    types
        .filter(|sql| !sql.is_empty())
        .map(|sql| {
            let analyzed = analyze_type(sql).ok()?;
            let has_modifiers = analyzed.type_parameters != TypeParameterTree::default()
                || analyzed.collation.is_specified();
            (!has_modifiers).then_some(analyzed.ty)
        })
        .collect()
}

/// The columns of `list`, whose pseudo columns follow a semicolon.
fn columns(list: &str) -> Vec<Column> {
    let (list, pseudo) = list.split_once(';').unwrap_or((list, ""));
    let named = |field: &str| {
        let sql = format!("STRUCT<{field}>");
        let analyzed = analyze_type(&sql).expect(&sql);
        let (Type::Struct(fields), collation) = (analyzed.ty, analyzed.collation) else {
            unreachable!("a STRUCT");
        };
        let name = fields[0].name.clone().unwrap_or_default();
        let collation = match collation {
            Collation::Children(collations) => collations[0].clone(),
            collation => collation,
        };
        (name, fields[0].ty.clone(), collation)
    };
    let column = |(name, ty, collation): (String, Type, Collation)| {
        let is_writable = !matches!(ty, Type::Measure(_)) && !name.starts_with("readonly");
        let has_writable_default = name == "readonly_settable_to_default";
        Column::new(name, ty)
            .with_collation(collation)
            .with_writable(is_writable)
            .with_update_unwritable_to_default(has_writable_default)
    };
    let pseudo_column = |(name, ty, _)| Column::pseudo(name, ty);
    split_list(list)
        .map(named)
        .map(column)
        .chain(split_list(pseudo).map(named).map(pseudo_column))
        .collect()
}

/// The indexes of the columns in `list`.
fn column_indexes<'a>(table: &dyn Table, list: impl Iterator<Item = &'a str>) -> Vec<usize> {
    let index = |name| {
        let mut columns = table.columns().iter();
        columns
            .position(|column| column.name() == name)
            .unwrap_or_else(|| panic!("{} has no column {name}", table.name()))
    };
    list.map(index).collect()
}

fn table(entry: &Entry) -> SimpleTable {
    let mut table = SimpleTable::new(entry.name, columns(entry.list()));
    table = match entry.kind {
        "view" => table.with_kind(TableKind::View),
        "value table" => table.value_table(),
        _ => table,
    };
    if let Some((_, key)) = entry.clause("key") {
        let key = column_indexes(&table, split_list(key));
        table = table.with_primary_key(key);
    }
    match entry.clause("uid") {
        Some((_, column)) => table.with_anonymization_user_id_column([column]),
        None => table,
    }
}

/// The columns of `TABLE<...>`.
fn schema(text: &str) -> Vec<Column> {
    let list = text
        .strip_prefix("TABLE<")
        .and_then(|text| text.strip_suffix('>'));
    columns(list.expect(text))
}

fn table_valued_function(entry: &Entry) -> SimpleTableValuedFunction {
    let mut output = TableValuedFunctionOutput::ForwardInput;
    let (arguments, result) = entry.rest.split_once(") -> ").unwrap_or_else(|| {
        let arguments = entry.rest.strip_suffix(')').expect(entry.line);
        (arguments, "TABLE<column_bool BOOL, column_bytes BYTES>")
    });
    let result = match result.strip_prefix("INPUT") {
        Some(appended) => {
            if let Some(appended) = appended.strip_prefix(" AND ") {
                let appended = schema(appended);
                output = TableValuedFunctionOutput::ForwardInputWithAppendedColumns(appended);
            }
            TableValuedFunctionResult::AnyRelation
        }
        None => {
            let (declared, returned) = result.split_once(" returning ").unwrap_or((result, result));
            output = TableValuedFunctionOutput::Fixed(schema(returned));
            TableValuedFunctionResult::RelationWithSchema(schema(declared))
        }
    };
    let signature = TableValuedFunctionSignature {
        arguments: split_list(arguments)
            .map(table_valued_function_argument)
            .collect(),
        result,
    };
    SimpleTableValuedFunction::new(entry.name.split('.'), signature, output)
}

fn table_valued_function_argument(text: &str) -> TableValuedFunctionArgument {
    use TableValuedFunctionArgument as Argument;
    let mut text = text;
    let mut has_modifier = |modifier| {
        let rest = text.strip_prefix(modifier);
        text = rest.unwrap_or(text);
        rest.is_some()
    };
    let [optional, named_only, positional_only] =
        ["optional ", "named ", "positional "].map(&mut has_modifier);
    let without_default = text.strip_suffix(" DEFAULT 'default'");
    let text = without_default.unwrap_or(text);

    let kinds = ["ANY ", "TABLE<", "DESCRIPTOR"];
    let mut name = "";
    let mut argument = match kinds.iter().find_map(|kind| text.find(kind)) {
        None => {
            let scalar = &columns(text)[0];
            let argument = Argument::positional(scalar.ty().clone());
            match scalar.name() {
                "" => argument,
                name => argument.with_name(name),
            }
        }
        Some(at) => {
            let kind;
            (name, kind) = text.split_at(at);
            match kind {
                "ANY TYPE" => Argument::any_scalar(),
                "ANY TABLE" => Argument::any_relation(),
                "ANY MODEL" => Argument::any_model(),
                "ANY CONNECTION" => Argument::any_connection(),
                "DESCRIPTOR" => Argument::any_descriptor(),
                "DESCRIPTOR(0)" => Argument::descriptor_resolving_names_from(0),
                "DESCRIPTOR(1)" => Argument::descriptor_resolving_names_from(1),
                _ => match kind.strip_suffix(", ...>") {
                    Some(open) => Argument::relation_with_schema(schema(&format!("{open}>")), true),
                    None => Argument::relation_with_schema(schema(kind), false),
                },
            }
        }
    };
    if !name.is_empty() {
        argument = argument.with_name(name.trim_end());
    }
    Argument {
        optional,
        named_only,
        positional_only,
        default_value: without_default.map(|_| Value::String("default".into())),
        ..argument
    }
}

#[derive(Debug)]
pub struct SampleFunction {
    name_path: Vec<String>,
    /// The words before the name, such as `sql aggregate function`.
    description: &'static str,
    signature: FunctionSignature,
}

impl SampleFunction {
    fn new(entry: &Entry) -> SampleFunction {
        let argument = |text: &str| {
            let column = &columns(text)[0];
            FunctionSignatureArgument {
                name: column.name().to_owned(),
                ty: Some(column.ty().clone()),
                is_not_aggregate: false,
            }
        };
        let (arguments, result) = entry.rest.split_once(") -> ").expect(entry.line);
        SampleFunction {
            name_path: vec![entry.name.to_owned()],
            description: entry.kind,
            signature: FunctionSignature {
                arguments: split_list(arguments).map(argument).collect(),
                result: Some(analyze_type(result).expect(result).ty),
            },
        }
    }

    pub fn group(&self) -> &'static str {
        if self.description.starts_with("sql ") {
            "Lazy_resolution_function"
        } else {
            "sample_functions"
        }
    }
}

impl UserDefinedFunction for SampleFunction {
    fn group(&self) -> Option<&str> {
        Some(self.group())
    }

    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        use WindowOrdering::{Optional, Required, Unsupported};
        let (ordering, framing, null_handling) = match self.name_path[0].as_str() {
            "afn_order" => (Required, false, false),
            "afn_no_order_no_frame" => (Unsupported, false, false),
            "afn_agg" => (Optional, true, false),
            "afn_null_handling" => (Optional, false, true),
            _ => return None,
        };
        Some(CatalogFunctionOptions {
            window: Some(WindowSupport {
                ordering,
                framing,
                null_handling,
            }),
            order_by_and_limit: null_handling,
        })
    }

    fn is_sql_function(&self) -> bool {
        self.description == "sql aggregate function"
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> FunctionKind {
        match self.description {
            "analytic function" => FunctionKind::Analytic,
            "aggregate function" | "sql aggregate function" => FunctionKind::Aggregate,
            _ => FunctionKind::Scalar,
        }
    }

    fn signature(&self) -> &FunctionSignature {
        &self.signature
    }

    fn is_volatile(&self) -> bool {
        self.description == "volatile function"
    }
}

/// The property graph of a `graph` line and the `label`, `node` and `edge` lines after it.
fn property_graph(catalog: &SimpleCatalog, entries: &[Entry]) -> PropertyGraph {
    fn named<T>(objects: &[Arc<T>], name: &str, name_of: fn(&T) -> &str) -> Arc<T> {
        let mut objects = objects.iter();
        let object = objects.find(|object| name_of(object) == name);
        Arc::clone(object.unwrap_or_else(|| panic!("no {name}")))
    }
    let mut graph = PropertyGraph::new(entries[0].name.split('.'));
    let properties: Vec<_> = columns(entries[0].list())
        .iter()
        .map(|column| {
            Arc::new(GraphPropertyDeclaration {
                name: column.name().to_owned(),
                ty: column.ty().clone(),
                is_measure: false,
            })
        })
        .collect();
    let property = |name: &str| named(&properties, name, |property| &property.name);
    for entry in &entries[1..] {
        if entry.kind == "label" {
            graph.labels.push(Arc::new(GraphElementLabel {
                name: entry.name.to_owned(),
                property_declarations: split_list(entry.list()).map(property).collect(),
            }));
            continue;
        }
        let list = |word| split_list(entry.clause(word).map_or("", |(_, list)| list));
        let table = entry.clause("of").map_or(entry.name, |(table, _)| table);
        let table = catalog.find_table(&[table]).expect(entry.line);
        let definition = |text: &str| {
            let (name, column) = text.split_once(" = ").unwrap_or((text, text));
            let column = column_indexes(&*table, std::iter::once(column))[0];
            GraphPropertyDefinition {
                declaration: property(name),
                value: GraphPropertyValue::InputColumn(column),
            }
        };
        let element = GraphElementTable {
            name: entry.name.to_owned(),
            property_graph_name_path: graph.name_path.clone(),
            input_table: Arc::clone(&table),
            key_columns: column_indexes(&*table, split_list(entry.list())),
            labels: list("labels")
                .map(|name| named(&graph.labels, name, |label| &label.name))
                .collect(),
            property_definitions: list("has").map(definition).collect(),
        };
        if entry.kind == "node" {
            graph.node_tables.push(Arc::new(element));
            continue;
        }
        let endpoint = |word| {
            let (name, list) = entry.clause(word).expect(entry.line);
            let mut nodes = graph.node_tables.iter();
            let node = nodes.find(|node| [&node.name, node.input_table.name()].contains(&name));
            let node = node.expect(entry.line);
            let columns = |side: fn((&'static str, &'static str)) -> &'static str, table| {
                let columns = split_list(list).filter_map(|pair| pair.split_once(" = "));
                column_indexes(table, columns.map(side))
            };
            GraphNodeTableReference {
                node_table: Arc::clone(node),
                edge_columns: columns(|(edge, _)| edge, &*table),
                node_columns: columns(|(_, node)| node, &*node.input_table),
            }
        };
        graph.edge_tables.push(Arc::new(GraphEdgeTable {
            source: endpoint("from"),
            destination: endpoint("to"),
            element,
        }));
    }
    graph.property_declarations = properties;
    graph
}

#[test]
fn no_missing_object_is_in_the_catalog_or_built_in() {
    let catalog = sample_catalog();
    for MissingObject { kind, name, .. } in &*MISSING {
        let path: Vec<&str> = name.split('.').collect();
        let is_found = match *kind {
            "table" => catalog.find_table(&path).is_ok(),
            "property graph" => catalog.find_property_graph(&path).is_ok(),
            "table-valued function" => catalog.find_table_valued_function(&path).is_ok(),
            "function" => {
                let call = bigquerysql::analyze(&format!("SELECT {name}()"), &catalog);
                !call.is_err_and(|error| error.message().starts_with("Function not found: "))
            }
            "type" => {
                bigquerysql::analyze_type(&bigquerysql::parse_type(name).unwrap(), name).is_ok()
            }
            "name" => catalog.find_constant(name).is_ok(),
            _ => panic!("{kind} {name}"),
        };
        assert!(!is_found, "{kind} {name}");
    }
}
