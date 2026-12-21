use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) body: usize,
    pub(super) namespace: usize,
    pub(super) ancestors: Ancestors,
    pub(super) binding: usize,
}

type Occurrence = (Key, BlockContext);
type Source = (SourceId, String);

#[derive(Default)]
struct Summary {
    count: usize,
    namespace: usize,
    sources: Vec<Source>,
}

#[derive(Default)]
pub(super) struct Occurrences {
    summaries: HashMap<Occurrence, Summary>,
    finishing: HashMap<usize, Vec<(Occurrence, usize)>>,
}

impl Occurrences {
    /// Whether to visit the body `key` names, read in `block`, and the namespace of its columns.
    /// A body visited twice adds the sources found in it without another visit.
    pub(super) fn enter(
        &mut self,
        definition: &mut Definition<'_>,
        block: usize,
        key: Key,
        depth: usize,
        namespace: usize,
    ) -> (bool, usize) {
        let block = &mut definition.blocks[block];
        let key = (key, block.context);
        let summary = self.summaries.entry(key).or_default();
        if summary.count >= 2 {
            definition.sources.extend(summary.sources.iter().cloned());
            block.has_table |= !summary.sources.is_empty();
            return (false, summary.namespace);
        }
        summary.count += 1;
        summary.namespace = namespace;
        self.finishing
            .entry(depth)
            .or_default()
            .push((key, definition.sources.len()));
        (true, namespace)
    }

    pub(super) fn finish(&mut self, depth: usize, sources: &[Source]) {
        if let Some(finishing) = self.finishing.remove(&depth) {
            for (key, start) in finishing.into_iter().rev() {
                self.summaries.get_mut(&key).unwrap().sources = saturated(&sources[start..]);
            }
        }
    }
}

pub(super) fn saturated(sources: &[Source]) -> Vec<Source> {
    let mut counts = HashMap::new();
    let mut retained: Vec<_> = sources
        .iter()
        .rev()
        .filter(|(source, _)| {
            let count = counts.entry(source).or_insert(0);
            *count += 1;
            *count <= 2
        })
        .cloned()
        .collect();
    retained.reverse();
    retained
}
