use crate::ascii::EqIgnoreCase as _;
use std::collections::HashMap;
use std::ops::Deref;

use super::{NAME_INDEX_THRESHOLD, RangeVariable, SharedNames, case_insensitive_fingerprint};
use crate::analyzer::bucket::Bucket;

#[derive(Clone, Default)]
pub(in crate::analyzer) struct RangeVariables {
    entries: Vec<RangeVariable>,
    by_hash: Option<HashMap<u64, Bucket<usize>>>,
}

impl RangeVariables {
    pub(in crate::analyzer) fn lookup(&self, name: &str) -> Option<&RangeVariable> {
        self.candidates(name)
            .find(|entry| entry.name.eq_ignore_case(name))
    }

    fn candidates(&self, name: &str) -> impl Iterator<Item = &RangeVariable> {
        let indexed = self.by_hash.as_ref().map(|index| {
            index
                .get(&case_insensitive_fingerprint(name))
                .map_or(&[][..], Bucket::as_slice)
        });
        let count = indexed.map_or(self.entries.len(), <[_]>::len);
        (0..count).map(move |at| &self.entries[indexed.map_or(at, |indexes| indexes[at])])
    }

    pub(in crate::analyzer) fn push(&mut self, entry: RangeVariable) {
        let at = self.entries.len();
        self.entries.push(entry);
        if self.by_hash.is_some() {
            self.insert_index(at);
        } else if self.entries.len() == NAME_INDEX_THRESHOLD {
            self.rebuild_index();
        }
    }

    pub(in crate::analyzer) fn retain(&mut self, keep: impl FnMut(&RangeVariable) -> bool) {
        let before = self.entries.len();
        self.entries.retain(keep);
        if self.entries.len() != before {
            self.rebuild_index();
        }
    }

    pub(in crate::analyzer) fn columns_mut(&mut self, at: usize) -> &mut SharedNames {
        &mut self.entries[at].columns
    }

    fn rebuild_index(&mut self) {
        self.by_hash = (self.entries.len() >= NAME_INDEX_THRESHOLD)
            .then(|| HashMap::with_capacity(self.entries.len()));
        if self.by_hash.is_some() {
            for at in 0..self.entries.len() {
                self.insert_index(at);
            }
        }
    }

    fn insert_index(&mut self, at: usize) {
        self.by_hash
            .as_mut()
            .expect("index insertion follows index creation")
            .entry(case_insensitive_fingerprint(&self.entries[at].name))
            .and_modify(|bucket| bucket.push(at))
            .or_insert(Bucket::One(at));
    }
}

impl From<Vec<RangeVariable>> for RangeVariables {
    fn from(entries: Vec<RangeVariable>) -> Self {
        let mut variables = Self {
            entries,
            by_hash: None,
        };
        variables.rebuild_index();
        variables
    }
}

impl FromIterator<RangeVariable> for RangeVariables {
    fn from_iter<T: IntoIterator<Item = RangeVariable>>(iter: T) -> Self {
        Vec::from_iter(iter).into()
    }
}

impl Extend<RangeVariable> for RangeVariables {
    fn extend<T: IntoIterator<Item = RangeVariable>>(&mut self, iter: T) {
        for entry in iter {
            self.push(entry);
        }
    }
}

impl IntoIterator for RangeVariables {
    type Item = RangeVariable;
    type IntoIter = std::vec::IntoIter<RangeVariable>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl Deref for RangeVariables {
    type Target = [RangeVariable];

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(name: &str) -> RangeVariable {
        RangeVariable {
            name: name.into(),
            columns: super::super::no_columns(),
            pseudo_columns: super::super::no_columns(),
            value_table: false,
            pattern_variable: false,
        }
    }

    #[test]
    fn indexed_aliases_keep_first_match_order_through_extension_and_retention() {
        for width in [1, NAME_INDEX_THRESHOLD - 1, NAME_INDEX_THRESHOLD, 256] {
            let mut aliases = RangeVariables::default();
            aliases.extend((0..width).map(|index| range(&format!("t{index}"))));
            let original = aliases.clone();
            aliases.push(range("T0"));
            aliases.extend([range("ÅA"), range("åa"), range("$internal")]);
            assert_eq!(aliases.lookup("T0").unwrap().name, "t0");
            assert_eq!(aliases.lookup("Åa").unwrap().name, "ÅA");
            assert_eq!(aliases.lookup("åA").unwrap().name, "åa");
            assert_eq!(aliases.lookup("$INTERNAL").unwrap().name, "$internal");
            assert!(aliases.lookup("missing").is_none());
            assert_eq!(original.len(), width);
            assert_eq!(aliases[width].name, "T0");
            aliases.retain(|entry| entry.name != "t0");
            assert_eq!(aliases.lookup("t0").unwrap().name, "T0");
            assert_eq!(original.lookup("T0").unwrap().name, "t0");
            aliases.retain(|entry| entry.name.eq_ignore_case("t0"));
            assert_eq!(aliases.lookup("t0").unwrap().name, "T0");
            assert!(aliases.lookup("Åa").is_none());
        }
    }

    #[test]
    fn growing_alias_scopes_inspect_a_linear_number_of_lookup_candidates() {
        let mut aliases = RangeVariables::default();
        let mut candidates = 0;
        for index in 0..4096 {
            let name = format!("t{index}");
            candidates += aliases.candidates(&name).count();
            assert!(aliases.lookup(&name).is_none());
            aliases.push(range(&name));
            candidates += aliases.candidates(&name).count();
            assert_eq!(aliases.lookup(&name).unwrap().name, name);
        }
        assert!(candidates < 8192, "inspected {candidates} alias candidates");
        assert_eq!(aliases.len(), 4096);
    }

    #[test]
    fn a_hash_collision_still_compares_the_actual_alias() {
        let mut aliases = RangeVariables::from(vec![range("first"), range("second")]);
        aliases.by_hash = Some(HashMap::from([(
            case_insensitive_fingerprint("SECOND"),
            Bucket::Many(vec![0, 1]),
        )]));
        assert_eq!(aliases.lookup("SECOND").unwrap().name, "second");
    }
}
