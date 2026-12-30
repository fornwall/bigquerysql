use crate::bigquery::post_resolver::Contents;
use crate::resolved as r;
use crate::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};

/// A set of column ids, which are dense since a statement numbers its columns from one: a bit each.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ColumnIdSet(Vec<u64>);

impl ColumnIdSet {
    /// Adds `id` and returns whether it was missing.
    pub(crate) fn insert(&mut self, id: usize) -> bool {
        let (word, bit) = (id / 64, 1 << (id % 64));
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        let added = self.0[word] & bit == 0;
        self.0[word] |= bit;
        added
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn contains(&self, id: usize) -> bool {
        (self.0.get(id / 64)).is_some_and(|word| word & (1 << (id % 64)) != 0)
    }

    pub(crate) fn intersects(&self, other: &Self) -> bool {
        let mut words = self.0.iter().zip(&other.0);
        words.any(|(word, other)| word & other != 0)
    }
}

impl Extend<usize> for ColumnIdSet {
    fn extend<T: IntoIterator<Item = usize>>(&mut self, ids: T) {
        for id in ids {
            self.insert(id);
        }
    }
}

impl<'a> Extend<&'a r::ResolvedColumn> for ColumnIdSet {
    fn extend<T: IntoIterator<Item = &'a r::ResolvedColumn>>(&mut self, columns: T) {
        self.extend(columns.into_iter().map(|column| column.id));
    }
}

impl<T> FromIterator<T> for ColumnIdSet
where
    Self: Extend<T>,
{
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut set = Self::default();
        set.extend(items);
        set
    }
}

/// Drops the columns of the scans in `statement` that neither it nor `referenced` reads, and
/// returns what the statement holds.
pub(super) fn prune(statement: &mut r::Statement, mut referenced: ColumnIdSet) -> Contents {
    let mut contents = Contents::default();
    let read = (statement.as_node()).columns_read(|node| contents.observe(node));
    referenced.extend(read);
    let mut nodes = Vec::with_capacity(16);
    nodes.push(statement.as_node_mut());
    while let Some(mut node) = nodes.pop() {
        match &mut node {
            NodeMut::Scan(r::Scan::Table(table)) => prune_table(table, &referenced),
            NodeMut::TableScan(table) => prune_table(table, &referenced),
            NodeMut::Scan(scan) => prune_scan(scan, &referenced),
            // Only a subquery has a scan below an expression.
            NodeMut::Expr(_) if !contents.subquery => continue,
            _ => {}
        }
        node.children(&mut nodes);
    }
    contents
}

pub(crate) fn referenced_column_ids(root: Node<'_>, out: &mut ColumnIdSet) {
    out.extend(root.columns_read(|_| {}));
}

fn prune_table(table: &mut r::TableScan, referenced: &ColumnIdSet) {
    prune_indexed(
        &mut table.column_list,
        &mut table.column_index_list,
        referenced,
    );
}

fn prune_scan(scan: &mut r::Scan, referenced: &ColumnIdSet) {
    if let r::Scan::Tvf(tvf) = scan {
        return prune_indexed(&mut tvf.column_list, &mut tvf.column_index_list, referenced);
    }
    let is_kept = |column: &r::ResolvedColumn| referenced.contains(column.id);
    if let r::Scan::Pivot(pivot) = scan {
        pivot
            .pivot_column_list
            .retain(|pivoted| is_kept(&pivoted.column));
    }
    if let Some(columns) = scan.column_list_mut() {
        columns.retain(is_kept);
    }
    if let r::Scan::Join(join) = scan
        && let r::Scan::Join(left) = &mut *join.left
    {
        let right = join.right.column_list().iter();
        let right = right.filter(|column| is_kept(column)).count();
        left.column_list = join.column_list[..join.column_list.len() - right].to_vec();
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
        if referenced.contains(column_list[i].id) {
            column_list.swap(kept, i);
            column_index_list.swap(kept, i);
            kept += 1;
        }
    }
    column_list.truncate(kept);
    column_index_list.truncate(kept);
}
