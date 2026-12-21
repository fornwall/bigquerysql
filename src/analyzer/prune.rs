use crate::hash::FastSet;
use crate::resolved as r;
use crate::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};

pub(crate) type ColumnIdSet = FastSet<usize>;

pub(super) fn prune<T: Visitable + VisitableMut>(root: &mut T, mut referenced: ColumnIdSet) {
    referenced_column_ids(root.as_node(), &mut referenced);
    let mut shared_columns = r::ColumnPruner::default();
    root.for_each_node_mut(|node| match node {
        NodeMut::Scan(scan) => {
            scan.clear_unused_input_order();
            prune_scan(scan, &referenced, &mut shared_columns);
        }
        NodeMut::SetOperationItem(item) => match &mut *item.scan {
            r::Scan::GraphLinear(graph) => {
                if let Some(result) = graph.scan_list.last_mut() {
                    result.clear_is_ordered();
                }
            }
            scan => scan.clear_is_ordered(),
        },
        NodeMut::TvfArgument(r::TvfArgument::Relation(relation)) => {
            relation.scan.clear_is_ordered();
        }
        NodeMut::Expr(r::Expr::SubqueryExpr(expr))
            if expr.subquery_type != r::SubqueryType::Array =>
        {
            expr.subquery.clear_is_ordered();
        }
        NodeMut::TableScan(t) => {
            prune_indexed(&mut t.column_list, &mut t.column_index_list, &referenced);
        }
        _ => {}
    });
}

pub(crate) fn referenced_column_ids(root: Node<'_>, out: &mut ColumnIdSet) {
    let mut columns = Vec::new();
    let mut walk = root.descendants();
    while let Some(node) = walk.next() {
        if grouping_set_repeats_group_by_keys(node) {
            walk.skip_children();
            continue;
        }
        columns.clear();
        node.referenced_columns(&mut columns);
        out.extend(columns.iter().map(|column| column.id));
    }
}

fn grouping_set_repeats_group_by_keys(node: Node<'_>) -> bool {
    matches!(node, Node::GroupingSet(_))
}

fn prune_scan(scan: &mut r::Scan, referenced: &ColumnIdSet, shared_columns: &mut r::ColumnPruner) {
    match scan {
        r::Scan::Table(scan) => {
            prune_indexed(
                &mut scan.column_list,
                &mut scan.column_index_list,
                referenced,
            );
        }
        r::Scan::Tvf(scan) => {
            prune_indexed(
                &mut scan.column_list,
                &mut scan.column_index_list,
                referenced,
            );
        }
        r::Scan::Join(scan) => {
            shared_columns.retain(&mut scan.column_list, |c| referenced.contains(&c.id));
        }
        _ => {
            if let r::Scan::Pivot(pivot) = scan {
                let pivoted = &mut pivot.pivot_column_list;
                pivoted.retain(|pivoted| referenced.contains(&pivoted.column.id));
            }
            if let Some(columns) = scan.column_list_mut() {
                columns.retain(|c| referenced.contains(&c.id));
            }
        }
    }
}

fn prune_indexed(
    column_list: &mut Vec<r::ResolvedColumn>,
    column_index_list: &mut Vec<usize>,
    referenced: &ColumnIdSet,
) {
    debug_assert_eq!(
        column_list.len(),
        column_index_list.len(),
        "an indexed scan's two lists must have the same length \
         (validator.cc:2300-2309, :4108-4111)"
    );
    let mut kept = 0;
    for i in 0..column_list.len() {
        if referenced.contains(&column_list[i].id) {
            column_list.swap(kept, i);
            column_index_list.swap(kept, i);
            kept += 1;
        }
    }
    column_list.truncate(kept);
    column_index_list.truncate(kept);
}
