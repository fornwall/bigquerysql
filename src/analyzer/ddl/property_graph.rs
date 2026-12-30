use super::{create_mode_of, identifier_vector, is_temp};
use crate::analyzer::{Analyzer, ExprContext, Scope};
use crate::ascii::AsciiCase as _;
use crate::ascii::{NameSet, same_names};
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::resolved::visit::Visitable;
use crate::types::{Collation, GraphElementKind, MeasureType, Type};

/// The measures of an element table while they resolve.
pub(crate) struct GraphMeasureContext {
    /// The properties that a measure can read by now.
    pub(crate) properties: Vec<MeasureInput>,
    /// The name, if any, for which the measure being resolved failed.
    pub(crate) unrecognized: Option<String>,
    /// The number of aggregate calls resolved so far, which stay where they are written.
    pub(crate) aggregates: usize,
}

pub(crate) struct MeasureInput {
    pub(crate) name: String,
    pub(crate) ty: Type,
    /// Whether the property is the column of the same name.
    pub(crate) same_name_column: bool,
}

/// How many measures one measure can read that are written after it, and how long a chain of
/// them can be.
const MAX_MEASURE_DEPENDENCIES: usize = 20;
const MAX_MEASURE_CHAIN: usize = 10;

const PROPERTIES_CLAUSE: &str = "PROPERTIES clause";

impl GraphElementKind {
    fn name(self) -> &'static str {
        match self {
            GraphElementKind::Node => "node",
            GraphElementKind::Edge => "edge",
        }
    }
}

struct PropertyDeclaration {
    resolved: r::GraphPropertyDeclaration,
    collation: Collation,
    span: Span,
    is_measure: bool,
}

/// The labels and property declarations of a graph's element tables, repeats included.
#[derive(Default)]
struct GraphDeclarations {
    labels: Vec<(r::GraphElementLabel, Span)>,
    properties: Vec<PropertyDeclaration>,
}

impl Analyzer<'_> {
    pub(crate) fn resolve_create_property_graph(
        &mut self,
        stmt: &ast::CreatePropertyGraphStatement,
    ) -> Result<r::Statement> {
        let create_mode = create_mode_of!(stmt, "CREATE PROPERTY GRAPH")?;
        let is_temp = is_temp(stmt.span, stmt.scope, "CREATE PROPERTY GRAPH")?;

        let [node_tables, edge_tables] = [&stmt.node_tables, &stmt.edge_tables]
            .map(|tables| tables.as_ref().map_or(&[][..], |list| list));
        for table in node_tables.iter().chain(edge_tables) {
            self.find_table(&table.name)?;
        }
        let option_list =
            self.resolve_options_list(stmt.options.as_ref(), OptionTarget::PropertyGraph)?;
        let connection = self.resolve_with_connection_clause(stmt.with_connection.as_ref())?;

        let mut declarations = GraphDeclarations::default();
        let mut node_table_list = Vec::with_capacity(node_tables.len());
        for table in node_tables {
            node_table_list.push(self.resolve_graph_element_table(
                table,
                GraphElementKind::Node,
                &node_table_list,
                &mut declarations,
            )?);
        }
        let mut edge_table_list = Vec::with_capacity(edge_tables.len());
        for table in edge_tables {
            edge_table_list.push(self.resolve_graph_element_table(
                table,
                GraphElementKind::Edge,
                &node_table_list,
                &mut declarations,
            )?);
        }

        let mut aliases = NameSet::default();
        for (kind, tables, resolved) in [
            (GraphElementKind::Node, node_tables, &node_table_list),
            (GraphElementKind::Edge, edge_tables, &edge_table_list),
        ] {
            for (table, resolved) in tables.iter().zip(resolved) {
                if !aliases.insert(&resolved.alias) {
                    reject!(
                        table.span,
                        "The {} table '{}' is defined more than once; use a unique name",
                        kind.name(),
                        resolved.alias
                    );
                }
            }
        }

        let property_declaration_list = unique_property_declarations(declarations.properties)?;
        let label_list = unique_labels(declarations.labels)?;
        let name_path = identifier_vector(&stmt.name);
        if create_mode == r::CreateMode::CreateDefault
            && node_tables
                .iter()
                .chain(edge_tables)
                .any(|table| identifier_vector(&table.name) == name_path)
        {
            reject!(
                stmt.name.span,
                "The property graph's name is used by a table under the same name. Please use a \
                 different name"
            );
        }

        Ok(r::Statement::CreatePropertyGraph(
            r::CreatePropertyGraphStmt {
                name_path,
                is_temp,
                create_mode,
                node_table_list,
                edge_table_list,
                label_list,
                property_declaration_list,
                option_list,
                connection,
            },
        ))
    }

    fn resolve_graph_element_table(
        &mut self,
        ast_table: &ast::GraphElementTable,
        kind: GraphElementKind,
        node_tables: &[r::GraphElementTable],
        declarations: &mut GraphDeclarations,
    ) -> Result<r::GraphElementTable> {
        if let Some(label) = &ast_table.dynamic_label {
            reject!(label.span, "Dynamic label is not supported");
        }
        if let Some(properties) = &ast_table.dynamic_properties {
            reject!(properties.span, "Dynamic properties are not supported");
        }

        let (input_scan, names) = self.scan_table(&ast_table.name, None)?;
        let alias = match &ast_table.alias {
            Some(alias) => &alias.name,
            None => (ast_table.name.names.last())
                .expect("a path expression names at least one identifier"),
        };
        let alias = alias.name.to_string();

        let key_list = match (&ast_table.key, &input_scan.table.primary_key[..]) {
            (Some(key), _) => {
                let columns = named_columns(key, &input_scan)?;
                reject_repeated_column(key)?;
                columns
            }
            (None, offsets @ [_, ..]) => offsets
                .iter()
                .map(|offset| input_scan.column_list[*offset].clone())
                .collect(),
            (None, []) => {
                reject!(
                    ast_table.span,
                    "The {} table '{}' does not have primary key defined; graph element table \
                     keys must be explicitly defined",
                    kind.name(),
                    input_scan.path
                );
            }
        };

        let scope = self.scope_of(names.columns);
        let earlier_labels = declarations.labels.len();
        let (label_name_list, property_definition_list) = self.resolve_labels_and_properties(
            ast_table,
            &alias,
            &input_scan,
            &scope,
            declarations,
        )?;

        let checks_types = !self.analyze_options.is_stored_definition;
        let node_reference = |reference: &Option<ast::GraphNodeTableReference>| {
            reference
                .as_ref()
                .map(|reference| {
                    resolve_node_table_reference(reference, &input_scan, node_tables, checks_types)
                })
                .transpose()
        };
        let source_node_reference = node_reference(&ast_table.source)?;
        let dest_node_reference = node_reference(&ast_table.destination)?;

        if let Some(edge) = ast_table.inlined_edges.first() {
            reject!(edge.span, "Inlined edge definition is not supported");
        }
        let has_source = ast_table.source.is_some();
        let has_destination = ast_table.destination.is_some();
        let message = match (kind, has_source, has_destination) {
            (GraphElementKind::Node, false, false) | (GraphElementKind::Edge, true, true) => None,
            (GraphElementKind::Node, _, _) => {
                Some("Node table cannot have source or destination references")
            }
            (GraphElementKind::Edge, false, false) => {
                Some("Edge table must have its source node reference defined")
            }
            (GraphElementKind::Edge, _, _) => {
                Some("Edge table must have its destination node reference defined")
            }
        };
        if let Some(message) = message {
            reject!(ast_table.span, "{message}");
        }
        let (earlier, labels) = declarations.labels.split_at(earlier_labels);
        for (label, span) in labels {
            let has_options = |(earlier, _): &(r::GraphElementLabel, Span)| {
                !earlier.option_list.is_empty() && earlier.name.eq_ignore_case(&label.name)
            };
            if earlier.iter().any(has_options) {
                reject!(
                    *span,
                    "The label '{}' is defined with OPTIONS clause in one of the element tables \
                     and cannot be bound to another element table",
                    label.name
                );
            }
        }

        Ok(r::GraphElementTable {
            alias,
            input_scan,
            key_list,
            source_node_reference,
            dest_node_reference,
            label_name_list,
            property_definition_list,
        })
    }

    fn resolve_labels_and_properties(
        &mut self,
        ast_table: &ast::GraphElementTable,
        alias: &str,
        input_scan: &r::TableScan,
        scope: &Scope,
        declarations: &mut GraphDeclarations,
    ) -> Result<(Vec<String>, Vec<r::GraphPropertyDefinition>)> {
        let mut label_names = Vec::with_capacity(ast_table.label_properties.items.len());
        let mut definitions: Vec<r::GraphPropertyDefinition> = Vec::new();
        for item in &ast_table.label_properties.items {
            // Those written after the key of the table are the options of its default label.
            let (name, options) = match (&item.label, &item.options, &ast_table.options) {
                (Some(label), ..) => (label.name.to_string(), None),
                (None, Some(options), Some(_)) => reject!(
                    options.span,
                    "OPTIONS clause for the default label '{alias}' is defined more than once, \
                     consider dropping the OPTIONS clause before DEFAULT LABEL clause"
                ),
                (None, options, of_table) => {
                    (alias.to_string(), options.as_ref().or(of_table.as_ref()))
                }
            };
            let target = OptionTarget::GraphLabel;
            let option_list = self.resolve_options_list(options, target)?;
            let mut property_names: Vec<String> = Vec::new();
            for (definition, span) in
                self.resolve_graph_properties(&item.properties, input_scan, scope)?
            {
                let declaration = r::GraphPropertyDeclaration {
                    name: definition.property_declaration_name.clone(),
                    ty: definition.expr.ty().clone(),
                };
                if property_names
                    .iter()
                    .any(|earlier| earlier.eq_ignore_case(&declaration.name))
                {
                    reject!(
                        item.span,
                        "Duplicate property name '{}' in the same label '{name}'",
                        declaration.name
                    );
                }
                property_names.push(declaration.name.clone());
                declarations.properties.push(PropertyDeclaration {
                    resolved: declaration,
                    collation: definition.expr.value_collation(),
                    span,
                    is_measure: definition.is_measure,
                });
                merge_property_definition(&mut definitions, definition, span)?;
            }
            label_names.push(name.clone());
            declarations.labels.push((
                r::GraphElementLabel {
                    name,
                    property_declaration_name_list: property_names,
                    option_list,
                },
                item.span,
            ));
        }
        let mut seen = NameSet::default();
        if let Some(name) = label_names.iter().find(|name| !seen.insert(name)) {
            reject!(
                ast_table.span,
                "Duplicate label name '{name}' in the same element table '{alias}'"
            );
        }
        Ok((label_names, definitions))
    }

    fn resolve_graph_properties(
        &mut self,
        properties: &ast::GraphProperties,
        input_scan: &r::TableScan,
        scope: &Scope,
    ) -> Result<Vec<(r::GraphPropertyDefinition, Span)>> {
        match &properties.kind {
            ast::GraphPropertiesKind::NoProperties => Ok(Vec::new()),
            ast::GraphPropertiesKind::AllColumns { except } => {
                Ok(resolve_all_columns_properties(except.as_ref(), input_scan)?
                    .into_iter()
                    .map(|definition| (definition, properties.span))
                    .collect())
            }
            ast::GraphPropertiesKind::Derived(list) => {
                for property in list {
                    reject_measure_syntax(property)?;
                }
                let (measures, others): (Vec<_>, Vec<_>) = list
                    .iter()
                    .partition(|property| measured_expr(&property.expr).is_some());
                let mut resolved = others
                    .into_iter()
                    .map(|property| self.resolve_derived_property(property, scope))
                    .collect::<Result<Vec<_>>>()?;
                if measures.is_empty() {
                    return Ok(resolved);
                }
                let mut context = GraphMeasureContext {
                    properties: Vec::with_capacity(list.len()),
                    unrecognized: None,
                    aggregates: 0,
                };
                for (definition, _) in &resolved {
                    let ty = definition.expr.ty().clone();
                    context.add_property(definition, ty, properties.span)?;
                }
                let saved = self.graph_measure.replace(context);
                let measures = self.resolve_graph_measures(&measures, scope);
                self.graph_measure = saved;
                resolved.extend(measures?);
                Ok(resolved)
            }
        }
    }

    /// Resolves measures, each after the ones that it reads.
    fn resolve_graph_measures(
        &mut self,
        measures: &[&ast::GraphDerivedProperty],
        scope: &Scope,
    ) -> Result<Vec<(r::GraphPropertyDefinition, Span)>> {
        let mut names: Vec<String> = Vec::with_capacity(measures.len());
        for property in measures {
            let name = property_name(property)?;
            if names.iter().any(|earlier| earlier.eq_ignore_case(&name)) {
                reject!(property.span, "Duplicate graph property name {name}");
            }
            names.push(name);
        }
        let mut resolved: Vec<Option<(r::GraphPropertyDefinition, Span)>> =
            measures.iter().map(|_| None).collect();
        for first in 0..measures.len() {
            // Each is read by the one before it; with how often it has been tried.
            let mut chain = vec![(first, 0)];
            while let Some((current, attempts)) = chain.last_mut() {
                let (current, property) = (*current, measures[*current]);
                if resolved[current].is_some() {
                    chain.pop();
                    continue;
                }
                *attempts += 1;
                if *attempts > MAX_MEASURE_DEPENDENCIES {
                    reject!(
                        property.span,
                        "Graph measure {} has too many dependencies (limit: \
                         {MAX_MEASURE_DEPENDENCIES})",
                        names[current]
                    );
                }
                self.measure_context().unrecognized = None;
                self.begin_aggregation(scope, None, Vec::new(), None);
                let error = match self.resolve_derived_property(property, scope) {
                    Ok(measure) => {
                        let ty = MeasureType::new(measure.0.expr.ty().clone());
                        let ty = Type::Measure(ty.into());
                        let context = self.measure_context();
                        context.add_property(&measure.0, ty, property.span)?;
                        resolved[current] = Some(measure);
                        continue;
                    }
                    Err(error) => error,
                };
                let unrecognized = self.measure_context().unrecognized.take();
                let Some(next) = unrecognized
                    .and_then(|name| names.iter().position(|other| other.eq_ignore_case(&name)))
                else {
                    return Err(error);
                };
                let span = measures[next].span;
                if chain.iter().any(|(open, _)| *open == next) {
                    let chain: Vec<&str> = chain.iter().map(|(open, _)| &*names[*open]).collect();
                    match chain[..] {
                        [name] => reject!(span, "The column {name} is recursive"),
                        _ => reject!(
                            span,
                            "Recursive dependencies detected when resolving column {}, which \
                             include objects ({})",
                            chain[0],
                            chain.join(", ")
                        ),
                    }
                }
                chain.push((next, 0));
                if chain.len() > MAX_MEASURE_CHAIN {
                    reject!(
                        span,
                        "Graph measure dependency chain is too deep: {} (limit: \
                         {MAX_MEASURE_CHAIN})",
                        chain.len()
                    );
                }
            }
        }
        self.block.aggregation = None;
        Ok(resolved.into_iter().flatten().collect())
    }

    fn measure_context(&mut self) -> &mut GraphMeasureContext {
        self.graph_measure.as_mut().expect("measure context")
    }

    fn resolve_derived_property(
        &mut self,
        property: &ast::GraphDerivedProperty,
        scope: &Scope,
    ) -> Result<(r::GraphPropertyDefinition, Span)> {
        let name = property_name(property)?;
        let measured = measured_expr(&property.expr);
        let is_measure = measured.is_some();
        let input = measured.unwrap_or(&property.expr);
        let expr = self.resolve_expr_in(
            ExprContext {
                allows_aggregation: is_measure,
                is_graph_measure: is_measure,
                ..ExprContext::from(PROPERTIES_CLAUSE)
            },
            input,
            scope,
        )?;
        validate_property_value_expr(&expr, input.span())?;
        let target = OptionTarget::GraphProperty;
        let option_list = self.resolve_options_list(property.options.as_ref(), target)?;
        let sql = input.span().text(self.src).to_string();
        if is_measure {
            validate_measure(&name, &expr, &sql, property.span)?;
        }
        let definition = r::GraphPropertyDefinition {
            is_measure,
            sql,
            expr,
            property_declaration_name: name,
            option_list,
        };
        Ok((definition, property.expr.span()))
    }
}

impl GraphMeasureContext {
    fn add_property(
        &mut self,
        definition: &r::GraphPropertyDefinition,
        ty: Type,
        span: Span,
    ) -> Result<()> {
        let name = &definition.property_declaration_name;
        if (self.properties.iter()).any(|earlier| earlier.name.eq_ignore_case(name)) {
            reject!(span, "Duplicate graph property name {name}");
        }
        self.properties.push(MeasureInput {
            name: name.clone(),
            ty,
            same_name_column: matches!(&definition.expr, r::Expr::ColumnRef { column, .. }
                if column.name.eq_ignore_case(name)),
        });
        Ok(())
    }
}

fn resolve_all_columns_properties(
    except: Option<&ast::ColumnList>,
    input_scan: &r::TableScan,
) -> Result<Vec<r::GraphPropertyDefinition>> {
    let mut excluded = NameSet::default();
    for ast::Identifier { name, span, .. } in except.into_iter().flat_map(|except| except.iter()) {
        if find_column(input_scan, name).is_none() {
            return Err(Error::name_not_found(
                *span,
                format!("Column '{name}' in the EXCEPT list is not found in the input table"),
            ));
        }
        if !excluded.insert(name) {
            reject!(
                *span,
                "Duplicate column '{name}' is used in the property definition EXCEPT list."
            );
        }
    }
    Ok(input_scan
        .column_list
        .iter()
        .filter(|column| !excluded.contains(&column.name))
        .map(|column| r::GraphPropertyDefinition {
            is_measure: false,
            expr: r::Expr::local_column_ref(column.clone()),
            sql: crate::lexer::keyword::to_identifier_literal(&column.name),
            property_declaration_name: column.name.to_string(),
            option_list: Vec::new(),
        })
        .collect())
}

fn resolve_node_table_reference(
    reference: &ast::GraphNodeTableReference,
    input_scan: &r::TableScan,
    node_tables: &[r::GraphElementTable],
    checks_types: bool,
) -> Result<r::GraphNodeTableReference> {
    let node_table = node_tables
        .iter()
        .find(|table| table.alias.eq_ignore_case(&reference.table.name))
        .ok_or_else(|| {
            Error::name_not_found(
                reference.table.span,
                format!(
                    "The referenced node table '{}' is not defined in the property graph",
                    reference.table.name
                ),
            )
        })?;
    let node_columns = match &reference.node_columns {
        Some(columns) => named_columns(columns, &node_table.input_scan)?,
        None => node_table.key_list.clone(),
    };
    let edge_columns = named_columns(&reference.edge_columns, input_scan)?;
    // BigQuery finds the columns of both lists before it looks for a repeated one.
    for columns in reference
        .node_columns
        .iter()
        .chain([&reference.edge_columns])
    {
        reject_repeated_column(columns)?;
    }
    if edge_columns.len() != node_columns.len() {
        reject!(
            reference.span,
            "The number of referencing columns in the edge table does not match that of \
             referenced columns in the node table; the former has a size of {} but the latter has \
             a size of {}",
            edge_columns.len(),
            node_columns.len()
        );
    }
    if checks_types
        && edge_columns
            .iter()
            .zip(&node_columns)
            .any(|(edge, node)| edge.ty != node.ty)
    {
        return Err(Error::type_mismatch(
            reference.span,
            "Data types and/or annotations of the referencing columns in the edge table do not \
             match those of the referenced columns in the node table",
        ));
    }
    Ok(r::GraphNodeTableReference {
        node_table_identifier: node_table.alias.clone(),
        edge_table_column_list: edge_columns,
        node_table_column_list: node_columns,
    })
}

fn property_name(property: &ast::GraphDerivedProperty) -> Result<String> {
    match &property.alias {
        Some(alias) => Ok(alias.name.name.to_string()),
        None => match property.expr.unparenthesized() {
            ast::Expr::Path(path) if path.names.len() == 1 => Ok(path.names[0].name.to_string()),
            _ => Err(invalid!(
                property.expr.span(),
                "Without `AS` alias, the property expression must be a simple reference to a \
                 column name"
            )),
        },
    }
}

/// Checks what the aggregates of a measure hold, and that they hold every property it reads.
fn validate_measure(name: &str, expr: &r::Expr, sql: &str, span: Span) -> Result<()> {
    let mut pending = vec![r::visit::Node::Expr(expr)];
    while let Some(node) = pending.pop() {
        match node.as_expr() {
            Some(r::Expr::AggregateFunctionCall(_)) => {}
            Some(r::Expr::CatalogColumnRef { .. }) => reject!(
                span,
                "Graph properties in a measure expression can only be referenced within an \
                 aggregate function call: {sql}"
            ),
            _ => node.children(&mut pending),
        }
    }
    let calls = expr.descendants().filter_map(|node| match node.as_expr() {
        Some(r::Expr::AggregateFunctionCall(call)) => Some(call),
        _ => None,
    });
    for call in calls {
        let clause = if call.having_modifier.is_some() {
            "a HAVING MIN/MAX"
        } else if !call.order_by_item_list.is_empty() {
            "an ORDER BY"
        } else if call.where_expr.is_some() {
            "a WHERE filter"
        } else if (call.multi_level.as_ref()).is_some_and(|level| level.having_expr.is_some()) {
            "a HAVING filter"
        } else {
            // BigQuery defines these two in SQL.
            if matches!(&call.function, Function::Builtin(function)
                if !matches!(function, BuiltinFunction::MaxBy | BuiltinFunction::MinBy))
            {
                continue;
            }
            reject!(
                span,
                "Measure expression for column {name} must not reference UDA; found: {}",
                call.function.name()
            );
        };
        reject!(
            span,
            "Measure expression must not contain an aggregate function with {clause} clause: {sql}"
        );
    }
    Ok(())
}

fn reject_measure_syntax(property: &ast::GraphDerivedProperty) -> Result<()> {
    if measured_expr(&property.expr).is_none() {
        return Ok(());
    }
    if property.alias.is_none() {
        reject!(property.span, "alias is required for MEASURE property");
    }
    if let ast::Expr::FunctionCall(call) = property.expr.unparenthesized()
        && (call.distinct || call.modifiers.is_some())
    {
        reject!(
            call.span,
            "MEASURE expression cannot contain clauses such as GROUP BY, HAVING MIN/MAX etc."
        );
    }
    Ok(())
}

/// The argument of `MEASURE(...)`, if that is what a property is.
fn measured_expr(expr: &ast::Expr) -> Option<&ast::Expr> {
    match expr.unparenthesized() {
        ast::Expr::FunctionCall(call) => match (&call.name.names[..], &call.args[..]) {
            ([only], [arg]) if only.name.eq_ignore_case("MEASURE") => Some(arg),
            _ => None,
        },
        _ => None,
    }
}

fn find_column<'s>(scan: &'s r::TableScan, name: &str) -> Option<&'s r::ResolvedColumn> {
    (scan.column_list.iter()).find(|column| column.name.eq_ignore_case(name))
}

fn reject_repeated_column(columns: &ast::ColumnList) -> Result<()> {
    let mut seen = NameSet::default();
    match columns.iter().find(|name| !seen.insert(&name.name)) {
        None => Ok(()),
        Some(repeated) => Err(invalid!(
            repeated.span,
            "Duplicate column '{}' in the referenced column list",
            repeated.name
        )),
    }
}

fn named_columns(columns: &ast::ColumnList, scan: &r::TableScan) -> Result<Vec<r::ResolvedColumn>> {
    columns
        .iter()
        .map(|name| {
            find_column(scan, &name.name).cloned().ok_or_else(|| {
                Error::name_not_found(
                    name.span,
                    format!("Column '{}' not found in table '{}'", name.name, scan.path),
                )
            })
        })
        .collect()
}

fn merge_property_definition(
    definitions: &mut Vec<r::GraphPropertyDefinition>,
    definition: r::GraphPropertyDefinition,
    span: Span,
) -> Result<()> {
    match definitions.iter().find(|earlier| {
        earlier
            .property_declaration_name
            .eq_ignore_case(&definition.property_declaration_name)
    }) {
        Some(earlier)
            if earlier.is_measure == definition.is_measure
                && earlier.expr == definition.expr
                && earlier.option_list == definition.option_list =>
        {
            Ok(())
        }
        Some(_) => Err(invalid!(
            span,
            "Property '{}' has more than one definition in the element table; use the same \
             property definition or assign different property names",
            definition.property_declaration_name
        )),
        None => {
            definitions.push(definition);
            Ok(())
        }
    }
}

fn unique_property_declarations(
    declarations: Vec<PropertyDeclaration>,
) -> Result<Vec<r::GraphPropertyDeclaration>> {
    let mut unique: Vec<PropertyDeclaration> = Vec::new();
    for declaration in declarations {
        let current = &declaration.resolved;
        match unique
            .iter()
            .find(|earlier| earlier.resolved.name.eq_ignore_case(&current.name))
        {
            Some(earlier) if declaration.is_measure || earlier.is_measure => {
                reject!(
                    if declaration.is_measure {
                        declaration.span
                    } else {
                        earlier.span
                    },
                    "Property '{}' is defined as MEASURE, but there are other declarations with \
                     the same name",
                    current.name
                );
            }
            Some(earlier) if earlier.resolved.ty == current.ty => {
                if earlier.collation != declaration.collation {
                    reject!(
                        declaration.span,
                        "The property declaration of '{}' has type annotation conflicts",
                        current.name
                    );
                }
            }
            Some(earlier) => {
                reject!(
                    declaration.span,
                    "The property declaration of '{}' has type conflicts. There is an existing \
                     declaration of type {}. There is a conflicting one of type {}",
                    current.name,
                    current.ty,
                    earlier.resolved.ty
                );
            }
            None => unique.push(declaration),
        }
    }
    Ok(unique
        .into_iter()
        .map(|declaration| declaration.resolved)
        .collect())
}

fn unique_labels(labels: Vec<(r::GraphElementLabel, Span)>) -> Result<Vec<r::GraphElementLabel>> {
    let mut unique: Vec<r::GraphElementLabel> = Vec::new();
    for (label, span) in labels {
        let Some(earlier) = unique
            .iter()
            .find(|earlier| earlier.name.eq_ignore_case(&label.name))
        else {
            unique.push(label);
            continue;
        };
        let (names, others) = (
            &label.property_declaration_name_list,
            &earlier.property_declaration_name_list,
        );
        let message = if names.len() != others.len() {
            format!(
                "The label '{}' is defined with different properties. One definition of the label \
                 has {} property declarations: '[{}]'. Another definition has  {} property \
                 declarations: '[{}]'. You need to use the same set of property declarations \
                 under the same label",
                label.name,
                names.len(),
                names.join(", "),
                others.len(),
                others.join(", ")
            )
        } else if !same_names(others, names) {
            format!(
                "The label '{}' is defined with different property declarations. There is one \
                 instance of this label defined with properties of '[{}]'. Another instance is \
                 defined with properties of '[{}]'. You need to use the same set of property \
                 names under the same label",
                label.name,
                names.join(", "),
                others.join(", ")
            )
        } else {
            continue;
        };
        reject!(span, "{message}");
    }
    Ok(unique)
}

fn validate_property_value_expr(expr: &r::Expr, span: Span) -> Result<()> {
    for node in expr.descendants() {
        let Some(expr) = node.as_expr() else {
            continue;
        };
        let is_volatile = match expr {
            r::Expr::FunctionCall { function, .. } => function.is_volatile(),
            r::Expr::AggregateFunctionCall(call) => call.function.is_volatile(),
            _ => false,
        };
        let message = if is_volatile {
            "Property value expression cannot use volatile or non-deterministic functions"
        } else if matches!(expr, r::Expr::SubqueryExpr(_)) {
            "Property value expression cannot contain a subquery"
        } else {
            continue;
        };
        reject!(span, "{message}");
    }
    Ok(())
}
