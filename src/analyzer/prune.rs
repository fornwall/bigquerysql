use crate::resolved as r;
use crate::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};
use std::hash::{BuildHasherDefault, Hasher};

pub(crate) type ColumnIdSet = std::collections::HashSet<usize, BuildColumnIdHasher>;

pub(crate) type BuildColumnIdHasher = BuildHasherDefault<ColumnIdHasher>;

#[derive(Default)]
pub(crate) struct ColumnIdHasher(u64);

impl Hasher for ColumnIdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write_usize(&mut self, n: usize) {
        self.0 = (n as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
}

pub(super) fn prune(stmt: &mut r::Statement, mut referenced: ColumnIdSet) {
    referenced_column_ids(stmt.as_node(), &mut referenced);
    let mut shared_columns = r::ColumnPruner::default();
    stmt.for_each_node_mut(|node| match node {
        NodeMut::Scan(scan) => prune_scan(scan, &referenced, &mut shared_columns),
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
        if a_grouping_set_repeats_its_scans_group_by_keys_rather_than_reading_them(node) {
            walk.skip_children();
            continue;
        }
        columns.clear();
        node.referenced_columns(&mut columns);
        out.extend(columns.iter().map(|column| column.id));
    }
}

fn a_grouping_set_repeats_its_scans_group_by_keys_rather_than_reading_them(node: Node<'_>) -> bool {
    matches!(node, Node::GroupingSet(_))
}

fn prune_scan(scan: &mut r::Scan, referenced: &ColumnIdSet, shared_columns: &mut r::ColumnPruner) {
    if let r::Scan::Pivot(pivot) = scan {
        pivot
            .pivot_column_list
            .retain(|column| referenced.contains(&column.column.id));
    }
    match scan.column_lists_mut() {
        r::ColumnLists::Absent => {}
        r::ColumnLists::Shared(columns) => {
            shared_columns.retain(columns, |c| referenced.contains(&c.id));
        }
        r::ColumnLists::Plain(columns) => columns.retain(|c| referenced.contains(&c.id)),
        r::ColumnLists::Indexed(columns, indexes) => {
            prune_indexed(columns, indexes, referenced);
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
