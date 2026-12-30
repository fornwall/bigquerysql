use super::Analyzer;
use super::index::{Named, Names};
use super::match_recognize::MatchList;
use super::prune::ColumnIdSet;
use crate::ascii::AsciiCase as _;
use crate::error::{Error, Result};
use crate::resolved as r;
use crate::types::Type;
use std::borrow::Cow;
use std::fmt::NumBuffer;
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

thread_local! {
    static EMPTY: Scope = Scope {
        range_vars: Rc::default(),
        columns: Rc::default(),
        pseudo_columns: Rc::default(),
        select_aliases: Rc::default(),
        name_errors: Rc::default(),
        correlated: None,
        variables: Rc::default(),
        match_list: None,
    };
}

#[derive(Clone)]
pub(super) struct Scope {
    pub(super) range_vars: Rc<Names<Vec<RangeVariable>>>,
    pub(super) columns: SharedNames,
    pub(super) pseudo_columns: SharedNames,
    pub(super) select_aliases: SharedNames,
    /// The names that may not be read here, with the error of each.
    pub(super) name_errors: Rc<Vec<(String, Cow<'static, str>)>>,
    pub(super) correlated: Option<Rc<CorrelationScope>>,
    /// The variables of each `WITH` expression around this one in the query block.
    pub(super) variables: Rc<Vec<SharedNames>>,
    pub(super) match_list: Option<MatchList>,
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
        Self {
            column_ids: scope.column_ids(),
            scope,
        }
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
    pub(super) name: Arc<str>,
    pub(super) columns: SharedNames,
    pub(super) pseudo_columns: SharedNames,
    pub(super) pattern_variable: bool,
}

impl RangeVariable {
    /// Stands for the rows of the value table that has only `column`.
    pub(super) fn of_value_table(column: NamedColumn) -> Self {
        RangeVariable {
            name: Arc::clone(&column.name),
            columns: shared_names([column]),
            pseudo_columns: no_columns(),
            pattern_variable: false,
        }
    }

    /// The one column of a range variable that stands for the rows of a value table.
    pub(super) fn value_table(&self) -> Option<&NamedColumn> {
        let is_value_table = !self.pattern_variable && self.columns.is_value_table();
        is_value_table.then(|| &self.columns[0])
    }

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
    /// Whether an alias hides what a name would find here: the fields of a value table, or another
    /// column itself.
    pub(super) hidden: bool,
    /// Whether this value table is a column of the rows also where no other column is left.
    pub(super) stays_column: bool,
    pub(super) excluded_field_names: Vec<Arc<str>>,
}

impl NamedColumn {
    pub(super) fn explicit(name: impl Into<Arc<str>>, column: r::ResolvedColumn) -> Self {
        NamedColumn {
            name: name.into(),
            column,
            is_explicit: true,
            is_value_table_column: false,
            hidden: false,
            stays_column: false,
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
            ..Self::implicit(name, column)
        }
    }

    /// This column in a list that an operator writes anew, where the fields of a value table are
    /// found again.
    pub(super) fn listed_anew(&self) -> Self {
        NamedColumn {
            hidden: self.hidden && !self.is_value_table_column,
            stays_column: true,
            ..self.clone()
        }
    }

    pub(super) fn value_table_of(column: r::ResolvedColumn) -> Self {
        Self::value_table(Arc::clone(&column.name), column)
    }

    /// Finds `name` among the fields that this column's value table adds to the scope.
    pub(super) fn lookup_field(&self, name: &str) -> Lookup<'_> {
        let mut excluded = self.excluded_field_names.iter();
        if !self.is_value_table_column
            || self.hidden
            || excluded.any(|field| field.eq_ignore_case(name))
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

    fn shared(columns: Vec<NamedColumn>) -> SharedNames {
        if columns.is_empty() {
            no_columns()
        } else {
            Rc::new(Self::new(columns))
        }
    }

    pub(super) fn lookup(&self, name: &str) -> Lookup<'_> {
        if is_internal_alias(name) {
            return Lookup::NotFound;
        }
        let hidden = |at: usize| self.names[at].hidden && !self.names[at].is_value_table_column;
        let mut positions = self.names.positions(name).filter(|&at| !hidden(at));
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
        self.len() == 1 && self.value_tables.len() == 1 && !self.names[0].stays_column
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

impl From<Scope> for TableNames {
    fn from(scope: Scope) -> Self {
        TableNames {
            columns: scope.columns,
            pseudo_columns: scope.pseudo_columns,
        }
    }
}

/// What a name stands for.
#[derive(Clone, Copy)]
pub(super) enum Lookup<'a> {
    /// A variable of a `WITH` expression.
    Variable(&'a NamedColumn),
    /// A column of the select list.
    Alias(&'a NamedColumn),
    Range(&'a RangeVariable),
    Column(&'a NamedColumn),
    /// A field of the value table in this column.
    FieldOf(&'a r::ResolvedColumn),
    /// Nothing that may be read, with the error for it.
    AccessError(&'a str),
    Ambiguous,
    NotFound,
}

impl<'a> Lookup<'a> {
    /// The column that is all the name stands for.
    pub(super) fn column(self) -> Option<&'a NamedColumn> {
        match self {
            Lookup::Variable(named) | Lookup::Alias(named) | Lookup::Column(named) => Some(named),
            Lookup::Range(range) => range.value_table(),
            Lookup::FieldOf(_) | Lookup::AccessError(_) | Lookup::Ambiguous | Lookup::NotFound => {
                None
            }
        }
    }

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

pub(super) fn exclude_using_fields(column: &NamedColumn, using: &[&str]) -> NamedColumn {
    let mut column = column.listed_anew();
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
            column.excluded_field_names.push((*name).into());
        }
    }
    column
}

pub(super) fn is_internal_alias(name: &str) -> bool {
    name.starts_with('$')
}

/// The name GoogleSQL makes from `prefix` and `number` for what a query does not name.
pub(super) fn numbered_name(prefix: &str, number: usize) -> Arc<str> {
    let mut name = String::with_capacity(32);
    name.push_str(prefix);
    name.push_str(number.format_into(&mut NumBuffer::new()));
    name.into()
}

pub(super) fn no_columns() -> SharedNames {
    EMPTY.with(|empty| Rc::clone(&empty.columns))
}

pub(super) fn shared_names(columns: impl IntoIterator<Item = NamedColumn>) -> SharedNames {
    NameList::shared(Vec::from_iter(columns))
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
    pub(super) fn operand_scope(&self, name: Option<Arc<str>>, names: TableNames) -> Scope {
        let TableNames {
            mut columns,
            pseudo_columns,
        } = names;
        let Some(name) = name else {
            return self.scope_of(columns);
        };
        if columns.is_value_table() {
            columns = shared_names(columns.iter().map(|column| NamedColumn {
                name: Arc::clone(&name),
                ..column.clone()
            }));
        }
        let range_variable = RangeVariable {
            name,
            columns: Rc::clone(&columns),
            pseudo_columns: Rc::clone(&pseudo_columns),
            pattern_variable: false,
        };
        Scope {
            range_vars: Rc::new(Names::new(vec![range_variable])),
            pseudo_columns,
            ..self.scope_of(columns)
        }
    }

    /// The scope of rows that `alias` names, whose names `inner` had. A column that its name did
    /// not find there, and the field of a value table, is hidden.
    pub(super) fn aliased_scope(&self, alias: &Arc<str>, inner: Scope) -> Scope {
        let range_vars = Rc::clone(&inner.range_vars);
        let mut names = TableNames::from(inner);
        if names.columns.is_value_table() {
            return self.operand_scope(Some(Arc::clone(alias)), names);
        }
        let hides = |column: &NamedColumn| {
            column.is_value_table_column || range_vars.first(&column.name).is_some()
        };
        if names.columns.iter().any(hides) {
            names.columns = shared_names(names.columns.iter().map(|column| NamedColumn {
                hidden: column.hidden || hides(column),
                ..column.clone()
            }));
        }
        let mut scope = self.operand_scope(Some(Arc::clone(alias)), names);
        let excludes = |column: &NamedColumn| !column.excluded_field_names.is_empty();
        if scope.columns.iter().any(excludes) {
            let mut range = scope.range_vars[0].clone();
            range.columns = shared_names(range.columns.iter().map(|column| NamedColumn {
                excluded_field_names: Vec::new(),
                ..column.clone()
            }));
            scope.range_vars = Rc::new(Names::new(vec![range]));
        }
        scope
    }
}

impl Scope {
    pub(super) fn column_ids(&self) -> ColumnIdSet {
        let ranges = self.range_vars.iter();
        let variables = self.variables.iter();
        (self.columns.iter())
            .chain(self.pseudo_columns.iter())
            .chain(self.select_aliases.iter())
            .chain(variables.flat_map(|variables| variables.iter()))
            .chain(ranges.flat_map(RangeVariable::all_columns))
            .map(|named| &named.column)
            .collect()
    }

    /// This scope with `columns` as its columns, without the range variables and
    /// pseudo-columns that one of `names` shadows.
    pub(super) fn with_columns_shadowing(
        self,
        names: &Names<Vec<&str>>,
        columns: SharedNames,
    ) -> Scope {
        let shadowed = |candidate: &str| names.first(candidate).is_some();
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

    /// The names of this scope followed by those of `other`. `duplicate` gives the error for a
    /// range variable of a name that both have.
    pub(super) fn append(
        mut self,
        other: &Scope,
        duplicate: impl FnOnce(&str) -> Error,
    ) -> Result<Scope> {
        let mut added = other.range_vars.iter();
        if let Some(range_var) = added.find(|added| self.range_vars.first(&added.name).is_some()) {
            return Err(duplicate(&range_var.name));
        }
        Rc::make_mut(&mut self.range_vars).extend(other.range_vars.iter().cloned());
        Rc::make_mut(&mut self.columns).extend(other.columns.iter().map(NamedColumn::listed_anew));
        if !other.pseudo_columns.is_empty() {
            Rc::make_mut(&mut self.pseudo_columns).extend(other.pseudo_columns.iter().cloned());
        }
        Ok(self)
    }

    /// What `name` stands for here, or else in the enclosing queries.
    pub(super) fn lookup(&self, name: &str) -> Lookup<'_> {
        let mut found = self.lookup_here(name);
        let mut scope = self;
        while matches!(found, Lookup::NotFound)
            && let Some(outer) = scope.correlated.as_deref()
        {
            found = outer.lookup_from_subquery(name);
            scope = outer;
        }
        found
    }

    /// What `name` stands for in an expression subquery of this scope.
    fn lookup_from_subquery(&self, name: &str) -> Lookup<'_> {
        match (self.lookup_here(name), self.match_list) {
            (found @ (Lookup::NotFound | Lookup::Ambiguous), _) => found,
            (_, Some(MatchList::Define)) => Lookup::AccessError(
                "Correlated access to MATCH_RECOGNIZE columns in the DEFINE clause is not allowed",
            ),
            (_, Some(MatchList::MeasuresAggregate)) => Lookup::AccessError(
                "Correlated access to MATCH_RECOGNIZE columns in the MEASURES clause is not allowed",
            ),
            (Lookup::Range(range), _) if range.pattern_variable => Lookup::AccessError(
                "Pattern variables can only be referenced in the same MATCH_RECOGNIZE clause \
                 defining them directly without subqueries",
            ),
            (found, _) => found,
        }
    }

    fn lookup_here(&self, name: &str) -> Lookup<'_> {
        for variables in self.variables.iter().rev() {
            match variables.lookup(name) {
                Lookup::NotFound => {}
                Lookup::Column(variable) => return Lookup::Variable(variable),
                ambiguous => return ambiguous,
            }
        }
        let mut errors = self.name_errors.iter();
        if let Some((_, message)) = errors.find(|(unreadable, _)| unreadable.eq_ignore_case(name)) {
            return Lookup::AccessError(message);
        }
        match self.select_aliases.lookup(name) {
            Lookup::NotFound => {}
            Lookup::Column(alias) => return Lookup::Alias(alias),
            ambiguous => return ambiguous,
        }
        match self.range_vars.first(name) {
            Some(range) => Lookup::Range(range),
            None => self.lookup_column(name),
        }
    }

    /// What `name` stands for among the columns of the FROM clause.
    pub(super) fn lookup_column(&self, name: &str) -> Lookup<'_> {
        let found = (self.columns.lookup(name)).or(self.pseudo_columns.lookup(name));
        if self.columns.value_tables.is_empty() || self.range_vars.first(name).is_some() {
            return found;
        }
        (self.columns.value_tables())
            .fold(found, |found, column| found.or(column.lookup_field(name)))
    }

    /// The scope for the arguments of an aggregate or analytic call in this scope: that of the
    /// `ungrouped` rows, if the call aggregates them, without the variables of this one.
    pub(super) fn arguments_scope(&self, ungrouped: Option<&Scope>) -> Scope {
        let mut arguments = ungrouped.unwrap_or(self).clone();
        let errors = match ungrouped {
            Some(_) => &self.name_errors[..],
            None => &[],
        };
        if self.variables.is_empty() && errors.is_empty() {
            return arguments;
        }
        let variables = self
            .variables
            .iter()
            .rev()
            .flat_map(|names| names.iter().rev());
        let variables = variables.map(|variable| {
            let message = format!(
                "Column '{}' is introduced by WITH. Columns introduced by WITH cannot be used in \
                 the arguments to aggregate or analytic functions.",
                variable.name
            );
            (variable.name.to_string(), message.into())
        });
        let own = errors.iter().chain(arguments.name_errors.iter()).cloned();
        arguments.name_errors = Rc::new(variables.chain(own).collect());
        arguments.variables = Rc::default();
        arguments
    }

    pub(super) fn with_select_aliases(&self, select_columns: &SharedNames) -> Scope {
        Scope {
            select_aliases: Rc::clone(select_columns),
            name_errors: EMPTY.with(|empty| Rc::clone(&empty.name_errors)),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::select::star::StarNames;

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
        let mut named = exclude_using_fields(&NamedColumn::value_table("a", column), &["x"]);
        assert!(matches!(named.lookup_field("y"), Lookup::FieldOf(_)));

        named.hidden = true;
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
            column = exclude_using_fields(&column, &using);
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
