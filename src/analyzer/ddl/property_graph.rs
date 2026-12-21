use super::{create_mode, create_scope, identifier_vector};
use crate::analyzer::{Analyzer, ExprContext, Scope, join};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::{NameSet, same_names};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::resolved::visit::Visitable;
use crate::types::GraphElementKind;

pub(in crate::analyzer) struct GraphMeasureContext {
    pub(in crate::analyzer) properties: Vec<MeasureScalarProperty>,
    pub(in crate::analyzer) measure_names: Vec<String>,
    pub(in crate::analyzer) aggregate_depth: usize,
}

pub(in crate::analyzer) struct MeasureScalarProperty {
    pub(in crate::analyzer) name: String,
    pub(in crate::analyzer) ty: crate::Type,
    pub(in crate::analyzer) same_name_column: bool,
}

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
    pub(in crate::analyzer) fn resolve_create_property_graph(
        &mut self,
        stmt: &ast::CreatePropertyGraphStatement,
    ) -> Result<r::Statement> {
        if stmt.options.is_some() {
            return Err(Error::unsupported(
                "CREATE PROPERTY GRAPH with an OPTIONS clause",
            ));
        }
        let create_mode = create_mode(
            stmt.span,
            stmt.is_or_replace,
            stmt.is_if_not_exists,
            "CREATE PROPERTY GRAPH",
        )?;
        let create_scope = create_scope(stmt.span, stmt.scope, "CREATE PROPERTY GRAPH")?;

        let node_tables = &stmt.node_tables.tables[..];
        let edge_tables = stmt
            .edge_tables
            .as_ref()
            .map_or(&[][..], |list| &list.tables);
        for table in node_tables.iter().chain(edge_tables) {
            self.find_table(&table.name)?;
        }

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
                    return Err(Error::duplicate_name(
                        Some(table.span),
                        format!(
                            "The {} table '{}' is defined more than once; use a unique name",
                            kind.name(),
                            resolved.alias
                        ),
                    ));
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
            return Err(Error::duplicate_name(
                Some(stmt.name.span),
                "The property graph's name is used by a table under the same name. Please use a \
                 different name",
            ));
        }

        let definitions = || {
            node_table_list
                .iter()
                .chain(&edge_table_list)
                .flat_map(|table| &table.property_definition_list)
        };
        if definitions().any(|definition| definition.is_measure)
            && definitions().any(|definition| definition.expr.value_collation().is_specified())
        {
            return Err(Error::unsupported(
                "collation metadata on graph properties in a graph with measures",
            ));
        }

        Ok(r::Statement::CreatePropertyGraph(
            r::CreatePropertyGraphStmt {
                hint_list: Vec::new(),
                name_path,
                create_scope,
                create_mode,
                node_table_list,
                edge_table_list,
                label_list,
                property_declaration_list,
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
        if ast_table.options.is_some() {
            return Err(Error::unsupported(
                "a graph element table with an OPTIONS clause",
            ));
        }
        if let Some(label) = &ast_table.dynamic_label {
            return Err(Error::feature_not_enabled(
                Some(label.span),
                "Dynamic label is not supported",
            ));
        }
        if let Some(properties) = &ast_table.dynamic_properties {
            return Err(Error::feature_not_enabled(
                Some(properties.span),
                "Dynamic properties are not supported",
            ));
        }

        let (input_scan, names) = self.scan_table(&ast_table.name, None)?;
        let alias = match &ast_table.alias {
            Some(alias) => alias.name.name.clone(),
            None => ast_table
                .name
                .names
                .last()
                .expect("a path expression names at least one identifier")
                .name
                .clone(),
        };

        let key_list = match (&ast_table.key, input_scan.table.graph_key()) {
            (Some(key), _) => named_column_refs(key, &input_scan)?,
            (None, Some(offsets)) => offsets
                .iter()
                .map(|offset| r::Expr::local_column_ref(input_scan.column_list[*offset].clone()))
                .collect(),
            (None, None) => {
                return Err(Error::invalid_clause(
                    Some(ast_table.span),
                    format!(
                        "The {} table '{}' does not have primary key defined; graph element \
                         table keys must be explicitly defined",
                        kind.name(),
                        input_scan.written_path
                    ),
                ));
            }
        };

        let scope = join::operand_scope(alias.clone(), names.columns, names.pseudo_columns);
        let (label_name_list, property_definition_list) = self.resolve_labels_and_properties(
            ast_table,
            &alias,
            &input_scan,
            &scope,
            declarations,
        )?;

        let checks_types = !self.analyze_options.reads_a_stored_property_graph();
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
            return Err(Error::feature_not_enabled(
                Some(edge.span),
                "Inlined edge definition is not supported",
            ));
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
            return Err(Error::invalid_clause(Some(ast_table.span), message));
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
            if item.options.is_some() {
                return Err(Error::feature_not_enabled(
                    Some(item.span),
                    "OPTIONS clause is not supported for labels",
                ));
            }
            let name = match &item.label {
                Some(label) => label.name.clone(),
                None => alias.to_string(),
            };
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
                    return Err(Error::duplicate_name(
                        Some(item.span),
                        format!(
                            "Duplicate property name '{}' in the same label '{name}'",
                            declaration.name
                        ),
                    ));
                }
                property_names.push(declaration.name.clone());
                declarations.properties.push(PropertyDeclaration {
                    resolved: declaration,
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
                },
                item.span,
            ));
        }
        let mut seen = NameSet::default();
        if let Some(name) = label_names.iter().find(|name| !seen.insert(name)) {
            return Err(Error::duplicate_name(
                Some(ast_table.span),
                format!("Duplicate label name '{name}' in the same element table '{alias}'"),
            ));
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
                let (measures, others): (Vec<_>, Vec<_>) = list
                    .properties
                    .iter()
                    .partition(|property| is_measure_property(&property.expr));
                let mut resolved = Vec::with_capacity(list.properties.len());
                for property in others {
                    resolved.push((
                        self.resolve_derived_property(property, scope)?,
                        property.expr.span(),
                    ));
                }
                let context = GraphMeasureContext {
                    properties: resolved
                        .iter()
                        .map(|(definition, _)| {
                            let name = &definition.property_declaration_name;
                            let same_name_column = matches!(&definition.expr,
                            r::Expr::ColumnRef { column, .. } if column.name.eq_ignore_case(name));
                            MeasureScalarProperty {
                                name: name.clone(),
                                ty: definition.expr.ty().clone(),
                                same_name_column,
                            }
                        })
                        .collect(),
                    measure_names: measures
                        .iter()
                        .map(|property| property_name(property))
                        .collect::<Result<_>>()?,
                    aggregate_depth: 0,
                };
                let saved = self.graph_measure.replace(context);
                let measures = measures
                    .into_iter()
                    .map(|property| {
                        self.resolve_derived_property(property, scope)
                            .map(|definition| (definition, property.expr.span()))
                    })
                    .collect::<Result<Vec<_>>>();
                self.graph_measure = saved;
                resolved.extend(measures?);
                Ok(resolved)
            }
        }
    }

    fn resolve_derived_property(
        &mut self,
        property: &ast::GraphDerivedProperty,
        scope: &Scope,
    ) -> Result<r::GraphPropertyDefinition> {
        let name = property_name(property)?;
        let is_measure = is_measure_property(&property.expr);
        let input = if is_measure {
            let ast::Expr::FunctionCall { args, .. } = property.expr.unparenthesized() else {
                unreachable!("a measure property is a single-argument function call");
            };
            &args[0]
        } else {
            &property.expr
        };
        let expr = self.in_context(
            ExprContext {
                allows_aggregation: is_measure,
                is_graph_measure: is_measure,
                ..ExprContext::clause(PROPERTIES_CLAUSE)
            },
            |analyzer| analyzer.resolve_expr(input, scope),
        )?;
        validate_property_value_expr(&expr, input.span())?;
        if is_measure {
            validate_measure_property_value(&expr, input.span().text(self.src), property.span)?;
        }
        let option_list = self.resolve_options_list(property.options.as_ref(), None)?;
        Ok(r::GraphPropertyDefinition {
            is_measure,
            sql: input.span().text(self.src).to_string(),
            expr,
            property_declaration_name: name,
            option_list,
        })
    }
}

fn resolve_all_columns_properties(
    except: Option<&ast::ColumnList>,
    input_scan: &r::TableScan,
) -> Result<Vec<r::GraphPropertyDefinition>> {
    let mut excluded: Vec<&str> = Vec::new();
    if let Some(except) = except {
        for name in &except.names {
            if !input_scan
                .column_list
                .iter()
                .any(|column| column.name.eq_ignore_case(&name.name))
            {
                return Err(Error::name_not_found(
                    Some(name.span),
                    format!(
                        "Column '{}' in the EXCEPT list is not found in the input table",
                        name.name
                    ),
                ));
            }
            if excluded
                .iter()
                .any(|earlier| earlier.eq_ignore_case(&name.name))
            {
                return Err(Error::duplicate_name(
                    Some(name.span),
                    format!(
                        "Duplicate column '{}' is used in the property definition EXCEPT list.",
                        name.name
                    ),
                ));
            }
            excluded.push(&name.name);
        }
    }
    Ok(input_scan
        .column_list
        .iter()
        .filter(|column| {
            !excluded
                .iter()
                .any(|name| name.eq_ignore_case(&column.name))
        })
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
    let edge_columns = named_column_refs(&reference.edge_columns, input_scan)?;
    let node_table = node_tables
        .iter()
        .find(|table| table.alias.eq_ignore_case(&reference.table.name))
        .ok_or_else(|| {
            Error::name_not_found(
                Some(reference.table.span),
                format!(
                    "The referenced node table '{}' is not defined in the property graph",
                    reference.table.name
                ),
            )
        })?;
    let node_columns = match &reference.node_columns {
        Some(columns) => named_column_refs(columns, &node_table.input_scan)?,
        None => node_table.key_list.clone(),
    };
    if edge_columns.len() != node_columns.len() {
        return Err(Error::invalid_clause_argument(
            Some(reference.span),
            format!(
                "The number of referencing columns in the edge table does not match that of \
                 referenced columns in the node table; the former has a size of {} but the \
                 latter has a size of {}",
                edge_columns.len(),
                node_columns.len()
            ),
        ));
    }
    if checks_types
        && edge_columns
            .iter()
            .zip(&node_columns)
            .any(|(edge, node)| edge.ty() != node.ty())
    {
        return Err(Error::type_mismatch(
            Some(reference.span),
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
        Some(alias) => Ok(alias.name.name.clone()),
        None => match property.expr.unparenthesized() {
            ast::Expr::Path(path) if path.names.len() == 1 => Ok(path.names[0].name.clone()),
            _ => Err(Error::invalid_clause_argument(
                Some(property.expr.span()),
                "Without `AS` alias, the property expression must be a simple reference to a column name",
            )),
        },
    }
}

fn validate_measure_property_value(expr: &r::Expr, sql: &str, span: Span) -> Result<()> {
    if expr.descendants().any(|node| {
        matches!(
            node.as_expr(),
            Some(r::Expr::WithExpr(_) | r::Expr::Parameter { .. } | r::Expr::SystemVariable { .. })
        )
    }) {
        return Err(Error::unsupported(
            "local variables or parameters in a graph measure",
        ));
    }
    let mut pending = vec![r::visit::Node::Expr(expr)];
    while let Some(node) = pending.pop() {
        match node.as_expr() {
            Some(r::Expr::AggregateFunctionCall(_)) => continue,
            Some(r::Expr::CatalogColumnRef { .. }) => {
                return Err(Error::invalid_clause_argument(
                    Some(span),
                    format!(
                        "Graph properties in a measure expression can only be referenced within an aggregate function call: {sql}"
                    ),
                ));
            }
            _ => node.children(&mut pending),
        }
    }
    Ok(())
}

fn is_measure_property(expr: &ast::Expr) -> bool {
    let ast::Expr::FunctionCall { name, args, .. } = expr.unparenthesized() else {
        return false;
    };
    let [only] = &name.names[..] else {
        return false;
    };
    only.name.eq_ignore_case("MEASURE") && args.len() == 1
}

fn named_column_refs(columns: &ast::ColumnList, scan: &r::TableScan) -> Result<Vec<r::Expr>> {
    let mut seen = NameSet::default();
    if let Some(name) = columns.names.iter().find(|name| !seen.insert(&name.name)) {
        return Err(Error::duplicate_name(
            Some(name.span),
            format!(
                "Duplicate column '{}' in the referenced column list",
                name.name
            ),
        ));
    }
    columns
        .names
        .iter()
        .map(|name| {
            scan.column_list
                .iter()
                .find(|column| column.name.eq_ignore_case(&name.name))
                .map(|column| r::Expr::local_column_ref(column.clone()))
                .ok_or_else(|| {
                    Error::name_not_found(
                        Some(name.span),
                        format!(
                            "Column '{}' not found in table '{}'",
                            name.name, scan.written_path
                        ),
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
        Some(_) => Err(Error::invalid_clause_argument(
            Some(span),
            format!(
                "Property '{}' has more than one definition in the element table; use the same \
                 property definition or assign different property names",
                definition.property_declaration_name
            ),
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
                return Err(Error::invalid_clause_argument(
                    Some(if declaration.is_measure {
                        declaration.span
                    } else {
                        earlier.span
                    }),
                    format!(
                        "Property '{}' is defined as MEASURE, but there are other declarations with the same name",
                        current.name
                    ),
                ));
            }
            Some(earlier) if earlier.resolved.ty == current.ty => {}
            Some(earlier) => {
                return Err(Error::invalid_clause_argument(
                    Some(declaration.span),
                    format!(
                        "The property declaration of '{}' has type conflicts. There is an \
                         existing declaration of type {}. There is a conflicting one of type {}",
                        current.name, current.ty, earlier.resolved.ty
                    ),
                ));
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
        if earlier.property_declaration_name_list.len()
            != label.property_declaration_name_list.len()
        {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!(
                    "The label '{}' is defined with different properties. One definition of the \
                     label has {} property declarations: '[{}]'. Another definition has  {} \
                     property declarations: '[{}]'. You need to use the same set of property \
                     declarations under the same label",
                    label.name,
                    label.property_declaration_name_list.len(),
                    label.property_declaration_name_list.join(", "),
                    earlier.property_declaration_name_list.len(),
                    earlier.property_declaration_name_list.join(", ")
                ),
            ));
        }
        if !same_names(
            &earlier.property_declaration_name_list,
            &label.property_declaration_name_list,
        ) {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!(
                    "The label '{}' is defined with different property declarations. There is one \
                     instance of this label defined with properties of '[{}]'. Another instance \
                     is defined with properties of '[{}]'. You need to use the same set of \
                     property names under the same label",
                    label.name,
                    label.property_declaration_name_list.join(", "),
                    earlier.property_declaration_name_list.join(", ")
                ),
            ));
        }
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
        return Err(Error::invalid_clause_argument(Some(span), message));
    }
    Ok(())
}
