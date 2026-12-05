use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) body: usize,
    pub(super) namespace: usize,
    pub(super) ancestors: Ancestors,
    pub(super) context: BlockContext,
    pub(super) binding: usize,
}

type Source = (SourceId, String);

#[derive(Default)]
struct Summary {
    count: usize,
    namespace: usize,
    sources: Vec<Source>,
}

#[derive(Default)]
pub(super) struct Occurrences {
    summaries: HashMap<Key, Summary>,
    finishing: HashMap<usize, Vec<(Key, usize)>>,
}

impl Occurrences {
    pub(super) fn enter(
        &mut self,
        key: Key,
        depth: usize,
        sources: &mut Vec<Source>,
        namespace: usize,
    ) -> (bool, usize, bool) {
        let summary = self.summaries.entry(key).or_default();
        if summary.count >= 2 {
            sources.extend(summary.sources.iter().cloned());
            return (false, summary.namespace, !summary.sources.is_empty());
        }
        summary.count += 1;
        summary.namespace = namespace;
        self.finishing
            .entry(depth)
            .or_default()
            .push((key, sources.len()));
        (true, namespace, false)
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
