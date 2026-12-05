use super::{IdSet, Named, Validator, ViolationKind};
use crate::ascii::{CaseInsensitiveName, same_names};
use crate::catalog::InstalledGraphElementTable;
use crate::resolved::{
    GraphCallScan, GraphLabel, GraphLabelExpr, GraphLabelLogicalOp, GraphPathScan, GraphRefScan,
    ResolvedColumn, Scan,
};
use crate::types::{GraphElementKind, Type};
use std::rc::Rc;

impl Validator<'_> {
    pub(super) fn check_graph_pattern_scan(
        &mut self,
        s: &crate::resolved::GraphPatternScan,
    ) -> Option<Rc<IdSet>> {
        self.report_if(
            s.input_scan_list.is_empty(),
            ViolationKind::LengthMismatch,
            "GraphPatternScan",
            || "input_scan_list is empty",
        );
        for input in &s.input_scan_list {
            self.report_if(
                !matches!(input, Scan::GraphPath(_)),
                ViolationKind::BadGraphReference,
                "GraphPatternScan",
                || "input_scan_list contains a non-GraphPathScan",
            );
        }
        self.report_if(
            s.optional && s.input_scan.is_none(),
            ViolationKind::BadGraphReference,
            "GraphPatternScan",
            || "OPTIONAL MATCH has no input_scan",
        );
        if let Some(input) = &s.input_scan
            && !matches!(&**input, Scan::SingleRow | Scan::GraphRef(_))
        {
            self.report(
                ViolationKind::BadGraphReference,
                "GraphPatternScan",
                "resolved input_scan is neither SingleRowScan nor GraphRefScan",
            );
        }
        let visible = IdSet::of(
            s.input_scan_list
                .iter()
                .flat_map(Scan::column_list)
                .chain(
                    s.input_scan
                        .iter()
                        .flat_map(|scan| scan.column_list().iter()),
                )
                .map(|column| column.id),
        );
        self.check_exposed("GraphPatternScan", &s.column_list, &visible);
        Some(Rc::new(visible))
    }

    pub(super) fn check_graph_reference(
        &mut self,
        reference: &GraphRefScan,
        input: Option<&[ResolvedColumn]>,
    ) {
        let Some(previous) = input else {
            self.report(
                ViolationKind::BadGraphReference,
                "GraphRefScan",
                "appears without a preceding operator in an enclosing GraphLinearScan",
            );
            return;
        };
        for column in &reference.column_list {
            match previous.iter().find(|candidate| candidate.id == column.id) {
                None => self.report(
                    ViolationKind::BadGraphReference,
                    "GraphRefScan",
                    format!(
                        "column {} is not produced by the preceding operator",
                        Named(column),
                    ),
                ),
                Some(expected) if expected.ty != column.ty => self.report(
                    ViolationKind::InconsistentColumnType,
                    "GraphRefScan",
                    format!(
                        "column #{} has type {} where the preceding operator has {}",
                        column.id,
                        column.ty.debug_string(),
                        expected.ty.debug_string(),
                    ),
                ),
                Some(_) => {}
            }
        }
    }

    pub(super) fn check_graph_path_scan(&mut self, s: &GraphPathScan) -> Option<Rc<IdSet>> {
        self.check_hint_list("GraphPathScan", &s.path_hint_list);
        self.report_if(
            s.input_scan_list.is_empty(),
            ViolationKind::LengthMismatch,
            "GraphPathScan",
            || "input_scan_list is empty",
        );
        for input in &s.input_scan_list {
            if !matches!(
                input,
                Scan::GraphNode(_) | Scan::GraphEdge(_) | Scan::GraphPath(_)
            ) {
                self.report(
                    ViolationKind::BadGraphReference,
                    "GraphPathScan",
                    "input_scan_list contains a scan outside GraphPathScanBase",
                );
            }
        }
        self.check_graph_node_column("GraphPathScan.head", &s.head);
        self.check_graph_node_column("GraphPathScan.tail", &s.tail);
        let visible = IdSet::of(
            s.input_scan_list
                .iter()
                .flat_map(Scan::column_list)
                .map(|column| column.id),
        );
        if let Some(quantifier) = &s.quantifier {
            self.report_if(
                quantifier.lower_bound.ty() != &Type::Int64,
                ViolationKind::TypeMismatch,
                "GraphPathPatternQuantifier",
                || "lower_bound is not INT64",
            );
            if let Some(upper) = &quantifier.upper_bound
                && upper.ty() != &Type::Int64
            {
                self.report(
                    ViolationKind::TypeMismatch,
                    "GraphPathPatternQuantifier",
                    "upper_bound is not INT64",
                );
            }
            self.report_if(
                s.group_variable_list.is_empty(),
                ViolationKind::LengthMismatch,
                "GraphPathScan",
                || "quantifier has no group variables",
            );
            self.report_if(
                s.column_list.first() != Some(&s.head),
                ViolationKind::ColumnNotProduced,
                "GraphPathScan",
                || "quantified path head is not its first output column",
            );
        } else if !s.group_variable_list.is_empty() {
            self.report(
                ViolationKind::LengthMismatch,
                "GraphPathScan",
                "group variables exist without a quantifier",
            );
        } else {
            if s.input_scan_list
                .first()
                .and_then(|scan| scan.column_list().first())
                != Some(&s.head)
            {
                self.report(
                    ViolationKind::ColumnNotProduced,
                    "GraphPathScan",
                    "unquantified path head is not its first input element",
                );
            }
            let expected_tail = s.input_scan_list.last().and_then(|scan| {
                scan.column_list()
                    .iter()
                    .rev()
                    .find(|column| matches!(column.ty, Type::GraphElement(_)))
            });
            self.report_if(
                expected_tail != Some(&s.tail),
                ViolationKind::ColumnNotProduced,
                "GraphPathScan",
                || "unquantified path tail is not its final input element",
            );
        }
        for variable in &s.group_variable_list {
            if !visible.contains(variable.element.id) {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "GraphMakeArrayVariable",
                    format!(
                        "element column #{} is not produced by a path input",
                        variable.element.id
                    ),
                );
            }
            match &variable.array.ty {
                Type::Array(element) if **element == variable.element.ty => {}
                _ => self.report(
                    ViolationKind::TypeMismatch,
                    "GraphMakeArrayVariable",
                    "array column does not wrap the element column's type",
                ),
            }
        }
        if let Some(path) = &s.path {
            self.report_if(
                !matches!(path.ty, Type::GraphPath(_)),
                ViolationKind::TypeMismatch,
                "GraphPathScan",
                || "named path column does not have graph path type",
            );
            self.report_if(
                s.column_list.last() != Some(path),
                ViolationKind::ColumnNotProduced,
                "GraphPathScan",
                || "named path column is not the final output column",
            );
        }
        if let Some(search) = &s.search_prefix
            && let Some(count) = &search.path_count
            && count.ty() != &Type::Int64
        {
            self.report(
                ViolationKind::TypeMismatch,
                "GraphPathSearchPrefix",
                "path_count is not INT64",
            );
        }
        if let Some(cost) = &s.path_cost
            && !cost.cost_supertype.is_numeric()
        {
            self.report(
                ViolationKind::TypeMismatch,
                "GraphPathCost",
                "cost_supertype is not numerical",
            );
        }
        let produced = IdSet::of(
            s.input_scan_list
                .iter()
                .flat_map(Scan::column_list)
                .chain(s.path.iter())
                .chain(s.group_variable_list.iter().map(|variable| &variable.array))
                .chain(std::iter::once(&s.head))
                .chain(std::iter::once(&s.tail))
                .map(|column| column.id),
        );
        self.check_exposed("GraphPathScan", &s.column_list, &produced);
        Some(Rc::new(visible))
    }

    pub(super) fn check_graph_edge_scan(
        &mut self,
        s: &crate::resolved::GraphEdgeScan,
    ) -> Option<Rc<IdSet>> {
        self.check_hint_list("GraphEdgeScan", &s.lhs_hint_list);
        self.check_hint_list("GraphEdgeScan", &s.rhs_hint_list);
        if let Some(cost) = &s.cost_expr
            && !cost.ty().is_numeric()
        {
            self.report(
                ViolationKind::TypeMismatch,
                "GraphEdgeScan",
                format!(
                    "cost expression has non-numerical type {}",
                    cost.ty().debug_string()
                ),
            );
        }
        self.check_graph_element_scan(
            "GraphEdgeScan",
            &s.column_list,
            &s.label_expr,
            s.target_element_table_list
                .iter()
                .map(|table| table.element()),
            GraphElementKind::Edge,
        );
        Some(Rc::new(IdSet::from_columns(&s.column_list)))
    }

    pub(super) fn check_graph_element_scan<'a>(
        &mut self,
        node: &'static str,
        column_list: &[ResolvedColumn],
        label_expr: &GraphLabelExpr,
        target_element_table_list: impl Iterator<Item = &'a InstalledGraphElementTable> + Clone,
        expected_kind: GraphElementKind,
    ) {
        if column_list.len() != 1 {
            self.report(
                ViolationKind::LengthMismatch,
                node,
                format!(
                    "column_list has {} columns, expected exactly one",
                    column_list.len()
                ),
            );
        } else {
            self.check_type(node, &column_list[0]);
            match &column_list[0].ty {
                Type::GraphElement(element) if element.element_kind() == expected_kind => {}
                Type::GraphElement(element) => self.report(
                    ViolationKind::TypeMismatch,
                    node,
                    format!(
                        "output is {:?}, expected {expected_kind:?}",
                        element.element_kind()
                    ),
                ),
                other => self.report(
                    ViolationKind::TypeMismatch,
                    node,
                    format!(
                        "output has type {}, not GRAPH_ELEMENT",
                        other.debug_string()
                    ),
                ),
            }
        }
        self.check_graph_label_expr(label_expr);
        if let Some(Type::GraphElement(element)) = column_list.first().map(|column| &column.ty) {
            if !same_element_table_names(
                element.element_table_names(),
                target_element_table_list
                    .clone()
                    .map(InstalledGraphElementTable::name),
            ) {
                self.report(
                    ViolationKind::BadGraphReference,
                    node,
                    "element type tables do not match target_element_table_list",
                );
            }
            for table in target_element_table_list {
                if !same_names(element.graph_reference(), table.property_graph_name_path()) {
                    self.report(
                        ViolationKind::BadGraphReference,
                        node,
                        format!(
                            "target table {} belongs to a different property graph",
                            table.full_name()
                        ),
                    );
                }
            }
        }
    }

    fn check_graph_node_column(&mut self, node: &'static str, column: &ResolvedColumn) {
        self.check_type(node, column);
        if !matches!(
            &column.ty,
            Type::GraphElement(element) if element.element_kind() == GraphElementKind::Node
        ) {
            self.report(
                ViolationKind::TypeMismatch,
                node,
                "column is not a graph node",
            );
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
                    self.report_if(
                        label.is_none() && label_name.is_none(),
                        ViolationKind::BadGraphReference,
                        "GraphLabel",
                        || "neither static label nor dynamic label_name is set",
                    );
                    if let Some(name) = label_name
                        && name.ty() != &Type::String
                    {
                        self.report(
                            ViolationKind::TypeMismatch,
                            "GraphLabel",
                            "label_name is not STRING",
                        );
                    }
                }
                GraphLabelExpr::Nary {
                    op, operand_list, ..
                } => {
                    let valid = match op {
                        GraphLabelLogicalOp::Not => operand_list.len() == 1,
                        GraphLabelLogicalOp::And | GraphLabelLogicalOp::Or => {
                            operand_list.len() > 1
                        }
                    };
                    self.report_if(
                        !valid,
                        ViolationKind::LengthMismatch,
                        "GraphLabelNaryExpr",
                        || format!("{op:?} has {} operand(s)", operand_list.len()),
                    );
                    stack.extend(operand_list.iter().rev());
                }
            }
        }
    }

    pub(super) fn check_graph_table_scan(
        &mut self,
        s: &crate::resolved::GraphTableScan,
    ) -> Option<Rc<IdSet>> {
        self.report_if(
            s.property_graph.name_path().is_empty(),
            ViolationKind::BadGraphReference,
            "GraphTableScan",
            || "property_graph has an empty name path",
        );
        self.report_if(
            !matches!(&*s.input_scan, Scan::GraphLinear(_) | Scan::GraphPattern(_)),
            ViolationKind::BadGraphReference,
            "GraphTableScan",
            || "input_scan is neither a GraphLinearScan nor a GraphPatternScan",
        );
        let visible = Rc::new(IdSet::from_columns(s.input_scan.column_list()));
        let exposed = IdSet::of(
            s.input_scan
                .column_list()
                .iter()
                .chain(s.shape_expr_list.iter().map(|cc| &cc.column))
                .map(|column| column.id),
        );
        self.check_exposed("GraphTableScan", &s.column_list, &exposed);
        Some(visible)
    }

    pub(super) fn check_graph_call_scan(&mut self, s: &GraphCallScan) {
        self.report_if(
            s.optional && !matches!(&*s.input_scan, Scan::GraphRef(_)),
            ViolationKind::BadGraphReference,
            "GraphCallScan",
            || "OPTIONAL CALL input_scan is not a GraphRefScan",
        );
        self.report_if(
            !matches!(&*s.subquery, Scan::GraphTable(_) | Scan::Tvf(_)),
            ViolationKind::BadGraphReference,
            "GraphCallScan",
            || "subquery is neither a GraphTableScan nor a TvfScan",
        );
        if let Scan::GraphTable(table) = &*s.subquery
            && !table.shape_expr_list.is_empty()
        {
            self.report(
                ViolationKind::BadGraphReference,
                "GraphCallScan",
                "graph-table subquery has a non-empty shape_expr_list",
            );
        }

        let left = IdSet::from_columns(s.input_scan.column_list());
        let right = IdSet::from_columns(s.subquery.column_list());
        for parameter in &s.parameter_list {
            self.check_type("CorrelatedParameter", &parameter.column);
            let on_left = left.contains(parameter.column.id);
            if on_left == parameter.is_correlated {
                self.report(
                    ViolationKind::ColumnNotVisible,
                    "CorrelatedParameter",
                    if parameter.is_correlated {
                        format!(
                            "correlated column #{} also comes from the call's input scan",
                            parameter.column.id
                        )
                    } else {
                        format!(
                            "column #{} does not come from the call's input scan",
                            parameter.column.id
                        )
                    },
                );
            }
        }
        for column in s.input_scan.column_list() {
            self.report_if(
                right.contains(column.id),
                ViolationKind::DuplicateColumnId,
                "GraphCallScan",
                || format!("input and subquery both expose column {}", Named(column)),
            );
        }
        let exposed = IdSet::union_of(s.input_scan.column_list(), s.subquery.column_list());
        self.check_exposed("GraphCallScan", &s.column_list, &exposed);
    }

    pub(super) fn check_graph_get_element_property(
        &mut self,
        property: &crate::resolved::GraphGetElementProperty,
    ) {
        let Type::GraphElement(element_type) = property.expr.ty() else {
            self.report(
                ViolationKind::TypeMismatch,
                "GraphGetElementProperty",
                format!(
                    "input type is {}, not GRAPH_ELEMENT",
                    property.expr.ty().debug_string()
                ),
            );
            return;
        };
        let declaration = &property.property;
        if declaration.ty() != &property.ty {
            self.report(
                ViolationKind::TypeMismatch,
                "GraphGetElementProperty",
                format!(
                    "property `{}` has type {}, but node reports {}",
                    declaration.name(),
                    declaration.ty().debug_string(),
                    property.ty.debug_string()
                ),
            );
        }
        if !element_type
            .find_property_type(declaration.name())
            .is_some_and(|declared| declared.ty() == declaration.ty())
        {
            self.report(
                ViolationKind::BadGraphReference,
                "GraphGetElementProperty",
                format!(
                    "property `{}` is absent from the static element type",
                    declaration.name()
                ),
            );
        }
    }
}

fn same_element_table_names<'a>(
    retained: &[String],
    targets: impl IntoIterator<Item = &'a str>,
) -> bool {
    let mut targets: Vec<_> = targets.into_iter().collect();
    targets.sort_unstable_by_key(|target| CaseInsensitiveName(target));
    same_names(retained, targets)
}

#[cfg(test)]
mod tests {
    use super::same_element_table_names;
    use crate::catalog::{
        Column, InstalledGraphElementTable, InstalledGraphPropertyDeclaration, SimpleTable,
    };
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
            Arc::new(crate::catalog::GraphNodeTable::new(
                InstalledGraphElementTable::new(
                    name,
                    ["catalog", "graph"],
                    input,
                    vec![0],
                    Vec::new(),
                    Vec::new(),
                ),
            ))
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
    fn element_table_name_comparison_consumes_each_target_once() {
        let retained = vec!["Alpha".to_string(), "alpha".to_string()];
        assert!(!same_element_table_names(&retained, ["ALPHA", "Beta"]));
        assert!(same_element_table_names(&retained, ["alpha", "ALPHA"]));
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
        let declaration = Arc::new(InstalledGraphPropertyDeclaration::new("id", Type::Int64));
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
