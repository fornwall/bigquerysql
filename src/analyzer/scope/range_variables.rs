use std::ops::Deref;

use super::{RangeVariable, SharedNames};
use crate::analyzer::index::NameIndex;

#[derive(Clone, Default)]
pub(in crate::analyzer) struct RangeVariables {
    entries: Vec<RangeVariable>,
    index: NameIndex,
}

impl RangeVariables {
    pub(in crate::analyzer) fn lookup(&self, name: &str) -> Option<&RangeVariable> {
        let at = self.index.position(&self.entries, name, 0)?;
        Some(&self.entries[at])
    }

    pub(in crate::analyzer) fn push(&mut self, entry: RangeVariable) {
        self.entries.push(entry);
        self.index.add_last(&self.entries);
    }

    pub(in crate::analyzer) fn retain(&mut self, keep: impl FnMut(&RangeVariable) -> bool) {
        self.entries.retain(keep);
        self.index = NameIndex::new(&self.entries);
    }

    pub(in crate::analyzer) fn columns_mut(&mut self, at: usize) -> &mut SharedNames {
        &mut self.entries[at].columns
    }
}

impl From<Vec<RangeVariable>> for RangeVariables {
    fn from(entries: Vec<RangeVariable>) -> Self {
        Self {
            index: NameIndex::new(&entries),
            entries,
        }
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
    use crate::analyzer::index::INDEXED_LENGTH;
    use crate::ascii::EqIgnoreCase as _;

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
        for width in [1, INDEXED_LENGTH - 1, INDEXED_LENGTH, 256] {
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
}
