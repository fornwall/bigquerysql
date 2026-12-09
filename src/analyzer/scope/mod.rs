use crate::ascii::EqIgnoreCase as _;
mod range_variables;

use range_variables::RangeVariables;

use super::bucket::Bucket;
use super::prune::ColumnIdSet;
use crate::ascii::CaseInsensitiveName;
use crate::resolved as r;
use crate::types::Type;
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

pub(super) type Shared<T> = Rc<Vec<T>>;
type AliasErrors = Shared<(String, Cow<'static, str>)>;

thread_local! {
    static EMPTY: (
        Rc<RangeVariables>,
        SharedNames,
        AliasErrors,
    ) = (
        Rc::new(RangeVariables::default()),
        Rc::new(NameList::default()),
        Rc::new(Vec::new()),
    );
    static EMPTY_BINDINGS: Rc<HashMap<String, NamedColumn>> = Rc::new(HashMap::new());
    static EMPTY_EXCLUDED_FIELDS: Shared<Arc<str>> = Rc::new(Vec::new());
}

#[derive(Clone)]
pub(super) struct Scope {
    pub(super) range_vars: Rc<RangeVariables>,
    pub(super) columns: SharedNames,
    pub(super) pseudo_columns: SharedNames,
    pub(super) select_aliases: SharedNames,
    pub(super) alias_errors: AliasErrors,
    pub(super) correlated: Option<Rc<CorrelationScope>>,
    pub(super) expression_bindings: Rc<HashMap<String, NamedColumn>>,
}

pub(super) struct CorrelationScope {
    scope: Scope,
    column_ids: ColumnIdSet,
}

impl CorrelationScope {
    pub(super) fn new(scope: Scope) -> Self {
        let mut column_ids = ColumnIdSet::default();
        let mut extend = |names: &NameList| {
            column_ids.extend(names.iter().map(|column| column.column.id));
        };
        extend(&scope.pseudo_columns);
        for range in scope
            .range_vars
            .iter()
            .filter(|range| scope.expression_binding(&range.name).is_none())
        {
            extend(&range.columns);
            extend(&range.pseudo_columns);
        }
        column_ids.extend(
            scope
                .columns
                .iter()
                .chain(scope.select_aliases.iter())
                .filter(|entry| scope.expression_binding(&entry.name).is_none())
                .map(|entry| entry.column.id),
        );
        column_ids.extend(
            scope
                .expression_bindings
                .values()
                .map(|entry| entry.column.id),
        );
        Self { scope, column_ids }
    }

    pub(super) fn holds(&self, column: &r::ResolvedColumn) -> bool {
        self.column_ids.contains(&column.id)
    }
}

impl Deref for CorrelationScope {
    type Target = Scope;

    fn deref(&self) -> &Self::Target {
        &self.scope
    }
}

#[derive(Clone)]
pub(super) struct RangeVariable {
    pub(super) name: String,
    pub(super) columns: SharedNames,
    pub(super) pseudo_columns: SharedNames,
    pub(super) value_table: bool,
    pub(super) pattern_variable: bool,
}

#[derive(Clone)]
pub(super) struct NamedColumn {
    pub(super) name: Arc<str>,
    pub(super) column: r::ResolvedColumn,
    pub(super) name_is_written: bool,
    pub(super) is_value_table_column: bool,
    pub(super) has_implicit_value_table_fields: bool,
    pub(super) excluded_field_names: Shared<Arc<str>>,
}

impl NamedColumn {
    pub(super) fn explicit(name: impl Into<Arc<str>>, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            name: name.into(),
            column,
            name_is_written: true,
            is_value_table_column: false,
            has_implicit_value_table_fields: false,
            excluded_field_names: no_field_exclusions(),
        }
    }

    pub(super) fn implicit(name: impl Into<Arc<str>>, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            name_is_written: false,
            ..Self::explicit(name, column)
        }
    }

    pub(super) fn explicit_of(column: r::ResolvedColumn) -> Self {
        Self::explicit(Arc::clone(&column.name), column)
    }

    pub(super) fn implicit_of(column: r::ResolvedColumn) -> Self {
        Self::implicit(Arc::clone(&column.name), column)
    }

    pub(super) fn as_explicit_as(
        source: &NamedColumn,
        name: impl Into<Arc<str>>,
        column: r::ResolvedColumn,
    ) -> Self {
        NamedColumn {
            name_is_written: source.name_is_written,
            ..Self::explicit(name, column)
        }
    }

    pub(super) fn value_table(name: impl Into<Arc<str>>, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            is_value_table_column: true,
            has_implicit_value_table_fields: true,
            ..Self::implicit(name, column)
        }
    }

    pub(super) fn value_table_of(column: r::ResolvedColumn) -> Self {
        Self::value_table(Arc::clone(&column.name), column)
    }

    fn as_lookup(&self) -> Lookup<'_> {
        if self.name_is_written {
            Lookup::ExplicitColumn(&self.column)
        } else {
            Lookup::ImplicitColumn(&self.column)
        }
    }

    pub(super) fn with_column(&self, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            name: Arc::clone(&self.name),
            column,
            name_is_written: self.name_is_written,
            is_value_table_column: self.is_value_table_column,
            has_implicit_value_table_fields: self.has_implicit_value_table_fields,
            excluded_field_names: Rc::clone(&self.excluded_field_names),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct NameList {
    entries: Vec<NamedColumn>,
    by_hash: Option<HashMap<u64, Bucket<NameTarget>>>,
    value_tables: Vec<usize>,
}

pub(super) const NAME_INDEX_THRESHOLD: usize = 64;

#[derive(Clone)]
struct NameTarget {
    first: usize,
    ambiguous: bool,
}

impl NameList {
    pub(super) fn new(entries: Vec<NamedColumn>) -> Self {
        let mut list = Self {
            by_hash: (entries.len() >= NAME_INDEX_THRESHOLD)
                .then(|| HashMap::with_capacity(entries.len())),
            value_tables: entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| entry.is_value_table_column.then_some(index))
                .collect(),
            entries,
        };
        if list.by_hash.is_some() {
            for index in 0..list.entries.len() {
                list.insert_index(index);
            }
        }
        list
    }

    pub(super) fn lookup(&self, name: &str) -> Lookup<'_> {
        if is_internal_alias(name) {
            return Lookup::NotFound;
        }
        let Some(index) = &self.by_hash else {
            let mut hits = self
                .entries
                .iter()
                .filter(|entry| entry.name.eq_ignore_case(name));
            return match (hits.next(), hits.next()) {
                (Some(_), Some(_)) => Lookup::Ambiguous,
                (Some(entry), None) => entry.as_lookup(),
                _ => Lookup::NotFound,
            };
        };
        let Some(bucket) = index.get(&case_insensitive_fingerprint(name)) else {
            return Lookup::NotFound;
        };
        let target = bucket
            .as_slice()
            .iter()
            .find(|target| self.entries[target.first].name.eq_ignore_case(name));
        match target {
            Some(NameTarget {
                ambiguous: true, ..
            }) => Lookup::Ambiguous,
            Some(target) => self.entries[target.first].as_lookup(),
            None => Lookup::NotFound,
        }
    }

    fn insert_index(&mut self, at: usize) {
        if is_internal_alias(&self.entries[at].name) {
            return;
        }
        let hash = case_insensitive_fingerprint(&self.entries[at].name);
        let same_name = |target: &NameTarget| {
            self.entries[target.first]
                .name
                .eq_ignore_case(&self.entries[at].name)
        };
        match self
            .by_hash
            .as_mut()
            .expect("insert_index is called only with an active index")
            .entry(hash)
        {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(Bucket::One(NameTarget {
                    first: at,
                    ambiguous: false,
                }));
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let bucket = entry.get_mut();
                if let Some(target) = bucket
                    .as_mut_slice()
                    .iter_mut()
                    .find(|target| same_name(target))
                {
                    target.ambiguous = true;
                } else {
                    bucket.push(NameTarget {
                        first: at,
                        ambiguous: false,
                    });
                }
            }
        }
    }

    pub(super) fn push(&mut self, entry: NamedColumn) {
        let at = self.entries.len();
        self.entries.push(entry);
        if self.entries[at].is_value_table_column {
            self.value_tables.push(at);
        }
        if self.by_hash.is_some() {
            self.insert_index(at);
        } else if self.entries.len() == NAME_INDEX_THRESHOLD {
            self.by_hash = Some(HashMap::with_capacity(NAME_INDEX_THRESHOLD));
            for index in 0..self.entries.len() {
                self.insert_index(index);
            }
        }
    }

    pub(super) fn into_entries(self) -> Vec<NamedColumn> {
        self.entries
    }

    pub(super) fn entries(&self) -> &[NamedColumn] {
        &self.entries
    }

    fn value_tables(&self) -> impl Iterator<Item = &NamedColumn> {
        self.value_tables.iter().map(|&index| &self.entries[index])
    }
}

impl Extend<NamedColumn> for NameList {
    fn extend<T: IntoIterator<Item = NamedColumn>>(&mut self, iter: T) {
        for entry in iter {
            self.push(entry);
        }
    }
}

impl Deref for NameList {
    type Target = [NamedColumn];

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

pub(super) type SharedNames = Rc<NameList>;

#[derive(Default)]
pub(super) struct TableNames {
    pub(super) columns: Vec<NamedColumn>,
    pub(super) pseudo_columns: Vec<NamedColumn>,
}

pub(super) enum Lookup<'a> {
    ExplicitColumn(&'a r::ResolvedColumn),
    ImplicitColumn(&'a r::ResolvedColumn),
    AccessError(&'a str),
    Ambiguous,
    FieldOf(&'a r::ResolvedColumn),
    NotFound,
}

pub(super) fn lookup_with_pseudo<'a>(
    columns: &'a NameList,
    pseudo_columns: &'a NameList,
    name: &str,
) -> Lookup<'a> {
    let column = columns.lookup(name);
    let pseudo = pseudo_columns.lookup(name);
    match (column, pseudo) {
        (Lookup::Ambiguous, _) | (_, Lookup::Ambiguous) => Lookup::Ambiguous,
        (
            Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_),
            Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_),
        ) => Lookup::Ambiguous,
        (found @ (Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_)), Lookup::NotFound)
        | (Lookup::NotFound, found @ (Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_))) => {
            found
        }
        (Lookup::NotFound, Lookup::NotFound) => Lookup::NotFound,
        (Lookup::AccessError(_) | Lookup::FieldOf(_), _)
        | (_, Lookup::AccessError(_) | Lookup::FieldOf(_)) => {
            unreachable!("a namelist index contains only columns")
        }
    }
}

pub(super) fn case_insensitive_fingerprint(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    CaseInsensitiveName(name).hash(&mut hasher);
    hasher.finish()
}

pub(super) fn star_column_count(columns: &NameList, name: &str) -> usize {
    if name.is_empty() {
        return 0;
    }
    if !columns
        .value_tables()
        .any(|column| column.column.ty.is_nonempty_struct())
    {
        return match columns.lookup(name) {
            Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_) => 1,
            Lookup::Ambiguous => 2,
            Lookup::AccessError(_) | Lookup::FieldOf(_) | Lookup::NotFound => 0,
        };
    }
    let mut found = 0usize;
    for column in columns.iter() {
        if column.is_value_table_column && column.column.ty.is_nonempty_struct() {
            if !column
                .excluded_field_names
                .iter()
                .any(|excluded| excluded.eq_ignore_case(name))
            {
                found += struct_field_hits(&column.column.ty, name);
            }
        } else if column.name.eq_ignore_case(name) {
            found += 1;
        }
        if found > 1 {
            break;
        }
    }
    found
}

pub(super) enum FieldHit<'a> {
    None,
    One(&'a r::ResolvedColumn),
    Ambiguous,
}

pub(super) fn value_table_field<'a>(columns: &'a NameList, name: &str) -> FieldHit<'a> {
    value_table_field_from(columns.value_tables(), name)
}

fn value_table_field_from<'a>(
    columns: impl Iterator<Item = &'a NamedColumn>,
    name: &str,
) -> FieldHit<'a> {
    let mut found = None;
    let mut hits = 0usize;
    for entry in columns {
        if !entry.has_implicit_value_table_fields
            || entry
                .excluded_field_names
                .iter()
                .any(|excluded| excluded.eq_ignore_case(name))
        {
            continue;
        }
        match struct_field_hits(&entry.column.ty, name) {
            0 => {}
            1 => {
                hits += 1;
                found = Some(&entry.column);
            }
            _ => hits += 2,
        }
    }
    match (hits, found) {
        (0, _) => FieldHit::None,
        (1, Some(column)) => FieldHit::One(column),
        _ => FieldHit::Ambiguous,
    }
}

fn struct_field_hits(ty: &Type, name: &str) -> usize {
    let Type::Struct(fields) = ty else {
        return 0;
    };
    fields
        .iter()
        .filter(|f| f.name.as_deref().is_some_and(|n| n.eq_ignore_case(name)))
        .take(2)
        .count()
}

pub(super) fn exclude_using_fields(column: &NamedColumn, using: &[String]) -> NamedColumn {
    let mut column = column.clone();
    if !column.is_value_table_column {
        return column;
    }
    for name in using {
        if struct_field_hits(&column.column.ty, name) != 0
            && !column
                .excluded_field_names
                .iter()
                .any(|old| old.eq_ignore_case(name))
        {
            Rc::make_mut(&mut column.excluded_field_names).push(name.as_str().into());
        }
    }
    column
}

pub(super) fn is_internal_alias(name: &str) -> bool {
    name.starts_with('$')
}

pub(super) fn no_columns() -> SharedNames {
    EMPTY.with(|(_, columns, _)| Rc::clone(columns))
}

pub(super) fn shared_names(columns: Vec<NamedColumn>) -> SharedNames {
    if columns.is_empty() {
        no_columns()
    } else {
        Rc::new(NameList::new(columns))
    }
}

pub(super) fn no_field_exclusions() -> Shared<Arc<str>> {
    EMPTY_EXCLUDED_FIELDS.with(Rc::clone)
}

impl Scope {
    /// This scope with `columns` as its columns, without the range variables and
    /// pseudo-columns that one of `names` shadows.
    pub(super) fn with_columns_shadowing(
        self,
        names: &[impl AsRef<str>],
        columns: Vec<NamedColumn>,
    ) -> Scope {
        let shadowed = |candidate: &str| {
            names
                .iter()
                .any(|name| candidate.eq_ignore_case(name.as_ref()))
        };
        let range_vars = self
            .range_vars
            .iter()
            .filter(|range| !shadowed(&range.name))
            .cloned()
            .collect();
        let pseudo_columns = shared_names(
            self.pseudo_columns
                .entries()
                .iter()
                .filter(|entry| !shadowed(&entry.name))
                .cloned()
                .collect(),
        );
        Scope {
            columns: Rc::new(NameList::new(columns)),
            range_vars: Rc::new(range_vars),
            pseudo_columns,
            ..self
        }
    }

    pub(super) fn empty() -> Self {
        EMPTY.with(|(range_vars, columns, alias_errors)| Scope {
            range_vars: Rc::clone(range_vars),
            columns: Rc::clone(columns),
            pseudo_columns: Rc::clone(columns),
            select_aliases: Rc::clone(columns),
            alias_errors: Rc::clone(alias_errors),
            correlated: None,
            expression_bindings: EMPTY_BINDINGS.with(Rc::clone),
        })
    }

    pub(super) fn bind_expression(&mut self, name: &str, column: r::ResolvedColumn) {
        Rc::make_mut(&mut self.expression_bindings).insert(
            name.to_ascii_lowercase(),
            NamedColumn::explicit(name, column),
        );
    }

    pub(super) fn expression_binding(&self, name: &str) -> Option<&NamedColumn> {
        if self.expression_bindings.is_empty() {
            return None;
        }
        self.expression_bindings.get(&name.to_ascii_lowercase())
    }

    pub(super) fn select_alias(&self, name: &str) -> Lookup<'_> {
        if self.expression_binding(name).is_some() {
            Lookup::NotFound
        } else {
            self.select_aliases.lookup(name)
        }
    }

    pub(super) fn alias_error(&self, name: &str) -> Option<&str> {
        self.alias_errors
            .iter()
            .find(|(alias, _)| alias.eq_ignore_case(name))
            .map(|(_, message)| message.as_ref())
    }

    pub(super) fn correlated_by(mut self, outer: Option<Rc<CorrelationScope>>) -> Scope {
        self.correlated = outer;
        self
    }

    pub(super) fn local_range_var(&self, name: &str) -> Option<&RangeVariable> {
        if self.expression_binding(name).is_some() {
            return None;
        }
        self.range_vars.lookup(name)
    }

    fn claimed_locally_by_non_range_variable(&self, name: &str) -> bool {
        self.alias_error(name).is_some()
            || !matches!(self.select_alias(name), Lookup::NotFound)
            || !matches!(self.lookup_from_column(name), Lookup::NotFound)
    }

    pub(super) fn range_var(&self, name: &str) -> Option<&RangeVariable> {
        let mut scope = self;
        loop {
            if let Some(local) = scope.local_range_var(name) {
                return Some(local);
            }
            if scope.claimed_locally_by_non_range_variable(name) {
                return None;
            }
            scope = scope.correlated.as_deref()?;
        }
    }

    pub(super) fn has_name(&self, name: &str) -> bool {
        self.range_var(name).is_some() || !matches!(self.lookup_unqualified(name), Lookup::NotFound)
    }

    pub(super) fn lookup_from_column(&self, name: &str) -> Lookup<'_> {
        let by_column = match self.expression_binding(name) {
            Some(_) if is_internal_alias(name) => Lookup::NotFound,
            Some(binding) => match self.pseudo_columns.lookup(name) {
                Lookup::NotFound => binding.as_lookup(),
                _ => Lookup::Ambiguous,
            },
            None => lookup_with_pseudo(&self.columns, &self.pseudo_columns, name),
        };
        if self.local_range_var(name).is_some() || matches!(by_column, Lookup::Ambiguous) {
            return by_column;
        }
        match value_table_field_from(
            self.columns
                .value_tables()
                .filter(|entry| self.expression_binding(&entry.name).is_none()),
            name,
        ) {
            FieldHit::None => by_column,
            FieldHit::Ambiguous => Lookup::Ambiguous,
            FieldHit::One(column) => match by_column {
                Lookup::NotFound => Lookup::FieldOf(column),
                _ => Lookup::Ambiguous,
            },
        }
    }

    pub(super) fn lookup_unqualified(&self, name: &str) -> Lookup<'_> {
        let mut scope = self;
        loop {
            if let Some(message) = scope.alias_error(name) {
                return Lookup::AccessError(message);
            }
            let by_alias = scope.select_alias(name);
            if !matches!(by_alias, Lookup::NotFound) {
                return by_alias;
            }
            let by_column = scope.lookup_from_column(name);
            if !matches!(by_column, Lookup::NotFound) {
                return by_column;
            }
            let Some(outer) = scope.correlated.as_deref() else {
                return Lookup::NotFound;
            };
            scope = outer;
        }
    }

    pub(super) fn with_select_aliases(&self, select_columns: &SharedNames) -> Scope {
        Scope {
            select_aliases: Rc::clone(select_columns),
            alias_errors: EMPTY.with(|(_, _, empty)| Rc::clone(empty)),
            ..self.clone()
        }
    }

    pub(super) fn with_aggregate_aliases(
        &self,
        aliases: Vec<NamedColumn>,
        alias_errors: Vec<(String, Cow<'static, str>)>,
    ) -> Scope {
        Scope {
            select_aliases: Rc::new(NameList::new(aliases)),
            alias_errors: Rc::new(alias_errors),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_bindings_reuse_wide_scope_metadata_and_extend_one_overlay() {
        let original = Scope {
            columns: Rc::new(NameList::new(
                (0..1024).map(|id| named(id, format!("c{id}"))).collect(),
            )),
            select_aliases: Rc::new(NameList::new(vec![named(2000, "alias")])),
            ..Scope::empty()
        };
        let mut visible = original.clone();
        visible.bind_expression("c0", named(3000, "c0").column);
        let overlay = Rc::as_ptr(&visible.expression_bindings);
        for id in 1..512 {
            visible.bind_expression(&format!("c{id}"), named(3000 + id, format!("c{id}")).column);
            assert_eq!(Rc::as_ptr(&visible.expression_bindings), overlay);
            assert!(Rc::ptr_eq(&visible.columns, &original.columns));
            assert!(Rc::ptr_eq(
                &visible.select_aliases,
                &original.select_aliases
            ));
            assert!(Rc::ptr_eq(&visible.range_vars, &original.range_vars));
        }
        assert!(
            matches!(visible.lookup_unqualified("C511"), Lookup::ExplicitColumn(column) if column.id == 3511)
        );
        assert!(
            matches!(original.lookup_unqualified("c511"), Lookup::ExplicitColumn(column) if column.id == 511)
        );
        let outer = visible.clone();
        visible.bind_expression("C511", named(4000, "C511").column);
        assert!(
            matches!(outer.lookup_unqualified("c511"), Lookup::ExplicitColumn(column) if column.id == 3511)
        );
        assert!(
            matches!(visible.lookup_unqualified("c511"), Lookup::ExplicitColumn(column) if column.id == 4000)
        );
        assert!(CorrelationScope::new(visible).holds(&named(4000, "C511").column));
    }

    #[test]
    fn expression_binding_shadowing_preserves_alias_errors_pseudo_ambiguity_and_internal_names() {
        let mut scope = Scope {
            columns: shared_names(vec![named(1, "x")]),
            select_aliases: shared_names(vec![named(2, "x")]),
            ..Scope::empty()
        };
        scope.bind_expression("X", named(3, "X").column);
        assert!(matches!(scope.select_alias("x"), Lookup::NotFound));
        assert!(
            matches!(scope.lookup_unqualified("x"), Lookup::ExplicitColumn(column) if column.id == 3)
        );
        scope.pseudo_columns = shared_names(vec![named(4, "x")]);
        assert!(matches!(scope.lookup_unqualified("X"), Lookup::Ambiguous));
        scope.alias_errors = Rc::new(vec![("x".into(), "blocked".into())]);
        assert!(matches!(
            scope.lookup_unqualified("x"),
            Lookup::AccessError("blocked")
        ));
        scope.bind_expression("$hidden", named(5, "$hidden").column);
        assert!(matches!(
            scope.lookup_unqualified("$hidden"),
            Lookup::NotFound
        ));
    }

    #[test]
    fn shadowing_a_value_table_binding_hides_all_its_implicit_fields() {
        let column = r::ResolvedColumn::new(
            1,
            "t",
            "v",
            Type::Struct(vec![crate::types::StructField::named("field", Type::Int64)].into()),
        );
        let mut scope = Scope {
            columns: shared_names(vec![NamedColumn::value_table("v", column)]),
            ..Scope::empty()
        };
        assert!(matches!(
            scope.lookup_unqualified("field"),
            Lookup::FieldOf(_)
        ));
        scope.bind_expression("V", named(2, "V").column);
        assert!(matches!(
            scope.lookup_unqualified("field"),
            Lookup::NotFound
        ));
        assert!(
            matches!(scope.lookup_unqualified("v"), Lookup::ExplicitColumn(column) if column.id == 2)
        );
    }

    #[test]
    fn value_table_field_visibility_is_independent_of_star_expansion_and_column_replacement() {
        let ty = Type::Struct(
            ["x", "y"]
                .map(|name| crate::types::StructField {
                    name: Some(name.to_string()),
                    ty: Type::Int64,
                })
                .to_vec()
                .into(),
        );
        let column = r::ResolvedColumn::new(1, "t", "a", ty.clone());
        let mut named =
            exclude_using_fields(&NamedColumn::value_table("a", column), &["x".to_string()]);
        let visible = NameList::new(vec![named.clone()]);
        assert!(matches!(value_table_field(&visible, "y"), FieldHit::One(_)));

        named.has_implicit_value_table_fields = false;
        let replaced = named.with_column(r::ResolvedColumn::new(2, "q", "a", ty));
        let hidden = NameList::new(vec![replaced]);
        assert!(matches!(value_table_field(&hidden, "y"), FieldHit::None));
        assert_eq!(star_column_count(&hidden, "x"), 0);
        assert_eq!(star_column_count(&hidden, "y"), 1);
        assert!(matches!(hidden.lookup("a"), Lookup::ImplicitColumn(column) if column.id == 2));
    }

    #[test]
    fn using_exclusions_clone_only_when_new_fields_are_hidden() {
        let column = NamedColumn::value_table_of(r::ResolvedColumn::new(
            1,
            "t",
            "a",
            Type::Struct(
                ["x", "y"]
                    .map(|name| crate::types::StructField::named(name, Type::Int64))
                    .to_vec()
                    .into(),
            ),
        ));
        for using in [vec![], vec!["missing".to_string()]] {
            let unchanged = exclude_using_fields(&column, &using);
            assert!(Rc::ptr_eq(
                &column.excluded_field_names,
                &unchanged.excluded_field_names,
            ));
        }

        let first = exclude_using_fields(&column, &["X".to_string()]);
        assert!(column.excluded_field_names.is_empty());
        assert_eq!(first.excluded_field_names[0].as_ref(), "X");

        let repeated = exclude_using_fields(&first, &["x".to_string(), "missing".to_string()]);
        assert!(Rc::ptr_eq(
            &first.excluded_field_names,
            &repeated.excluded_field_names,
        ));

        let second = exclude_using_fields(&first, &["x".to_string(), "Y".to_string()]);
        assert_eq!(first.excluded_field_names.len(), 1);
        assert_eq!(second.excluded_field_names.len(), 2);
        assert_eq!(second.excluded_field_names[0].as_ref(), "X");
        assert_eq!(second.excluded_field_names[1].as_ref(), "Y");
    }

    fn named(id: usize, name: impl Into<Arc<str>>) -> NamedColumn {
        NamedColumn::explicit_of(r::ResolvedColumn::new(id, "t", name, Type::Int64))
    }

    #[test]
    fn namelist_construction_reuses_the_owned_column_buffer() {
        for count in [
            1,
            NAME_INDEX_THRESHOLD - 1,
            NAME_INDEX_THRESHOLD,
            NAME_INDEX_THRESHOLD + 1,
        ] {
            let mut entries = Vec::with_capacity(count + 8);
            entries.extend((0..count).map(|index| named(index, format!("c{index}"))));
            let pointer = entries.as_ptr();
            let capacity = entries.capacity();
            let names = NameList::new(entries);
            assert_eq!(names.entries.as_ptr(), pointer);
            assert_eq!(names.entries.capacity(), capacity);
        }
    }

    #[test]
    fn correlated_lookup_walks_outer_scopes_and_honors_local_shadowing() {
        let mut scope = Scope {
            columns: Rc::new(NameList::new(vec![named(1, "x")])),
            range_vars: Rc::new(
                vec![RangeVariable {
                    name: "t".into(),
                    columns: no_columns(),
                    pseudo_columns: no_columns(),
                    value_table: false,
                    pattern_variable: false,
                }]
                .into(),
            ),
            ..Scope::empty()
        };
        for _ in 0..512 {
            scope = Scope::empty().correlated_by(Some(Rc::new(CorrelationScope::new(scope))));
        }
        assert!(matches!(scope.lookup_unqualified("X"), Lookup::ExplicitColumn(c) if c.id == 1));
        assert!(scope.range_var("T").is_some());
        assert!(matches!(
            scope.lookup_unqualified("missing"),
            Lookup::NotFound
        ));
        assert!(scope.range_var("missing").is_none());

        scope.columns = Rc::new(NameList::new(vec![named(2, "x"), named(3, "t")]));
        assert!(matches!(scope.lookup_unqualified("x"), Lookup::ExplicitColumn(c) if c.id == 2));
        assert!(scope.range_var("t").is_none());
        scope.select_aliases = Rc::new(NameList::new(vec![named(4, "x")]));
        assert!(matches!(scope.lookup_unqualified("x"), Lookup::ExplicitColumn(c) if c.id == 4));
        scope.alias_errors = Rc::new(vec![("x".into(), "blocked".into())]);
        assert!(matches!(
            scope.lookup_unqualified("x"),
            Lookup::AccessError("blocked")
        ));

        while let Some(outer) = scope.correlated.take() {
            scope = Rc::try_unwrap(outer).ok().expect("unshared scope").scope;
        }
    }

    #[test]
    fn a_wide_namelist_indexes_unique_ambiguous_and_missing_names() {
        let mut entries = (0..NAME_INDEX_THRESHOLD)
            .map(|index| named(index, format!("c{index}")))
            .collect::<Vec<_>>();
        entries.push(named(NAME_INDEX_THRESHOLD, "C63"));
        let names = NameList::new(entries);

        assert!(matches!(names.lookup("C0"), Lookup::ExplicitColumn(column) if column.id == 0));
        assert!(matches!(names.lookup("c63"), Lookup::Ambiguous));
        assert!(matches!(names.lookup("missing"), Lookup::NotFound));
        assert_eq!(star_column_count(&names, "C0"), 1);
        assert_eq!(star_column_count(&names, "c63"), 2);
        assert_eq!(star_column_count(&names, "missing"), 0);
    }

    #[test]
    fn the_case_insensitive_fingerprint_folds_only_ascii_letters() {
        assert_eq!(
            case_insensitive_fingerprint("ÅA"),
            case_insensitive_fingerprint("Åa")
        );
        assert_ne!(
            case_insensitive_fingerprint("Åa"),
            case_insensitive_fingerprint("åa")
        );
    }

    #[test]
    fn a_correlation_level_indexes_every_local_column_surface_but_not_its_outer_level() {
        let names = |id, name| Rc::new(NameList::new(vec![named(id, name)]));
        let outer = Rc::new(CorrelationScope::new(Scope {
            columns: names(6, "outer"),
            ..Scope::empty()
        }));
        let level = CorrelationScope::new(Scope {
            columns: names(1, "column"),
            pseudo_columns: names(2, "pseudo"),
            select_aliases: names(3, "alias"),
            range_vars: Rc::new(
                vec![RangeVariable {
                    name: "range".into(),
                    columns: names(4, "range_column"),
                    pseudo_columns: names(5, "range_pseudo"),
                    value_table: false,
                    pattern_variable: false,
                }]
                .into(),
            ),
            correlated: Some(Rc::clone(&outer)),
            ..Scope::empty()
        });

        for id in 1..=5 {
            assert!(level.holds(&named(id, "probe").column));
        }
        assert!(!level.holds(&named(6, "probe").column));
        assert!(outer.holds(&named(6, "probe").column));
    }
}
