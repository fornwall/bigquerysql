use super::{ResolvedColumn, Scan};
use crate::hash::FastMap;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

const FLAT_COLUMN_LIMIT: usize = 64;

/// An ordered column schema whose large concatenated inputs share their storage.
#[derive(Clone)]
pub struct SharedColumns(Storage);

#[derive(Clone)]
enum Storage {
    Flat(Vec<ResolvedColumn>),
    Shared(Arc<ColumnTree>),
}

struct ColumnTree {
    len: usize,
    parts: Parts,
    /// The columns of a concatenation that something has read: the slice it shares with the
    /// concatenations around it, and where its columns start in it.
    flat: OnceLock<(Arc<[ResolvedColumn]>, usize)>,
}

enum Parts {
    Leaf(Vec<ResolvedColumn>),
    Concat(Arc<ColumnTree>, Arc<ColumnTree>),
}

impl ColumnTree {
    fn new(len: usize, parts: Parts) -> Arc<Self> {
        Arc::new(Self {
            len,
            parts,
            flat: OnceLock::new(),
        })
    }

    fn leaf(columns: Vec<ResolvedColumn>) -> Arc<Self> {
        Self::new(columns.len(), Parts::Leaf(columns))
    }

    fn concat(left: Arc<Self>, right: Arc<Self>) -> Arc<Self> {
        Self::new(left.len + right.len, Parts::Concat(left, right))
    }

    fn columns(&self) -> &[ResolvedColumn] {
        if let Parts::Leaf(columns) = &self.parts {
            return columns;
        }
        let (columns, start) = self.flat.get_or_init(|| {
            let mut columns = Vec::with_capacity(self.len);
            let mut concats = Vec::new();
            let mut pending = vec![self];
            while let Some(tree) = pending.pop() {
                match &tree.parts {
                    Parts::Leaf(leaf) => columns.extend_from_slice(leaf),
                    Parts::Concat(left, right) => {
                        concats.push((tree, columns.len()));
                        pending.extend([&**right, &**left]);
                    }
                }
            }
            let columns: Arc<[ResolvedColumn]> = columns.into();
            for (tree, start) in &concats[1..] {
                let _ = tree.flat.set((Arc::clone(&columns), *start));
            }
            (columns, 0)
        });
        &columns[*start..start + self.len]
    }
}

impl Drop for ColumnTree {
    /// Drops the trees below in a loop: a chain of joins is as deep as it is long.
    fn drop(&mut self) {
        let take = |parts: &mut Parts| std::mem::replace(parts, Parts::Leaf(Vec::new()));
        let mut pending = Vec::new();
        let mut parts = take(&mut self.parts);
        loop {
            if let Parts::Concat(left, right) = parts {
                pending.extend([left, right].into_iter().filter_map(Arc::into_inner));
            }
            let Some(mut tree) = pending.pop() else {
                return;
            };
            parts = take(&mut tree.parts);
        }
    }
}

impl SharedColumns {
    pub(crate) fn join(left: &Scan, right: &Scan) -> Self {
        let len = |scan: &Scan| match scan {
            Scan::Join(join) => join.column_list.len(),
            _ => scan.column_list().len(),
        };
        if len(left) + len(right) <= FLAT_COLUMN_LIMIT {
            return [left.column_list(), right.column_list()].concat().into();
        }
        let columns = |scan: &Scan| match scan {
            Scan::Join(join) => join.column_list.clone(),
            _ => scan.column_list().to_vec().into(),
        };
        Self::concat(columns(left), columns(right))
    }

    fn concat(left: Self, right: Self) -> Self {
        if left.is_empty() {
            return right;
        }
        if right.is_empty() {
            return left;
        }
        let tree = |columns: Self| match columns.0 {
            Storage::Flat(columns) => ColumnTree::leaf(columns),
            Storage::Shared(tree) => tree,
        };
        Self(Storage::Shared(ColumnTree::concat(tree(left), tree(right))))
    }

    /// The number of columns.
    pub fn len(&self) -> usize {
        match &self.0 {
            Storage::Flat(columns) => columns.len(),
            Storage::Shared(tree) => tree.len,
        }
    }

    /// Whether there are no columns.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn make_mut(&mut self) -> &mut Vec<ResolvedColumn> {
        if let Storage::Shared(tree) = &self.0 {
            *self = tree.columns().to_vec().into();
        }
        let Storage::Flat(columns) = &mut self.0 else {
            unreachable!("mutable schemas are flat")
        };
        columns
    }
}

impl From<Vec<ResolvedColumn>> for SharedColumns {
    fn from(columns: Vec<ResolvedColumn>) -> Self {
        Self(Storage::Flat(columns))
    }
}

impl Default for SharedColumns {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl Deref for SharedColumns {
    type Target = [ResolvedColumn];

    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Storage::Flat(columns) => columns,
            Storage::Shared(tree) => tree.columns(),
        }
    }
}

impl std::fmt::Debug for SharedColumns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl PartialEq for SharedColumns {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

/// Prunes the columns of a statement's joins, each shared tree once.
#[derive(Default)]
pub(crate) struct ColumnPruner {
    /// Each pruned tree and what is left of it. Holding the tree keeps its address, the key,
    /// from being used again.
    pruned: FastMap<usize, (Arc<ColumnTree>, Option<Arc<ColumnTree>>)>,
}

impl ColumnPruner {
    pub(crate) fn retain(
        &mut self,
        columns: &mut SharedColumns,
        keep: impl Fn(&ResolvedColumn) -> bool,
    ) {
        let root = match &mut columns.0 {
            Storage::Flat(columns) => return columns.retain(keep),
            Storage::Shared(root) => Arc::clone(root),
        };
        let key = |tree: &Arc<ColumnTree>| Arc::as_ptr(tree).addr();
        let mut pending = vec![(Arc::clone(&root), false)];
        while let Some((tree, are_parts_pruned)) = pending.pop() {
            if self.pruned.contains_key(&key(&tree)) {
                continue;
            }
            let pruned = match &tree.parts {
                Parts::Leaf(columns) if columns.iter().all(&keep) => Some(Arc::clone(&tree)),
                Parts::Leaf(columns) => {
                    let kept = columns.iter().filter(|column| keep(column));
                    let kept: Vec<_> = kept.cloned().collect();
                    (!kept.is_empty()).then(|| ColumnTree::leaf(kept))
                }
                Parts::Concat(left, right) if are_parts_pruned => {
                    let pruned = |part| self.pruned[&key(part)].1.clone();
                    match (pruned(left), pruned(right)) {
                        (Some(new_left), Some(new_right)) => Some(
                            if Arc::ptr_eq(&new_left, left) && Arc::ptr_eq(&new_right, right) {
                                Arc::clone(&tree)
                            } else {
                                ColumnTree::concat(new_left, new_right)
                            },
                        ),
                        (left, right) => left.or(right),
                    }
                }
                Parts::Concat(left, right) => {
                    let parts = [Arc::clone(right), Arc::clone(left)];
                    pending.push((tree, true));
                    pending.extend(parts.map(|part| (part, false)));
                    continue;
                }
            };
            self.pruned.insert(key(&tree), (tree, pruned));
        }
        columns.0 = match &self.pruned[&key(&root)].1 {
            Some(tree) => Storage::Shared(Arc::clone(tree)),
            None => Storage::Flat(Vec::new()),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Type;
    use std::cell::Cell;

    fn prefixes(count: usize) -> (Vec<ResolvedColumn>, Vec<SharedColumns>) {
        let columns = (0..count)
            .map(|id| ResolvedColumn::new(id, "t", format!("c{id}"), Type::Int64))
            .collect::<Vec<_>>();
        let mut prefixes = Vec::with_capacity(count);
        let mut joined = SharedColumns::default();
        for column in &columns {
            joined = SharedColumns::concat(joined, vec![column.clone()].into());
            prefixes.push(joined.clone());
        }
        (columns, prefixes)
    }

    const FLAT_PREFIX_HANDLES: usize = FLAT_COLUMN_LIMIT * (FLAT_COLUMN_LIMIT + 1) / 2;

    fn stored_handles(columns: &[ResolvedColumn]) -> usize {
        columns
            .iter()
            .map(|column| Arc::strong_count(&column.0) - 1)
            .sum()
    }

    #[test]
    fn join_prefixes_share_column_handles_before_and_after_materialization() {
        for count in [2, 32, 512] {
            let (columns, prefixes) = prefixes(count);
            assert!(stored_handles(&columns) <= count + FLAT_PREFIX_HANDLES);
            for (index, prefix) in prefixes.iter().enumerate().rev() {
                assert_eq!(**prefix, columns[..=index]);
            }
            assert!(stored_handles(&columns) <= 2 * count + FLAT_PREFIX_HANDLES);
        }
    }

    #[test]
    fn analyzed_join_chains_keep_linear_schema_storage_including_scalar_subqueries() {
        use crate::resolved::visit::{Node, Visitable};

        std::thread::Builder::new()
            .stack_size(crate::REQUIRED_STACK_SIZE)
            .spawn(|| {
                for count in [16, 128] {
                    let inputs = (0..count)
                        .map(|index| format!("(SELECT 1 AS c) AS t{index}"))
                        .collect::<Vec<_>>()
                        .join(" CROSS JOIN ");
                    for sql in [
                        format!("SELECT * FROM {inputs}"),
                        format!("SELECT (SELECT AS STRUCT * FROM {inputs})"),
                    ] {
                        let statement = crate::analyze(&sql, &crate::SimpleCatalog::new())
                            .unwrap()
                            .into_statement();
                        let mut columns = std::collections::HashMap::new();
                        let mut buffers = std::collections::HashSet::new();
                        let mut joins = 0;
                        for node in statement.descendants() {
                            if let Node::Scan(Scan::Join(join)) = node {
                                joins += 1;
                                for column in join.column_list.iter() {
                                    columns.insert(column.id, column);
                                }
                                if let Storage::Shared(tree) = &join.column_list.0
                                    && let Some((columns, _)) = tree.flat.get()
                                {
                                    buffers.insert(columns.as_ptr());
                                }
                            }
                        }
                        assert_eq!(joins, count - 1);
                        assert_eq!(columns.len(), count);
                        let handles: usize = columns
                            .values()
                            .map(|column| Arc::strong_count(&column.0))
                            .sum();
                        assert!(
                            handles <= 8 * count + FLAT_PREFIX_HANDLES,
                            "{count} joined columns retain {handles} metadata handles"
                        );
                        assert_eq!(buffers.len(), usize::from(count > FLAT_COLUMN_LIMIT));
                    }
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn repeated_schema_inputs_and_empty_pruning_preserve_order() {
        let (columns, prefixes) = prefixes(FLAT_COLUMN_LIMIT + 4);
        let mut repeated = SharedColumns::concat(
            prefixes.last().unwrap().clone(),
            prefixes.last().unwrap().clone(),
        );
        assert_eq!(
            repeated.iter().map(|column| column.id).collect::<Vec<_>>(),
            columns
                .iter()
                .chain(columns.iter())
                .map(|column| column.id)
                .collect::<Vec<_>>()
        );
        let mut pruner = ColumnPruner::default();
        pruner.retain(&mut repeated, |_| false);
        assert!(repeated.is_empty());
        assert_eq!(*repeated, []);
        assert_eq!(&**prefixes.last().unwrap(), columns);
        let empty_left = SharedColumns::concat(repeated.clone(), prefixes.last().unwrap().clone());
        let empty_right = SharedColumns::concat(prefixes.last().unwrap().clone(), repeated);
        assert_eq!(&*empty_left, columns);
        assert_eq!(&*empty_right, columns);
    }

    #[test]
    fn pruning_shared_join_prefixes_visits_each_input_node_once() {
        let count = 512;
        let (columns, mut prefixes) = prefixes(count);
        let mut pruner = ColumnPruner::default();
        let calls = Cell::new(0);
        for prefix in prefixes.iter_mut().rev() {
            pruner.retain(prefix, |column| {
                calls.set(calls.get() + 1);
                column.id % 7 == 0
            });
        }
        assert!(calls.get() <= 2 * count + FLAT_PREFIX_HANDLES);
        drop(pruner);
        assert!(stored_handles(&columns) <= count.div_ceil(7) + FLAT_PREFIX_HANDLES);
        for (index, prefix) in prefixes.iter().enumerate().rev() {
            let expected = columns[..=index]
                .iter()
                .filter(|column| column.id % 7 == 0)
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(**prefix, *expected);
        }
        assert!(stored_handles(&columns) <= 2 * count.div_ceil(7) + FLAT_PREFIX_HANDLES);
    }

    #[test]
    fn shared_column_mutation_preserves_other_schemas_and_updates_length() {
        let (columns, prefixes) = prefixes(FLAT_COLUMN_LIMIT + 8);
        let mut changed = prefixes.last().unwrap().clone();
        changed.make_mut().retain(|column| column.id == 3);
        assert_eq!(changed.len(), 1);
        assert_eq!(&*changed, &columns[3..4]);
        assert_eq!(&**prefixes.last().unwrap(), &columns);
        changed.make_mut().push(columns[5].clone());
        assert_eq!(changed.len(), 2);
        let concatenated = SharedColumns::concat(changed, vec![columns[7].clone()].into());
        assert_eq!(concatenated.len(), 3);
        assert_eq!(
            concatenated
                .iter()
                .map(|column| column.id)
                .collect::<Vec<_>>(),
            [3, 5, 7]
        );
    }

    #[test]
    fn long_shared_column_chains_drop_on_a_small_stack() {
        std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let mut columns = SharedColumns::default();
                for id in 0..20_000 {
                    columns = SharedColumns::concat(
                        columns,
                        vec![ResolvedColumn::new(id, "t", "c", Type::Int64)].into(),
                    );
                }
                drop(columns);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
