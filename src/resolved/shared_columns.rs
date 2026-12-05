use super::{ResolvedColumn, Scan};
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

const FLAT_COLUMN_LIMIT: usize = 64;

/// An ordered column schema whose large concatenated inputs share their storage.
#[derive(Clone, Default)]
pub struct SharedColumns(Storage);

#[derive(Clone)]
enum Storage {
    Flat(Vec<ResolvedColumn>),
    Shared(Arc<ColumnTree>),
}

impl Default for Storage {
    fn default() -> Self {
        Self::Flat(Vec::new())
    }
}

#[derive(Clone)]
struct ColumnTree {
    len: usize,
    parts: Parts,
    flat: OnceLock<ColumnSlice>,
}

#[derive(Clone)]
enum Parts {
    Leaf(Vec<ResolvedColumn>),
    Concat(SharedColumns, SharedColumns),
}

#[derive(Clone)]
struct ColumnSlice {
    columns: Arc<[ResolvedColumn]>,
    start: usize,
    end: usize,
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
        Self::concat(Self::from_scan(left), Self::from_scan(right))
    }

    fn from_scan(scan: &Scan) -> Self {
        match scan {
            Scan::Join(join) => join.column_list.clone(),
            _ => scan.column_list().to_vec().into(),
        }
    }

    fn root(&self) -> Option<&Arc<ColumnTree>> {
        match &self.0 {
            Storage::Shared(root) => Some(root),
            Storage::Flat(_) => None,
        }
    }

    fn into_shared(mut self) -> Self {
        if matches!(self.0, Storage::Flat(_)) {
            let Storage::Flat(columns) = std::mem::take(&mut self.0) else {
                unreachable!("flat storage checked above")
            };
            self.0 = Storage::Shared(Arc::new(ColumnTree {
                len: columns.len(),
                parts: Parts::Leaf(columns),
                flat: OnceLock::new(),
            }));
        }
        self
    }

    fn concat(left: Self, right: Self) -> Self {
        if left.is_empty() {
            return right;
        }
        if right.is_empty() {
            return left;
        }
        if left.len() + right.len() <= FLAT_COLUMN_LIMIT {
            return [left.as_slice(), right.as_slice()].concat().into();
        }
        Self::concat_shared(left, right)
    }

    fn concat_shared(left: Self, right: Self) -> Self {
        if left.is_empty() {
            return right;
        }
        if right.is_empty() {
            return left;
        }
        Self(Storage::Shared(Arc::new(ColumnTree {
            len: left.len() + right.len(),
            parts: Parts::Concat(left.into_shared(), right.into_shared()),
            flat: OnceLock::new(),
        })))
    }

    /// The number of columns.
    pub fn len(&self) -> usize {
        match &self.0 {
            Storage::Flat(columns) => columns.len(),
            Storage::Shared(root) => root.len,
        }
    }

    /// Whether there are no columns.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn make_mut(&mut self) -> &mut Vec<ResolvedColumn> {
        if matches!(self.0, Storage::Shared(_)) {
            *self = self.as_slice().to_vec().into();
        }
        let Storage::Flat(columns) = &mut self.0 else {
            unreachable!("mutable schemas are flat")
        };
        columns
    }

    fn as_slice(&self) -> &[ResolvedColumn] {
        let root = match &self.0 {
            Storage::Flat(columns) => return columns,
            Storage::Shared(root) => &**root,
        };
        if let Parts::Leaf(columns) = &root.parts {
            return columns;
        }
        if root.flat.get().is_none() {
            let mut columns = Vec::with_capacity(root.len);
            let mut pending = vec![root];
            while let Some(node) = pending.pop() {
                match &node.parts {
                    Parts::Leaf(leaf) => columns.extend_from_slice(leaf),
                    Parts::Concat(left, right) => {
                        pending.push(right.root().expect("shared concat input"));
                        pending.push(left.root().expect("shared concat input"));
                    }
                }
            }
            let columns: Arc<[ResolvedColumn]> = columns.into();
            let mut pending = vec![(root, 0)];
            while let Some((node, start)) = pending.pop() {
                if let Parts::Concat(left, right) = &node.parts {
                    let _ = node.flat.set(ColumnSlice {
                        columns: Arc::clone(&columns),
                        start,
                        end: start + node.len,
                    });
                    pending.push((
                        right.root().expect("shared concat input"),
                        start + left.len(),
                    ));
                    pending.push((left.root().expect("shared concat input"), start));
                }
            }
        }
        let flat = root
            .flat
            .get()
            .expect("concatenated schema materialized above");
        &flat.columns[flat.start..flat.end]
    }
}

impl From<Vec<ResolvedColumn>> for SharedColumns {
    fn from(columns: Vec<ResolvedColumn>) -> Self {
        Self(Storage::Flat(columns))
    }
}

impl Deref for SharedColumns {
    type Target = [ResolvedColumn];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl std::fmt::Debug for SharedColumns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_slice().fmt(f)
    }
}

impl PartialEq for SharedColumns {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Drop for SharedColumns {
    fn drop(&mut self) {
        let Storage::Shared(root) = std::mem::take(&mut self.0) else {
            return;
        };
        let Some(node) = Arc::into_inner(root) else {
            return;
        };
        if matches!(node.parts, Parts::Leaf(_)) {
            return;
        }
        let mut pending = vec![node];
        while let Some(node) = pending.pop() {
            if let Parts::Concat(mut left, mut right) = node.parts {
                for storage in [std::mem::take(&mut left.0), std::mem::take(&mut right.0)] {
                    if let Storage::Shared(root) = storage
                        && let Some(node) = Arc::into_inner(root)
                    {
                        pending.push(node);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct ColumnPruner {
    retained: HashMap<usize, (SharedColumns, SharedColumns)>,
}

impl ColumnPruner {
    pub(crate) fn retain(
        &mut self,
        columns: &mut SharedColumns,
        keep: impl Fn(&ResolvedColumn) -> bool,
    ) {
        if let Storage::Flat(flat) = &mut columns.0 {
            flat.retain(keep);
            return;
        }
        let key = Arc::as_ptr(columns.root().expect("shared storage checked above")) as usize;
        if let Some((_, retained)) = self.retained.get(&key) {
            *columns = retained.clone();
            return;
        }
        let mut pending = vec![(columns.clone(), false)];
        while let Some((input, visited)) = pending.pop() {
            let root = input.root().expect("shared concat input");
            let key = Arc::as_ptr(root) as usize;
            if self.retained.contains_key(&key) {
                continue;
            }
            let output = match &root.parts {
                Parts::Leaf(leaf) => {
                    if leaf.iter().all(&keep) {
                        input.clone()
                    } else {
                        let kept: Vec<_> =
                            leaf.iter().filter(|column| keep(column)).cloned().collect();
                        if kept.is_empty() {
                            SharedColumns::default()
                        } else {
                            SharedColumns::from(kept).into_shared()
                        }
                    }
                }
                Parts::Concat(left, right) if !visited => {
                    pending.push((input.clone(), true));
                    pending.push((right.clone(), false));
                    pending.push((left.clone(), false));
                    continue;
                }
                Parts::Concat(left, right) => {
                    let retained = |columns: &SharedColumns| {
                        let key =
                            Arc::as_ptr(columns.root().expect("shared concat input")) as usize;
                        &self.retained[&key].1
                    };
                    let kept_left = retained(left);
                    let kept_right = retained(right);
                    let same_root = |before: &SharedColumns, after: &SharedColumns| {
                        before
                            .root()
                            .zip(after.root())
                            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
                    };
                    if same_root(left, kept_left) && same_root(right, kept_right) {
                        input.clone()
                    } else {
                        SharedColumns::concat_shared(kept_left.clone(), kept_right.clone())
                    }
                }
            };
            self.retained.insert(key, (input, output));
        }
        *columns = self.retained[&key].1.clone();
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
                assert_eq!(prefix.as_slice(), &columns[..=index]);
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
                        let mut columns = HashMap::new();
                        let mut buffers = std::collections::HashSet::new();
                        let mut joins = 0;
                        for node in statement.descendants() {
                            if let Node::Scan(Scan::Join(join)) = node {
                                joins += 1;
                                for column in join.column_list.iter() {
                                    columns.insert(column.id, column);
                                }
                                if let Some(root) = join.column_list.root()
                                    && let Some(flat) = root.flat.get()
                                {
                                    buffers.insert(flat.columns.as_ptr());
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
        assert_eq!(repeated.as_slice(), []);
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
            assert_eq!(prefix.as_slice(), expected);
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
