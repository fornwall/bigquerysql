use super::Analyzer;
use super::index::{Named, Names};
use super::prune::ColumnIdSet;
use crate::ascii::{AsciiCase as _, EqIgnoreCase as _};
use crate::hash::FastMap;
use crate::resolved as r;
use crate::types::Type;
use std::borrow::Cow;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

thread_local! {
    static EMPTY: Scope = Scope {
        range_vars: Rc::default(),
        columns: Rc::default(),
        pseudo_columns: Rc::default(),
        select_aliases: Rc::default(),
        alias_errors: Rc::default(),
        correlated: None,
        expression_bindings: Rc::default(),
    };
}

#[derive(Clone)]
pub(super) struct Scope {
    pub(super) range_vars: Rc<Names<Vec<RangeVariable>>>,
    pub(super) columns: SharedNames,
    pub(super) pseudo_columns: SharedNames,
    pub(super) select_aliases: SharedNames,
    /// The aliases that may not be read here, with the error of each.
    pub(super) alias_errors: Rc<Vec<(String, Cow<'static, str>)>>,
    pub(super) correlated: Option<Rc<CorrelationScope>>,
    pub(super) expression_bindings: Rc<FastMap<String, NamedColumn>>,
}

/// A scope without names, which allocates nothing.
impl Default for Scope {
    fn default() -> Self {
        EMPTY.with(Scope::clone)
    }
}

pub(super) struct CorrelationScope {
    scope: Scope,
    column_ids: ColumnIdSet,
}

impl CorrelationScope {
    pub(super) fn new(scope: Scope) -> Self {
        let is_bound = |name: &str| scope.expression_binding(name).is_some();
        let ranges = scope.range_vars.iter();
        let columns = scope.columns.iter().chain(scope.select_aliases.iter());
        let column_ids = (scope.pseudo_columns.iter())
            .chain(scope.expression_bindings.values())
            .chain(columns.filter(|named| !is_bound(&named.name)))
            .chain(
                ranges
                    .filter(|range| !is_bound(&range.name))
                    .flat_map(RangeVariable::all_columns),
            )
            .map(|named| named.column.id)
            .collect();
        Self { scope, column_ids }
    }

    pub(super) fn holds(&self, column: &r::ResolvedColumn) -> bool {
        self.column_ids.contains(column.id)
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

impl RangeVariable {
    pub(super) fn lookup(&self, name: &str) -> Lookup<'_> {
        self.columns
            .lookup(name)
            .or(self.pseudo_columns.lookup(name))
    }

    pub(super) fn all_columns(&self) -> impl Iterator<Item = &NamedColumn> + Clone {
        self.columns.iter().chain(self.pseudo_columns.iter())
    }
}

impl Named for RangeVariable {
    fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone)]
pub(super) struct NamedColumn {
    pub(super) name: Arc<str>,
    pub(super) column: r::ResolvedColumn,
    pub(super) is_explicit: bool,
    pub(super) is_value_table_column: bool,
    pub(super) has_implicit_value_table_fields: bool,
    pub(super) excluded_field_names: Vec<Arc<str>>,
}

impl NamedColumn {
    pub(super) fn explicit(name: impl Into<Arc<str>>, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            name: name.into(),
            column,
            is_explicit: true,
            is_value_table_column: false,
            has_implicit_value_table_fields: false,
            excluded_field_names: Vec::new(),
        }
    }

    pub(super) fn implicit(name: impl Into<Arc<str>>, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            is_explicit: false,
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
            is_explicit: source.is_explicit,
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

    /// Finds `name` among the fields that this column's value table adds to the scope.
    pub(super) fn lookup_field(&self, name: &str) -> Lookup<'_> {
        let mut excluded = self.excluded_field_names.iter();
        if !self.has_implicit_value_table_fields || excluded.any(|field| field.eq_ignore_case(name))
        {
            return Lookup::NotFound;
        }
        match struct_field_hits(&self.column.ty, name) {
            0 => Lookup::NotFound,
            1 => Lookup::FieldOf(&self.column),
            _ => Lookup::Ambiguous,
        }
    }

    pub(super) fn with_column(&self, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            column,
            ..self.clone()
        }
    }
}

impl Named for NamedColumn {
    fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Default)]
pub(super) struct NameList {
    names: Names<Vec<NamedColumn>>,
    /// The positions of the value table columns.
    value_tables: Vec<usize>,
}

impl NameList {
    pub(super) fn new(columns: Vec<NamedColumn>) -> Self {
        let is_value_table = |&at: &usize| columns[at].is_value_table_column;
        Self {
            value_tables: (0..columns.len()).filter(is_value_table).collect(),
            names: Names::new(columns),
        }
    }

    pub(super) fn lookup(&self, name: &str) -> Lookup<'_> {
        if is_internal_alias(name) {
            return Lookup::NotFound;
        }
        let mut positions = self.names.positions(name);
        match (positions.next(), positions.next()) {
            (None, _) => Lookup::NotFound,
            (Some(at), None) => Lookup::Column(&self.names[at]),
            (Some(_), Some(_)) => Lookup::Ambiguous,
        }
    }

    pub(super) fn push(&mut self, column: NamedColumn) {
        if column.is_value_table_column {
            self.value_tables.push(self.names.len());
        }
        self.names.push(column);
    }

    /// Whether the columns are one value table.
    pub(super) fn is_value_table(&self) -> bool {
        self.len() == 1 && self.value_tables.len() == 1
    }

    pub(super) fn value_tables(&self) -> impl Iterator<Item = &NamedColumn> {
        self.value_tables.iter().map(|&at| &self.names[at])
    }
}

impl Extend<NamedColumn> for NameList {
    fn extend<T: IntoIterator<Item = NamedColumn>>(&mut self, columns: T) {
        columns.into_iter().for_each(|column| self.push(column));
    }
}

impl Deref for NameList {
    type Target = Names<Vec<NamedColumn>>;

    fn deref(&self) -> &Self::Target {
        &self.names
    }
}

pub(super) type SharedNames = Rc<NameList>;

/// The columns of a FROM operand.
pub(super) struct TableNames {
    pub(super) columns: SharedNames,
    pub(super) pseudo_columns: SharedNames,
}

impl From<SharedNames> for TableNames {
    fn from(columns: SharedNames) -> Self {
        TableNames {
            columns,
            pseudo_columns: no_columns(),
        }
    }
}

/// What the first name of a path stands for.
pub(super) enum PathHead<'a> {
    RangeVariable(&'a RangeVariable),
    /// A select-list alias of the innermost scope.
    Alias(&'a NamedColumn),
    Other(Lookup<'a>),
}

/// What a name stands for.
pub(super) enum Lookup<'a> {
    Column(&'a NamedColumn),
    /// A field of the value table in this column.
    FieldOf(&'a r::ResolvedColumn),
    /// Nothing that may be read, with the error for it.
    AccessError(&'a str),
    Ambiguous,
    NotFound,
}

impl Lookup<'_> {
    /// What a name stands for that is looked up in two places.
    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Lookup::NotFound, found) | (found, Lookup::NotFound) => found,
            _ => Lookup::Ambiguous,
        }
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
            column.excluded_field_names.push(name.as_str().into());
        }
    }
    column
}

pub(super) fn is_internal_alias(name: &str) -> bool {
    name.starts_with('$')
}

pub(super) fn no_columns() -> SharedNames {
    EMPTY.with(|empty| Rc::clone(&empty.columns))
}

pub(super) fn shared_names(columns: impl IntoIterator<Item = NamedColumn>) -> SharedNames {
    let columns = Vec::from_iter(columns);
    if columns.is_empty() {
        no_columns()
    } else {
        Rc::new(NameList::new(columns))
    }
}

pub(super) fn columns_of(names: &[NamedColumn]) -> Vec<r::ResolvedColumn> {
    names.iter().map(|named| named.column.clone()).collect()
}

impl Analyzer<'_> {
    /// The scope of an operator over `columns`, within the enclosing query.
    pub(super) fn scope_of(&self, columns: SharedNames) -> Scope {
        Scope {
            columns,
            correlated: self.correlation.clone(),
            ..Scope::default()
        }
    }

    /// The scope of a FROM operand without an alias that names it.
    pub(super) fn operand_scope(
        &self,
        name: Option<String>,
        names: impl Into<TableNames>,
    ) -> Scope {
        let TableNames {
            mut columns,
            pseudo_columns,
        } = names.into();
        let Some(name) = name else {
            return self.scope_of(columns);
        };
        let value_table = columns.is_value_table();
        if value_table {
            columns = shared_names(columns.iter().map(|column| NamedColumn {
                name: name.as_str().into(),
                ..column.clone()
            }));
        }
        let range_variable = RangeVariable {
            name,
            columns: Rc::clone(&columns),
            pseudo_columns: Rc::clone(&pseudo_columns),
            value_table,
            pattern_variable: false,
        };
        Scope {
            range_vars: Rc::new(Names::new(vec![range_variable])),
            pseudo_columns,
            ..self.scope_of(columns)
        }
    }
}

impl Scope {
    /// This scope with `columns` as its columns, without the range variables and
    /// pseudo-columns that one of `names` shadows.
    pub(super) fn with_columns_shadowing(
        self,
        names: &[impl AsRef<str>],
        columns: SharedNames,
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
        let pseudo_columns = self.pseudo_columns.iter();
        let pseudo_columns = shared_names(
            pseudo_columns
                .filter(|entry| !shadowed(&entry.name))
                .cloned(),
        );
        Scope {
            columns,
            range_vars: Rc::new(Names::new(range_vars)),
            pseudo_columns,
            ..self
        }
    }

    pub(super) fn bind_expression(&mut self, name: &str, column: r::ResolvedColumn) {
        Rc::make_mut(&mut self.expression_bindings)
            .insert(name.to_lower(), NamedColumn::explicit(name, column));
    }

    pub(super) fn expression_binding(&self, name: &str) -> Option<&NamedColumn> {
        if self.expression_bindings.is_empty() {
            return None;
        }
        self.expression_bindings.get(&name.to_lower())
    }

    fn select_alias(&self, name: &str) -> Lookup<'_> {
        if self.expression_binding(name).is_some() {
            Lookup::NotFound
        } else {
            self.select_aliases.lookup(name)
        }
    }

    fn alias_error(&self, name: &str) -> Option<&str> {
        self.alias_errors
            .iter()
            .find(|(alias, _)| alias.eq_ignore_case(name))
            .map(|(_, message)| message.as_ref())
    }

    pub(super) fn local_range_var(&self, name: &str) -> Option<&RangeVariable> {
        if self.expression_binding(name).is_some() {
            return None;
        }
        self.range_vars.first(name)
    }

    /// What `name` stands for at the head of a path. At the innermost scope a select-list alias
    /// hides a range variable; at each outer scope a range variable hides an alias.
    pub(super) fn path_head(&self, name: &str) -> PathHead<'_> {
        match self.lookup_alias(name) {
            Lookup::NotFound => self.range_var_or_other(name),
            Lookup::Column(column) => PathHead::Alias(column),
            other => PathHead::Other(other),
        }
    }

    fn range_var_or_other(&self, name: &str) -> PathHead<'_> {
        let mut scope = self;
        loop {
            if let Some(local) = scope.local_range_var(name) {
                return PathHead::RangeVariable(local);
            }
            let found = scope.lookup_locally(name);
            match scope.correlated.as_deref() {
                Some(outer) if matches!(found, Lookup::NotFound) => scope = outer,
                _ => return PathHead::Other(found),
            }
        }
    }

    pub(super) fn range_var(&self, name: &str) -> Option<&RangeVariable> {
        match self.range_var_or_other(name) {
            PathHead::RangeVariable(range_var) => Some(range_var),
            _ => None,
        }
    }

    pub(super) fn has_name(&self, name: &str) -> bool {
        !matches!(self.path_head(name), PathHead::Other(Lookup::NotFound))
    }

    pub(super) fn lookup_from_column(&self, name: &str) -> Lookup<'_> {
        let column = match self.expression_binding(name) {
            Some(_) if is_internal_alias(name) => Lookup::NotFound,
            Some(binding) => Lookup::Column(binding),
            None => self.columns.lookup(name),
        };
        let found = column.or(self.pseudo_columns.lookup(name));
        if self.columns.value_tables.is_empty() || self.local_range_var(name).is_some() {
            return found;
        }
        (self.columns.value_tables())
            .filter(|column| self.expression_binding(&column.name).is_none())
            .fold(found, |found, column| found.or(column.lookup_field(name)))
    }

    fn lookup_alias(&self, name: &str) -> Lookup<'_> {
        match self.alias_error(name) {
            Some(message) => Lookup::AccessError(message),
            None => self.select_alias(name),
        }
    }

    /// What `name` stands for in this scope alone, other than a range variable.
    fn lookup_locally(&self, name: &str) -> Lookup<'_> {
        match self.lookup_alias(name) {
            Lookup::NotFound => self.lookup_from_column(name),
            found => found,
        }
    }

    pub(super) fn lookup_unqualified(&self, name: &str) -> Lookup<'_> {
        let mut scope = self;
        loop {
            let found = scope.lookup_locally(name);
            match scope.correlated.as_deref() {
                Some(outer) if matches!(found, Lookup::NotFound) => scope = outer,
                _ => return found,
            }
        }
    }

    pub(super) fn with_select_aliases(&self, select_columns: &SharedNames) -> Scope {
        Scope {
            select_aliases: Rc::clone(select_columns),
            alias_errors: EMPTY.with(|empty| Rc::clone(&empty.alias_errors)),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::index::INDEXED_LENGTH;
    use crate::analyzer::select::star::StarNames;

    #[test]
    fn expression_bindings_reuse_wide_scope_metadata_and_extend_one_overlay() {
        let original = Scope {
            columns: Rc::new(NameList::new(
                (0..1024).map(|id| named(id, format!("c{id}"))).collect(),
            )),
            select_aliases: Rc::new(NameList::new(vec![named(2000, "alias")])),
            ..Scope::default()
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
            matches!(visible.lookup_unqualified("C511"), Lookup::Column(named) if named.column.id == 3511)
        );
        assert!(
            matches!(original.lookup_unqualified("c511"), Lookup::Column(named) if named.column.id == 511)
        );
        let outer = visible.clone();
        visible.bind_expression("C511", named(4000, "C511").column);
        assert!(
            matches!(outer.lookup_unqualified("c511"), Lookup::Column(named) if named.column.id == 3511)
        );
        assert!(
            matches!(visible.lookup_unqualified("c511"), Lookup::Column(named) if named.column.id == 4000)
        );
        assert!(CorrelationScope::new(visible).holds(&named(4000, "C511").column));
    }

    #[test]
    fn expression_binding_shadowing_preserves_alias_errors_pseudo_ambiguity_and_internal_names() {
        let mut scope = Scope {
            columns: shared_names(vec![named(1, "x")]),
            select_aliases: shared_names(vec![named(2, "x")]),
            ..Scope::default()
        };
        scope.bind_expression("X", named(3, "X").column);
        assert!(matches!(scope.select_alias("x"), Lookup::NotFound));
        assert!(
            matches!(scope.lookup_unqualified("x"), Lookup::Column(named) if named.column.id == 3)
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
            ..Scope::default()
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
            matches!(scope.lookup_unqualified("v"), Lookup::Column(named) if named.column.id == 2)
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
        assert!(matches!(named.lookup_field("y"), Lookup::FieldOf(_)));

        named.has_implicit_value_table_fields = false;
        let replaced = named.with_column(r::ResolvedColumn::new(2, "q", "a", ty));
        let hidden = NameList::new(vec![replaced]);
        assert!(matches!(hidden[0].lookup_field("y"), Lookup::NotFound));
        assert_eq!(StarNames::of_columns(&hidden).count("x"), 0);
        assert_eq!(StarNames::of_columns(&hidden).count("y"), 1);
        assert!(
            matches!(hidden.lookup("a"), Lookup::Column(named) if !named.is_explicit && named.column.id == 2)
        );
    }

    #[test]
    fn a_star_expands_the_fields_of_a_value_table_only_of_a_struct_with_fields() {
        let field = |name: &str| crate::types::StructField {
            name: Some(name.to_string()),
            ty: Type::Int64,
        };
        let one_field = Type::Struct(vec![field("a")].into());
        let counts = |ty: Type| {
            let column = r::ResolvedColumn::new(1, "t", "v", ty);
            let names = NameList::new(vec![NamedColumn::value_table("v", column)]);
            ["v", "a"].map(|name| StarNames::of_columns(&names).count(name))
        };
        assert_eq!(counts(one_field.clone()), [0, 1]);
        assert_eq!(counts(Type::Struct(Vec::new().into())), [1, 0]);
        assert_eq!(counts(Type::Array(Arc::new(one_field))), [1, 0]);
    }

    #[test]
    fn using_hides_each_field_of_a_value_table_once() {
        let fields = ["x", "y"].map(|name| crate::types::StructField::named(name, Type::Int64));
        let ty = Type::Struct(fields.to_vec().into());
        let mut column = NamedColumn::value_table_of(r::ResolvedColumn::new(1, "t", "a", ty));
        for (using, hidden) in [
            (["X", "missing"], &["X"][..]),
            (["x", "missing"], &["X"]),
            (["x", "Y"], &["X", "Y"]),
        ] {
            column = exclude_using_fields(&column, &using.map(str::to_string));
            assert_eq!(
                column.excluded_field_names,
                hidden
                    .iter()
                    .map(|&name| name.into())
                    .collect::<Vec<Arc<str>>>()
            );
        }
    }

    fn named(id: usize, name: impl Into<Arc<str>>) -> NamedColumn {
        NamedColumn::explicit_of(r::ResolvedColumn::new(id, "t", name, Type::Int64))
    }

    #[test]
    fn namelist_construction_reuses_the_owned_column_buffer() {
        for count in [1, INDEXED_LENGTH - 1, INDEXED_LENGTH, INDEXED_LENGTH + 1] {
            let mut entries = Vec::with_capacity(count + 8);
            entries.extend((0..count).map(|index| named(index, format!("c{index}"))));
            let pointer = entries.as_ptr();
            let capacity = entries.capacity();
            let names = NameList::new(entries);
            assert_eq!(names.as_ptr(), pointer);
            assert_eq!(names.names.into_list().capacity(), capacity);
        }
    }

    #[test]
    fn correlated_lookup_walks_outer_scopes_and_honors_local_shadowing() {
        let mut scope = Scope {
            columns: Rc::new(NameList::new(vec![named(1, "x")])),
            range_vars: Rc::new(Names::new(vec![RangeVariable {
                name: "t".into(),
                columns: no_columns(),
                pseudo_columns: no_columns(),
                value_table: false,
                pattern_variable: false,
            }])),
            ..Scope::default()
        };
        for _ in 0..512 {
            scope = Scope {
                correlated: Some(Rc::new(CorrelationScope::new(scope))),
                ..Scope::default()
            };
        }
        assert!(
            matches!(scope.lookup_unqualified("X"), Lookup::Column(named) if named.column.id == 1)
        );
        assert!(scope.range_var("T").is_some());
        assert!(matches!(
            scope.lookup_unqualified("missing"),
            Lookup::NotFound
        ));
        assert!(scope.range_var("missing").is_none());

        scope.columns = Rc::new(NameList::new(vec![named(2, "x"), named(3, "t")]));
        assert!(
            matches!(scope.lookup_unqualified("x"), Lookup::Column(named) if named.column.id == 2)
        );
        assert!(scope.range_var("t").is_none());
        scope.select_aliases = Rc::new(NameList::new(vec![named(4, "x")]));
        assert!(
            matches!(scope.lookup_unqualified("x"), Lookup::Column(named) if named.column.id == 4)
        );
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
        let mut entries = (0..INDEXED_LENGTH)
            .map(|index| named(index, format!("c{index}")))
            .collect::<Vec<_>>();
        entries.push(named(INDEXED_LENGTH, "C63"));
        let names = NameList::new(entries);

        assert!(matches!(names.lookup("C0"), Lookup::Column(named) if named.column.id == 0));
        assert!(matches!(names.lookup("c63"), Lookup::Ambiguous));
        assert!(matches!(names.lookup("missing"), Lookup::NotFound));
        assert_eq!(StarNames::of_columns(&names).count("C0"), 1);
        assert_eq!(StarNames::of_columns(&names).count("c63"), 2);
        assert_eq!(StarNames::of_columns(&names).count("missing"), 0);
    }

    #[test]
    fn a_correlation_level_indexes_every_local_column_surface_but_not_its_outer_level() {
        let names = |id, name| Rc::new(NameList::new(vec![named(id, name)]));
        let outer = Rc::new(CorrelationScope::new(Scope {
            columns: names(6, "outer"),
            ..Scope::default()
        }));
        let level = CorrelationScope::new(Scope {
            columns: names(1, "column"),
            pseudo_columns: names(2, "pseudo"),
            select_aliases: names(3, "alias"),
            range_vars: Rc::new(Names::new(vec![RangeVariable {
                name: "range".into(),
                columns: names(4, "range_column"),
                pseudo_columns: names(5, "range_pseudo"),
                value_table: false,
                pattern_variable: false,
            }])),
            correlated: Some(Rc::clone(&outer)),
            ..Scope::default()
        });

        for id in 1..=5 {
            assert!(level.holds(&named(id, "probe").column));
        }
        assert!(!level.holds(&named(6, "probe").column));
        assert!(outer.holds(&named(6, "probe").column));
    }
}
