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
    fn written(self) -> &'static str {
        match self {
            GraphElementKind::Node => "node",
            GraphElementKind::Edge => "edge",
        }
    }
}

struct NodeTable {
    alias: String,
    written_name: Box<str>,
    columns: Vec<r::ResolvedColumn>,
    key_offsets: Vec<usize>,
}

struct PropertyDeclaration {
    resolved: r::GraphPropertyDeclaration,
    span: Span,
    is_measure: bool,
}

struct LabelsAndProperties {
    labels: Vec<(r::GraphElementLabel, Span)>,
    declarations: Vec<PropertyDeclaration>,
    definitions: Vec<r::GraphPropertyDefinition>,
}

struct ElementTable {
    table: r::GraphElementTable,
    labels: Vec<(r::GraphElementLabel, Span)>,
    declarations: Vec<PropertyDeclaration>,
    key_offsets: Vec<usize>,
    written_name: Box<str>,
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

        self.look_up_every_element_table(stmt)?;

        let mut node_tables = Vec::new();
        let mut edge_tables = Vec::new();
        let mut labels = Vec::new();
        let mut declarations = Vec::new();
        let mut known_node_tables: Vec<NodeTable> = Vec::new();

        for ast_table in &stmt.node_tables.tables {
            let resolved = self.resolve_graph_element_table(
                ast_table,
                GraphElementKind::Node,
                &known_node_tables,
            )?;
            known_node_tables.push(NodeTable {
                alias: resolved.table.alias.clone(),
                written_name: resolved.written_name,
                columns: resolved.table.input_scan.column_list.clone(),
                key_offsets: resolved.key_offsets,
            });
            labels.extend(resolved.labels);
            declarations.extend(resolved.declarations);
            node_tables.push(resolved.table);
        }
        if let Some(list) = &stmt.edge_tables {
            for ast_table in &list.tables {
                let resolved = self.resolve_graph_element_table(
                    ast_table,
                    GraphElementKind::Edge,
                    &known_node_tables,
                )?;
                labels.extend(resolved.labels);
                declarations.extend(resolved.declarations);
                edge_tables.push(resolved.table);
            }
        }

        let mut element_table_names = NameSet::default();
        validate_no_duplicate_element_table(
            &stmt.node_tables.tables,
            &node_tables,
            GraphElementKind::Node,
            &mut element_table_names,
        )?;
        if let Some(list) = &stmt.edge_tables {
            validate_no_duplicate_element_table(
                &list.tables,
                &edge_tables,
                GraphElementKind::Edge,
                &mut element_table_names,
            )?;
        }

        let declarations = dedupe_property_declarations(declarations)?;
        let labels = dedupe_labels(labels)?;
        validate_name_differs_from_every_element_table_path(stmt, create_mode)?;

        let definitions = || {
            node_tables
                .iter()
                .chain(&edge_tables)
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
                name_path: identifier_vector(&stmt.name),
                create_scope,
                create_mode,
                node_table_list: node_tables,
                edge_table_list: edge_tables,
                label_list: labels,
                property_declaration_list: declarations,
            },
        ))
    }

    fn look_up_every_element_table(&self, stmt: &ast::CreatePropertyGraphStatement) -> Result<()> {
        let edge_tables = stmt.edge_tables.iter().flat_map(|list| &list.tables);
        for ast_table in stmt.node_tables.tables.iter().chain(edge_tables) {
            self.find_table(&ast_table.name)?;
        }
        Ok(())
    }

    fn resolve_graph_element_table(
        &mut self,
        ast_table: &ast::GraphElementTable,
        kind: GraphElementKind,
        known_node_tables: &[NodeTable],
    ) -> Result<ElementTable> {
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

        let written_name = ast_table.name.written_path();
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

        let key_offsets = match &ast_table.key {
            Some(key) => {
                validate_columns_are_unique(key)?;
                resolve_named_column_offsets(key, &input_scan.column_list, &written_name)?
            }
            None => input_scan
                .table
                .graph_key()
                .map(<[usize]>::to_vec)
                .ok_or_else(|| {
                    Error::invalid_clause(
                        Some(ast_table.span),
                        format!(
                            "The {} table '{written_name}' does not have primary key defined; \
                             graph element table keys must be explicitly defined",
                            kind.written()
                        ),
                    )
                })?,
        };
        let key_list = column_refs(&input_scan, &key_offsets);

        let scope = join::operand_scope(alias.clone(), names.columns, names.pseudo_columns);
        let LabelsAndProperties {
            labels,
            declarations,
            definitions: property_definition_list,
        } = self.resolve_labels_and_properties(ast_table, &alias, &input_scan, &scope)?;

        let reading_a_stored_graph = self.analyze_options.reads_a_stored_property_graph();
        let source_node_reference = resolve_node_table_reference(
            ast_table.source.as_ref(),
            &input_scan,
            &written_name,
            known_node_tables,
            reading_a_stored_graph,
        )?;
        let dest_node_reference = resolve_node_table_reference(
            ast_table.destination.as_ref(),
            &input_scan,
            &written_name,
            known_node_tables,
            reading_a_stored_graph,
        )?;

        if let Some(edge) = ast_table.inlined_edges.first() {
            return Err(Error::feature_not_enabled(
                Some(edge.span),
                "Inlined edge definition is not supported",
            ));
        }
        validate_element_table(ast_table, kind)?;

        Ok(ElementTable {
            table: r::GraphElementTable {
                label_name_list: labels.iter().map(|(label, _)| label.name.clone()).collect(),
                alias,
                input_scan,
                key_list,
                source_node_reference,
                dest_node_reference,
                property_definition_list,
            },
            labels,
            declarations,
            key_offsets,
            written_name,
        })
    }

    fn resolve_labels_and_properties(
        &mut self,
        ast_table: &ast::GraphElementTable,
        alias: &str,
        input_scan: &r::TableScan,
        scope: &Scope,
    ) -> Result<LabelsAndProperties> {
        let mut labels: Vec<(r::GraphElementLabel, Span)> = Vec::new();
        let mut definitions: Vec<r::GraphPropertyDefinition> = Vec::new();
        let mut declarations: Vec<PropertyDeclaration> = Vec::new();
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
            let mut label_declarations: Vec<r::GraphPropertyDeclaration> = Vec::new();
            for (definition, span) in
                self.resolve_graph_properties(&item.properties, input_scan, scope)?
            {
                let declaration = r::GraphPropertyDeclaration {
                    name: definition.property_declaration_name.clone(),
                    ty: definition.expr.ty().clone(),
                };
                if label_declarations
                    .iter()
                    .any(|held| held.name.eq_ignore_case(&declaration.name))
                {
                    return Err(Error::duplicate_name(
                        Some(item.span),
                        format!(
                            "Duplicate property name '{}' in the same label '{name}'",
                            declaration.name
                        ),
                    ));
                }
                label_declarations.push(declaration.clone());
                declarations.push(PropertyDeclaration {
                    resolved: declaration,
                    span,
                    is_measure: definition.is_measure,
                });
                merge_property_definition(&mut definitions, definition, span)?;
            }
            labels.push((
                r::GraphElementLabel {
                    property_declaration_name_list: label_declarations
                        .iter()
                        .map(|declaration| declaration.name.clone())
                        .collect(),
                    name,
                },
                item.span,
            ));
        }
        validate_no_duplicate_label(ast_table, alias, &labels)?;
        Ok(LabelsAndProperties {
            labels,
            declarations,
            definitions,
        })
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
                let mut resolved = Vec::new();
                for property in &list.properties {
                    if !is_measure_property(&property.expr) {
                        resolved.push((
                            self.resolve_derived_property(property, scope)?,
                            property.expr.span(),
                        ));
                    }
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
                    measure_names: list
                        .properties
                        .iter()
                        .filter(|property| is_measure_property(&property.expr))
                        .map(property_name)
                        .collect::<Result<_>>()?,
                    aggregate_depth: 0,
                };
                let saved = self.graph_measure.replace(context);
                let measures = list
                    .properties
                    .iter()
                    .filter(|property| is_measure_property(&property.expr))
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
            if excluded.iter().any(|held| held.eq_ignore_case(&name.name)) {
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
    reference: Option<&ast::GraphNodeTableReference>,
    input_scan: &r::TableScan,
    written_name: &str,
    known_node_tables: &[NodeTable],
    reading_a_stored_graph: bool,
) -> Result<Option<r::GraphNodeTableReference>> {
    let Some(reference) = reference else {
        return Ok(None);
    };
    validate_columns_are_unique(&reference.edge_columns)?;
    let edge_offsets = resolve_named_column_offsets(
        &reference.edge_columns,
        &input_scan.column_list,
        written_name,
    )?;
    let node_table = known_node_tables
        .iter()
        .find(|held| held.alias.eq_ignore_case(&reference.table.name))
        .ok_or_else(|| {
            Error::name_not_found(
                Some(reference.table.span),
                format!(
                    "The referenced node table '{}' is not defined in the property graph",
                    reference.table.name
                ),
            )
        })?;
    let node_offsets = match &reference.node_columns {
        Some(columns) => {
            validate_columns_are_unique(columns)?;
            resolve_named_column_offsets(columns, &node_table.columns, &node_table.written_name)?
        }
        None => node_table.key_offsets.clone(),
    };
    if edge_offsets.len() != node_offsets.len() {
        return Err(Error::invalid_clause_argument(
            Some(reference.span),
            format!(
                "The number of referencing columns in the edge table does not match that of \
                 referenced columns in the node table; the former has a size of {} but the \
                 latter has a size of {}",
                edge_offsets.len(),
                node_offsets.len()
            ),
        ));
    }
    for (edge, node) in edge_offsets.iter().zip(&node_offsets) {
        if !reading_a_stored_graph
            && input_scan.column_list[*edge].ty != node_table.columns[*node].ty
        {
            return Err(Error::type_mismatch(
                Some(reference.span),
                "Data types and/or annotations of the referencing columns in the edge table \
                 do not match those of the referenced columns in the node table",
            ));
        }
    }
    Ok(Some(r::GraphNodeTableReference {
        node_table_identifier: node_table.alias.clone(),
        edge_table_column_list: column_refs(input_scan, &edge_offsets),
        node_table_column_list: node_offsets
            .iter()
            .map(|offset| r::Expr::local_column_ref(node_table.columns[*offset].clone()))
            .collect(),
    }))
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

fn column_refs(scan: &r::TableScan, offsets: &[usize]) -> Vec<r::Expr> {
    offsets
        .iter()
        .map(|offset| r::Expr::local_column_ref(scan.column_list[*offset].clone()))
        .collect()
}

fn resolve_named_column_offsets(
    columns: &ast::ColumnList,
    available: &[r::ResolvedColumn],
    table_name: &str,
) -> Result<Vec<usize>> {
    let mut offsets = Vec::with_capacity(columns.names.len());
    for name in &columns.names {
        let offset = available
            .iter()
            .position(|column| column.name.eq_ignore_case(&name.name))
            .ok_or_else(|| {
                Error::name_not_found(
                    Some(name.span),
                    format!("Column '{}' not found in table '{table_name}'", name.name),
                )
            })?;
        offsets.push(offset);
    }
    Ok(offsets)
}

fn validate_columns_are_unique(columns: &ast::ColumnList) -> Result<()> {
    let mut seen = NameSet::default();
    match columns.names.iter().find(|name| !seen.insert(&name.name)) {
        Some(name) => Err(Error::duplicate_name(
            Some(name.span),
            format!(
                "Duplicate column '{}' in the referenced column list",
                name.name
            ),
        )),
        None => Ok(()),
    }
}

fn validate_no_duplicate_label(
    ast_table: &ast::GraphElementTable,
    alias: &str,
    labels: &[(r::GraphElementLabel, Span)],
) -> Result<()> {
    let mut seen = NameSet::default();
    match labels.iter().find(|(label, _)| !seen.insert(&label.name)) {
        Some((label, _)) => Err(Error::duplicate_name(
            Some(ast_table.span),
            format!(
                "Duplicate label name '{}' in the same element table '{alias}'",
                label.name
            ),
        )),
        None => Ok(()),
    }
}

fn validate_element_table(
    ast_table: &ast::GraphElementTable,
    kind: GraphElementKind,
) -> Result<()> {
    match kind {
        GraphElementKind::Node => {
            if ast_table.source.is_some() || ast_table.destination.is_some() {
                return Err(Error::invalid_clause(
                    Some(ast_table.span),
                    "Node table cannot have source or destination references",
                ));
            }
        }
        GraphElementKind::Edge => {
            if ast_table.source.is_none() && ast_table.destination.is_none() {
                return Err(Error::invalid_clause(
                    Some(ast_table.span),
                    "Edge table must have its source node reference defined",
                ));
            }
            if ast_table.source.is_none() || ast_table.destination.is_none() {
                return Err(Error::invalid_clause(
                    Some(ast_table.span),
                    "Edge table must have its destination node reference defined",
                ));
            }
        }
    }
    Ok(())
}

fn validate_name_differs_from_every_element_table_path(
    stmt: &ast::CreatePropertyGraphStatement,
    create_mode: r::CreateMode,
) -> Result<()> {
    if create_mode != r::CreateMode::CreateDefault {
        return Ok(());
    }
    let name = identifier_vector(&stmt.name);
    let element_tables = stmt
        .node_tables
        .tables
        .iter()
        .chain(stmt.edge_tables.iter().flat_map(|list| list.tables.iter()));
    for element_table in element_tables {
        if identifier_vector(&element_table.name) == name {
            return Err(Error::duplicate_name(
                Some(stmt.name.span),
                "The property graph's name is used by a table under the same name. \
                 Please use a different name",
            ));
        }
    }
    Ok(())
}

fn validate_no_duplicate_element_table<'a>(
    ast_tables: &[ast::GraphElementTable],
    tables: &'a [r::GraphElementTable],
    kind: GraphElementKind,
    seen: &mut NameSet<'a>,
) -> Result<()> {
    for (ast_table, table) in ast_tables.iter().zip(tables) {
        if !seen.insert(&table.alias) {
            return Err(Error::duplicate_name(
                Some(ast_table.span),
                format!(
                    "The {} table '{}' is defined more than once; use a unique name",
                    kind.written(),
                    table.alias
                ),
            ));
        }
    }
    Ok(())
}

fn merge_property_definition(
    definitions: &mut Vec<r::GraphPropertyDefinition>,
    definition: r::GraphPropertyDefinition,
    span: Span,
) -> Result<()> {
    match definitions.iter().find(|held| {
        held.property_declaration_name
            .eq_ignore_case(&definition.property_declaration_name)
    }) {
        Some(held)
            if held.is_measure == definition.is_measure
                && held.expr == definition.expr
                && held.option_list == definition.option_list =>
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

fn dedupe_property_declarations(
    declarations: Vec<PropertyDeclaration>,
) -> Result<Vec<r::GraphPropertyDeclaration>> {
    let mut kept: Vec<PropertyDeclaration> = Vec::new();
    for declaration in declarations {
        let current = &declaration.resolved;
        match kept
            .iter()
            .find(|held| held.resolved.name.eq_ignore_case(&current.name))
        {
            Some(held) if declaration.is_measure || held.is_measure => {
                return Err(Error::invalid_clause_argument(
                    Some(if declaration.is_measure {
                        declaration.span
                    } else {
                        held.span
                    }),
                    format!(
                        "Property '{}' is defined as MEASURE, but there are other declarations with the same name",
                        current.name
                    ),
                ));
            }
            Some(held) if held.resolved.ty == current.ty => {}
            Some(held) => {
                return Err(Error::invalid_clause_argument(
                    Some(declaration.span),
                    format!(
                        "The property declaration of '{}' has type conflicts. There is an \
                         existing declaration of type {}. There is a conflicting one of type {}",
                        current.name, current.ty, held.resolved.ty
                    ),
                ));
            }
            None => kept.push(declaration),
        }
    }
    Ok(kept
        .into_iter()
        .map(|declaration| declaration.resolved)
        .collect())
}

fn dedupe_labels(labels: Vec<(r::GraphElementLabel, Span)>) -> Result<Vec<r::GraphElementLabel>> {
    let mut kept: Vec<r::GraphElementLabel> = Vec::new();
    for (label, span) in labels {
        let Some(held) = kept
            .iter()
            .find(|held| held.name.eq_ignore_case(&label.name))
        else {
            kept.push(label);
            continue;
        };
        if held.property_declaration_name_list.len() != label.property_declaration_name_list.len() {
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
                    held.property_declaration_name_list.len(),
                    held.property_declaration_name_list.join(", ")
                ),
            ));
        }
        if !same_names(
            &held.property_declaration_name_list,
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
                    held.property_declaration_name_list.join(", ")
                ),
            ));
        }
    }
    Ok(kept)
}

fn validate_property_value_expr(expr: &r::Expr, span: Span) -> Result<()> {
    for node in expr.descendants() {
        let Some(expr) = node.as_expr() else {
            continue;
        };
        let message = match expr {
            r::Expr::SubqueryExpr(_) => "Property value expression cannot contain a subquery",
            r::Expr::FunctionCall { function, .. } if function.is_volatile() => {
                "Property value expression cannot use volatile or non-deterministic functions"
            }
            r::Expr::AggregateFunctionCall(call) if call.function.is_volatile() => {
                "Property value expression cannot use volatile or non-deterministic functions"
            }
            _ => continue,
        };
        return Err(Error::invalid_clause_argument(Some(span), message));
    }
    Ok(())
}
