use super::{IdSet, Named, Scope, Validator, ViolationKind};
use crate::ascii::{CaseInsensitiveName, EqIgnoreCase as _, same_names};
use crate::catalog;
use crate::resolved::visit::{Node, Visitable as _};
use crate::resolved::*;
use crate::stable_sort;
use crate::types::{GraphElementKind, Type};

impl Validator<'_> {
    pub(super) fn check_graph_pattern_scan(&mut self, s: &GraphPatternScan) -> IdSet {
        const NODE: &str = "GraphPatternScan";
        let input = s.input_scan.as_deref();
        let is_reference = matches!(input, None | Some(Scan::SingleRow | Scan::GraphRef(_)));
        report! { self, NODE,
            LengthMismatch if s.input_scan_list.is_empty() => "input_scan_list is empty";
            BadGraphReference if s.optional && input.is_none() =>
                "OPTIONAL MATCH has no input_scan";
            BadGraphReference if !is_reference =>
                "resolved input_scan is neither SingleRowScan nor GraphRefScan";
        }
        for path in &s.input_scan_list {
            report! { self, NODE,
                BadGraphReference if !matches!(path, Scan::GraphPath(_)) =>
                    "input_scan_list contains a non-GraphPathScan";
            }
        }
        let inputs = s.input_scan_list.iter().chain(input);
        let visible = IdSet::of(inputs.flat_map(Scan::column_list));
        self.check_exposed(NODE, &s.column_list, &visible);
        visible
    }

    pub(super) fn check_graph_reference(
        &mut self,
        s: &GraphRefScan,
        input: Option<&[ResolvedColumn]>,
    ) {
        const NODE: &str = "GraphRefScan";
        let Some(input) = input else {
            report! { self, NODE,
                BadGraphReference =>
                    "appears without a preceding operator in an enclosing GraphLinearScan";
            }
            return;
        };
        for column in &s.column_list {
            match input.iter().find(|produced| produced.id == column.id) {
                Some(produced) => report! { self, NODE,
                    InconsistentColumnType if produced.ty != column.ty =>
                        "column #{} has type {} where the preceding operator has {}",
                        column.id, column.ty, produced.ty;
                },
                None => report! { self, NODE,
                    BadGraphReference =>
                        "column {} is not produced by the preceding operator", Named(column);
                },
            }
        }
    }

    pub(super) fn check_graph_path_scan(&mut self, s: &GraphPathScan) -> IdSet {
        const NODE: &str = "GraphPathScan";
        let inputs = &s.input_scan_list;
        self.check_hint_list(NODE, &s.path_hint_list);
        report! { self, NODE, LengthMismatch if inputs.is_empty() => "input_scan_list is empty" }
        for input in inputs {
            let is_element = matches!(
                input,
                Scan::GraphNode(_) | Scan::GraphEdge(_) | Scan::GraphPath(_)
            );
            report! { self, NODE,
                BadGraphReference if !is_element =>
                    "input_scan_list contains a scan outside GraphPathScanBase";
            }
        }
        for (node, column) in [
            ("GraphPathScan.head", &s.head),
            ("GraphPathScan.tail", &s.tail),
        ] {
            self.check_type(node, column);
            report! { self, node,
                TypeMismatch if element_kind(&column.ty) != Some(GraphElementKind::Node) =>
                    "column is not a graph node";
            }
        }
        let visible = IdSet::of(inputs.iter().flat_map(Scan::column_list));
        let variables = &s.group_variable_list;
        if let Some(quantifier) = &s.quantifier {
            const NODE: &str = "GraphPathPatternQuantifier";
            self.check_expr_type(NODE, "lower_bound", &quantifier.lower_bound, &Type::Int64);
            if let Some(bound) = &quantifier.upper_bound {
                self.check_expr_type(NODE, "upper_bound", bound, &Type::Int64);
            }
            report! { self, "GraphPathScan",
                LengthMismatch if variables.is_empty() => "quantifier has no group variables";
                ColumnNotProduced if s.column_list.first() != Some(&s.head) =>
                    "quantified path head is not its first output column";
            }
        } else if !variables.is_empty() {
            report! { self, NODE,
                LengthMismatch => "group variables exist without a quantifier";
            }
        } else {
            let head = inputs.first().and_then(|input| input.column_list().first());
            let mut last = inputs.last().map_or_default(Scan::column_list).iter();
            let tail = last.rfind(|column| element_kind(&column.ty).is_some());
            report! { self, NODE,
                ColumnNotProduced if head != Some(&s.head) =>
                    "unquantified path head is not its first input element";
                ColumnNotProduced if tail != Some(&s.tail) =>
                    "unquantified path tail is not its final input element";
            }
        }
        for GraphMakeArrayVariable { element, array, .. } in variables {
            report! { self, "GraphMakeArrayVariable",
                ColumnNotVisible if !visible.contains(element.id) =>
                    "element column #{} is not produced by a path input", element.id;
                TypeMismatch if array.ty.array_element() != Some(&element.ty) =>
                    "array column does not wrap the element column's type";
            }
        }
        if let Some(path) = &s.path {
            report! { self, NODE,
                TypeMismatch if !matches!(path.ty, Type::GraphPath(_)) =>
                    "named path column does not have graph path type";
                ColumnNotProduced if s.column_list.last() != Some(path) =>
                    "named path column is not the final output column";
            }
        }
        if let Some(count) = s
            .search_prefix
            .as_ref()
            .and_then(|search| search.path_count.as_ref())
        {
            self.check_expr_type("GraphPathSearchPrefix", "path_count", count, &Type::Int64);
        }
        if let Some(cost) = &s.path_cost {
            report! { self, "GraphPathCost",
                TypeMismatch if !cost.cost_supertype.is_numeric() =>
                    "cost_supertype is not numerical";
            }
        }
        let arrays = variables.iter().map(|variable| &variable.array);
        let defined = s.path.iter().chain(arrays).chain([&s.head, &s.tail]);
        self.check_exposed(NODE, &s.column_list, &visible.with(defined));
        visible
    }

    pub(super) fn check_graph_edge_scan(&mut self, s: &GraphEdgeScan) {
        const NODE: &str = "GraphEdgeScan";
        self.check_hint_list(NODE, &s.lhs_hint_list);
        self.check_hint_list(NODE, &s.rhs_hint_list);
        if let Some(cost) = &s.cost_expr {
            report! { self, NODE,
                TypeMismatch if !cost.ty().is_numeric() =>
                    "cost expression has non-numerical type {}", cost.ty();
            }
        }
        let tables = s.target_element_table_list.iter();
        self.check_graph_element_scan(
            NODE,
            &s.column_list,
            &s.label_expr,
            tables.map(|table| table.element()),
            GraphElementKind::Edge,
        );
    }

    pub(super) fn check_graph_element_scan<'a>(
        &mut self,
        node: &'static str,
        columns: &[ResolvedColumn],
        label_expr: &GraphLabelExpr,
        tables: impl Iterator<Item = &'a catalog::GraphElementTable> + Clone,
        kind: GraphElementKind,
    ) {
        self.check_types(node, columns);
        self.check_graph_label_expr(label_expr);
        let [column] = columns else {
            report! { self, node,
                LengthMismatch => "column_list has {} columns, expected exactly one",
                    columns.len();
            }
            return;
        };
        let Type::GraphElement(element) = &column.ty else {
            report! { self, node,
                TypeMismatch => "output has type {}, not GRAPH_ELEMENT", column.ty;
            }
            return;
        };
        let mut names: Vec<_> = tables
            .clone()
            .map(catalog::GraphElementTable::name)
            .collect();
        stable_sort::sort_by_key(&mut names, |name| CaseInsensitiveName(name));
        report! { self, node,
            TypeMismatch if element.element_kind() != kind =>
                "output is {:?}, expected {kind:?}", element.element_kind();
            BadGraphReference if !same_names(element.element_table_names(), names) =>
                "element type tables do not match target_element_table_list";
        }
        for table in tables {
            let graph = table.property_graph_name_path();
            report! { self, node,
                BadGraphReference if !same_names(element.graph_reference(), graph) =>
                    "target table {} belongs to a different property graph", table.full_name();
            }
        }
    }

    fn check_graph_label_expr(&mut self, root: &GraphLabelExpr) {
        let mut stack = vec![root];
        while let Some(label_expr) = stack.pop() {
            match label_expr {
                GraphLabelExpr::Wildcard { .. } => {}
                GraphLabelExpr::Label(GraphLabel {
                    label, label_name, ..
                }) => {
                    report! { self, "GraphLabel",
                        BadGraphReference if label.is_none() && label_name.is_none() =>
                            "neither static label nor dynamic label_name is set";
                    }
                    if let Some(name) = label_name {
                        self.check_expr_type("GraphLabel", "label_name", name, &Type::String);
                    }
                }
                GraphLabelExpr::Nary {
                    op, operand_list, ..
                } => {
                    let count = operand_list.len();
                    let takes_one = *op == GraphLabelLogicalOp::Not;
                    report! { self, "GraphLabelNaryExpr",
                        LengthMismatch if count == 0 || takes_one != (count == 1) =>
                            "{op:?} has {count} operand(s)";
                    }
                    stack.extend(operand_list.iter().rev());
                }
            }
        }
    }

    pub(super) fn check_graph_table_scan(&mut self, s: &GraphTableScan, input: &IdSet) {
        let is_graph_query = matches!(*s.input_scan, Scan::GraphLinear(_) | Scan::GraphPattern(_));
        report! { self, "GraphTableScan",
            BadGraphReference if s.property_graph.name_path().is_empty() =>
                "property_graph has an empty name path";
            BadGraphReference if !is_graph_query =>
                "input_scan is neither a GraphLinearScan nor a GraphPatternScan";
        }
        let exposed = input.with(s.shape_expr_list.iter().map(|computed| &computed.column));
        self.check_exposed("GraphTableScan", &s.column_list, &exposed);
    }

    pub(super) fn check_graph_call_scan(&mut self, s: &GraphCallScan, scope: &Scope) {
        const NODE: &str = "GraphCallScan";
        let (input, subquery) = (&*s.input_scan, &*s.subquery);
        let is_table =
            matches!(subquery, Scan::GraphTable(table) if table.shape_expr_list.is_empty());
        report! { self, NODE,
            BadGraphReference if s.optional && !matches!(input, Scan::GraphRef(_)) =>
                "OPTIONAL CALL input_scan is not a GraphRefScan";
            BadGraphReference if !is_table && !matches!(subquery, Scan::Tvf(_)) =>
                "subquery is neither a GraphTableScan without a shape_expr_list nor a TvfScan";
        }
        let produced = IdSet::of(input.column_list());
        for KeyColumnRef {
            column,
            is_correlated,
        } in &s.parameter_list
        {
            self.check_type("CorrelatedParameter", column);
            let from_input = produced.contains(column.id);
            let enclosing = scope.visible.contains(column.id) || scope.params.contains(column.id);
            report! { self, "CorrelatedParameter",
                ColumnNotVisible if *is_correlated && from_input =>
                    "correlated column #{} also comes from the call's input scan", column.id;
                ColumnNotVisible if *is_correlated && !enclosing =>
                    "correlated parameter {} is not in the enclosing scope", Named(column);
                ColumnNotVisible if !is_correlated && !from_input =>
                    "column #{} does not come from the call's input scan", column.id;
            }
        }
        for column in subquery.column_list() {
            report! { self, NODE,
                DuplicateColumnId if produced.contains(column.id) =>
                    "input and subquery both expose column {}", Named(column);
            }
        }
        let exposed = produced.with(subquery.column_list());
        self.check_exposed(NODE, &s.column_list, &exposed);
    }

    pub(super) fn check_graph_property(&mut self, access: &GraphGetElementProperty) {
        const NODE: &str = "GraphGetElementProperty";
        let Type::GraphElement(element) = access.expr.ty() else {
            report! { self, NODE,
                TypeMismatch => "input type is {}, not GRAPH_ELEMENT", access.expr.ty();
            }
            return;
        };
        let (name, ty) = (access.property.name(), access.property.ty());
        let declared = element.find_property_type(name);
        report! { self, NODE,
            TypeMismatch if *ty != access.ty =>
                "property `{name}` has type {ty}, but node reports {}", access.ty;
            BadGraphReference if declared.is_none_or(|declared| declared.ty() != ty) =>
                "property `{name}` is absent from the static element type";
        }
    }

    pub(super) fn check_create_property_graph(&mut self, c: &CreatePropertyGraphStmt) {
        report! { self, "CreatePropertyGraphStmt",
            BadGraphReference if c.node_table_list.is_empty() =>
                "a property graph declares no node table";
        }
        let find_property = |name: &str| {
            let mut declarations = c.property_declaration_list.iter();
            declarations.find(|declaration| declaration.name.eq_ignore_case(name))
        };
        for table in c.node_table_list.iter().chain(&c.edge_table_list) {
            for name in &table.label_name_list {
                let mut labels = c.label_list.iter();
                report! { self, "GraphElementTable",
                    BadGraphReference if !labels.any(|label| label.name.eq_ignore_case(name)) =>
                        "label {name} is not in the statement's label_list";
                }
            }
            for definition in &table.property_definition_list {
                let (name, ty) = (&definition.property_declaration_name, definition.expr.ty());
                match find_property(name) {
                    Some(declaration) => report! { self, "GraphPropertyDefinition",
                        TypeMismatch if declaration.ty != *ty =>
                            "{name} is declared {} and defined {ty}", declaration.ty;
                    },
                    None => report! { self, "GraphPropertyDefinition",
                        BadGraphReference =>
                            "{name} is not in the statement's property_declaration_list";
                    },
                }
                if definition.is_measure {
                    self.check_measure(definition, table);
                }
            }
            let references = [&table.source_node_reference, &table.dest_node_reference];
            for reference in references.into_iter().flatten() {
                let name = &reference.node_table_identifier;
                let mut tables = c.node_table_list.iter();
                let Some(table) = tables.find(|table| table.alias == *name) else {
                    report! { self, "GraphNodeTableReference",
                        BadGraphReference => "{name} is not a node table of this graph";
                    }
                    continue;
                };
                let columns = IdSet::of(&table.input_scan.column_list);
                for expr in &reference.node_table_column_list {
                    if let Expr::ColumnRef { column, .. } = expr {
                        report! { self, "GraphNodeTableReference",
                            ColumnNotVisible if !columns.contains(column.id) =>
                                "{} is not a column of {name}", Named(column);
                        }
                    }
                }
            }
        }
        for label in &c.label_list {
            for name in &label.property_declaration_name_list {
                report! { self, "GraphElementLabel",
                    BadGraphReference if find_property(name).is_none() =>
                        "{name} is not in the statement's property_declaration_list";
                }
            }
        }
    }

    fn check_measure(&mut self, measure: &GraphPropertyDefinition, table: &GraphElementTable) {
        report! { self, "GraphPropertyDefinition",
            UnrecordedWrittenSql if measure.sql.is_empty() =>
                "a measure keeps the SQL of its aggregate's argument";
        }
        for expr in measure.expr.descendants().filter_map(Node::as_expr) {
            match expr {
                Expr::CatalogColumnRef { name, ty } => {
                    let mut properties = table.property_definition_list.iter();
                    let is_property = properties.any(|property| {
                        !property.is_measure
                            && property.property_declaration_name.eq_ignore_case(name)
                            && property.expr.ty() == ty
                    });
                    report! { self, "CatalogColumnRef",
                        BadGraphReference if !is_property =>
                            "{name} does not name a scalar property of this element table with \
                             type {ty}";
                    }
                }
                Expr::ColumnRef { .. } => report! { self, "GraphPropertyDefinition",
                    BadGraphReference => "a measure cannot refer directly to a source scan column";
                },
                _ => {}
            }
        }
    }
}

fn element_kind(ty: &Type) -> Option<GraphElementKind> {
    match ty {
        Type::GraphElement(element) => Some(element.element_kind()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::catalog::{Column, GraphElementTable, GraphPropertyDeclaration, SimpleTable};
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{ViolationKind, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{
        ComputedColumn, Expr, GraphLabelExpr, GraphPathScan, ProjectScan, QueryStmt,
        ResolvedColumn, Scan, Statement,
    };
    use crate::types::{GraphElementKind, Type};
    use std::sync::Arc;

    fn graph_element_column(id: usize, kind: GraphElementKind) -> ResolvedColumn {
        ResolvedColumn::new(
            id,
            "$graph",
            if kind == GraphElementKind::Node {
                "node"
            } else {
                "edge"
            },
            Type::GraphElement(Arc::new(crate::types::GraphElementType::new(
                ["catalog", "graph"],
                kind,
                Vec::new(),
            ))),
        )
    }

    fn graph_node_scan(
        column_list: Vec<ResolvedColumn>,
        target_element_table_list: Vec<Arc<crate::catalog::GraphNodeTable>>,
    ) -> Scan {
        Scan::GraphNode(Box::new(crate::resolved::GraphNodeScan {
            filter_expr: None,
            hint_list: Vec::new(),
            label_expr: GraphLabelExpr::Wildcard {
                parse_location: None,
            },
            target_element_table_list,
            column_list,
        }))
    }

    fn graph_element_table_statement() -> (Statement, [Arc<crate::catalog::GraphNodeTable>; 2]) {
        let table = |name: &str| {
            let input: Arc<dyn crate::catalog::Table> = Arc::new(SimpleTable::new(
                format!("{name}_input"),
                vec![Column::new("id", Type::Int64)],
            ));
            Arc::new(crate::catalog::GraphNodeTable::new(GraphElementTable::new(
                name,
                ["catalog", "graph"],
                input,
                vec![0],
                Vec::new(),
                Vec::new(),
            )))
        };
        let alpha = table("aLPHA");
        let beta = table("BETA");
        let ty = Type::GraphElement(Arc::new(
            crate::types::GraphElementType::new_with_element_tables(
                ["catalog", "graph"],
                GraphElementKind::Node,
                ["Alpha", "beta"],
                Vec::new(),
            ),
        ));
        let node = ResolvedColumn::new(1, "$graph", "node", ty);
        let stmt = query_of(
            "node",
            node.clone(),
            graph_node_scan(vec![node], vec![Arc::clone(&beta), Arc::clone(&alpha)]),
            false,
        );
        (stmt, [alpha, beta])
    }

    #[test]
    fn graph_element_scan_requires_one_column_of_its_own_kind() {
        let node = graph_element_column(1, GraphElementKind::Node);
        let mut stmt = query_of(
            "n",
            node.clone(),
            graph_node_scan(vec![node], Vec::new()),
            false,
        );
        assert_eq!(validate(&stmt), Vec::new());
        perturb(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::GraphNode(scan)) => {
                scan.column_list[0] = graph_element_column(1, GraphElementKind::Edge);
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::TypeMismatch));
    }

    #[test]
    fn graph_element_table_names_fold_case_but_reject_duplicate_targets() {
        let (stmt, _) = graph_element_table_statement();
        assert_eq!(validate(&stmt), Vec::new());

        let (mut stmt, [alpha, _]) = graph_element_table_statement();
        let Statement::Query(QueryStmt {
            query: Scan::GraphNode(scan),
            ..
        }) = &mut stmt
        else {
            unreachable!("the fixture contains a graph node scan")
        };
        scan.target_element_table_list = vec![Arc::clone(&alpha), Arc::clone(&alpha)];
        assert_eq!(kinds(&stmt), vec![ViolationKind::BadGraphReference]);
    }

    #[test]
    fn graph_path_head_and_tail_are_the_input_endpoints() {
        let node = graph_element_column(1, GraphElementKind::Node);
        let path_scan = Scan::GraphPath(Box::new(GraphPathScan {
            input_scan_list: vec![graph_node_scan(vec![node.clone()], Vec::new())],
            filter_expr: None,
            path: None,
            head: node.clone(),
            tail: node.clone(),
            path_hint_list: Vec::new(),
            quantifier: None,
            group_variable_list: Vec::new(),
            path_mode: None,
            search_prefix: None,
            path_cost: None,
            column_list: vec![node.clone()],
        }));
        let mut stmt = query_of("n", node, path_scan, false);
        assert_eq!(validate(&stmt), Vec::new());
        perturb(&mut stmt, |node| match node {
            NodeMut::Scan(Scan::GraphPath(scan)) => {
                scan.tail.id = NOWHERE;
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::ColumnNotProduced));
    }

    #[test]
    fn graph_property_access_keeps_catalog_declaration_and_result_type_in_step() {
        let declaration = Arc::new(GraphPropertyDeclaration::new("id", Type::Int64));
        let element_type = Type::GraphElement(Arc::new(crate::types::GraphElementType::new(
            ["catalog", "graph"],
            GraphElementKind::Node,
            vec![crate::types::GraphPropertyType::new("id", Type::Int64)],
        )));
        let node = ResolvedColumn::new(1, "$graph", "node", element_type);
        let property = ResolvedColumn::new(2, "$graph", "id", Type::Int64);
        let project = Scan::Project(ProjectScan {
            hint_list: Vec::new(),
            is_ordered: false,
            input: crate::resolved::ScanSpine::new(graph_node_scan(vec![node.clone()], Vec::new())),
            exprs: vec![ComputedColumn {
                column: property.clone(),
                expr: Expr::GraphGetElementProperty(Box::new(
                    crate::resolved::GraphGetElementProperty {
                        expr: Box::new(Expr::local_column_ref(node)),
                        property: declaration,
                        ty: Type::Int64,
                    },
                )),
            }],
            column_list: vec![property.clone()],
            node_source: None,
        });
        let mut stmt = query_of("id", property, project, false);
        assert_eq!(validate(&stmt), Vec::new());
        perturb(&mut stmt, |node| match node {
            NodeMut::Expr(Expr::GraphGetElementProperty(property)) => {
                property.ty = Type::String;
                true
            }
            _ => false,
        });
        assert!(kinds(&stmt).contains(&ViolationKind::TypeMismatch));
    }
}
