use crate::analyzer::index::Names;
use crate::analyzer::{
    Analyzer, ExprContext, NameList, Scope, SelectItem, SelectItemKind, SelectKind,
    is_internal_alias, numbered_name,
};
use crate::ascii::{AsciiCase as _, CaseInsensitiveName};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::hash::HashMap;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::{StructField, Type};
use std::cell::Cell;
use std::sync::Arc;

/// The names that the validated EXCEPT and REPLACE lists of a star hold: none for a name of EXCEPT,
/// and for one of REPLACE the item for the only column of that name.
#[derive(Default)]
pub(crate) struct StarReplacements<'a>(
    HashMap<CaseInsensitiveName<'a>, Cell<Option<SelectItem<'a>>>>,
);

impl<'a> StarReplacements<'a> {
    /// Adds what the star gives for one column or field: nothing where EXCEPT lists it, its
    /// REPLACE item, or `resolved`.
    fn expand(
        &self,
        name: Arc<str>,
        is_explicit: bool,
        resolved: impl FnOnce() -> r::Expr,
        span: Span,
        items: &mut Vec<SelectItem<'a>>,
    ) {
        if let Some(replacement) = self.0.get(&CaseInsensitiveName(&name)) {
            items.extend(replacement.take());
            return;
        }
        items.push(SelectItem {
            name,
            resolved: resolved(),
            kind: SelectItemKind::Star {
                span,
                is_explicit,
                dot_star_source: None,
            },
        });
    }

    pub(crate) fn expand_struct_fields(
        &self,
        span: Span,
        fields: &[StructField],
        source: &r::Expr,
        excluded_fields: &[Arc<str>],
        items: &mut Vec<SelectItem<'a>>,
    ) {
        for (field_idx, field) in fields.iter().enumerate() {
            let name: Arc<str> = match &field.name {
                Some(name) => name.as_str().into(),
                None => numbered_name("$field", field_idx + 1),
            };
            if excluded_fields
                .iter()
                .any(|hidden| hidden.eq_ignore_case(&name))
            {
                continue;
            }
            let get_field = || r::Expr::GetStructField {
                ty: field.ty.clone(),
                expr: Box::new(source.clone()),
                field_idx,
            };
            self.expand(name, false, get_field, span, items);
        }
    }
}

/// The names of the columns or fields a star expands to, which its modifiers may list.
pub(crate) type StarNames<'a> = Names<Vec<&'a str>>;

impl<'a> StarNames<'a> {
    pub(crate) fn of_fields(fields: &'a [StructField]) -> Self {
        let names = fields.iter().filter_map(|field| field.name.as_deref());
        Self::new(names.collect())
    }

    pub(crate) fn of_columns(columns: &'a NameList) -> Self {
        let names = columns.iter().flat_map(|column| {
            let fields = match &column.column.ty {
                Type::Struct(fields) if column.is_value_table_column => &fields[..],
                _ => &[],
            };
            let hidden = &column.excluded_field_names;
            let field_names = fields.iter().filter_map(|field| field.name.as_deref());
            fields
                .is_empty()
                .then_some(&*column.name)
                .into_iter()
                .chain(field_names.filter(|name| !hidden.iter().any(|h| h.eq_ignore_case(name))))
        });
        Self::new(names.collect())
    }

    /// How many of the names are `name`, counting no further than two.
    pub(crate) fn count(&self, name: &str) -> usize {
        self.positions(name).take(2).count()
    }
}

pub(crate) fn unpack_is_not_supported(unpack: Span) -> Error {
    invalid!(unpack, "Unpack expression (**) is not supported")
}

/// The identifier an EXCEPT, DROP or BY NAME ON list names.
pub(crate) fn listed_identifier(item: &ast::IdentifierOrUnpack) -> Result<&ast::Identifier> {
    match item {
        ast::IdentifierOrUnpack::Identifier(identifier) => Ok(identifier),
        ast::IdentifierOrUnpack::Unpack(unpack) => Err(unpack_is_not_supported(unpack.span())),
    }
}

impl Analyzer<'_> {
    /// Adds the columns of `scope`, or for `alias.*` those of the `range` that the alias names.
    pub(crate) fn expand_star<'a>(
        &mut self,
        star: &'a ast::Star,
        range: Option<&NameList>,
        scope: &Scope,
        kind: SelectKind,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        let span = star.span;
        let (written, columns) = match range {
            Some(columns) => (".*", columns),
            None if kind == SelectKind::QueryWithoutFrom => {
                reject!(span, "SELECT * must have a FROM clause");
            }
            None if scope.columns.is_empty() => {
                reject!(span, "SELECT * would expand to zero columns");
            }
            None => ("*", &*scope.columns),
        };
        let modifiers = star.modifiers.as_deref();
        let names = || StarNames::of_columns(columns);
        let replacements = self.resolve_star_modifiers(modifiers, &names, scope, kind)?;
        let before = items.len();
        items.reserve(columns.len());
        for nc in columns.iter() {
            if nc.is_value_table_column {
                self.recorded_column_access.insert(nc.column.id);
            }
            if nc.is_value_table_column
                && let Type::Struct(fields) = &nc.column.ty
                && !fields.is_empty()
            {
                replacements.expand_struct_fields(
                    span,
                    fields,
                    &self.column_ref(&nc.column),
                    &nc.excluded_field_names,
                    items,
                );
                continue;
            }
            let column = || self.column_ref(&nc.column);
            replacements.expand(Arc::clone(&nc.name), nc.is_explicit, column, span, items);
        }
        if items.len() == before {
            reject!(
                span,
                "SELECT {written} expands to zero columns after applying EXCEPT"
            );
        }
        let mut expanded = items[before..].iter();
        expanded.try_for_each(|item| self.reject_missing_call(kind, item))
    }

    pub(crate) fn resolve_star_modifiers<'a, 'n>(
        &mut self,
        modifiers: Option<&'a ast::StarModifiers>,
        names: &dyn Fn() -> StarNames<'n>,
        scope: &Scope,
        kind: SelectKind,
    ) -> Result<StarReplacements<'a>> {
        let mut replacements = StarReplacements::default();
        let Some(modifiers) = modifiers else {
            return Ok(replacements);
        };
        let names = names();
        if let Some(except) = &modifiers.except {
            let excluded: Vec<_> = (except.columns.iter())
                .map(listed_identifier)
                .collect::<Result<_>>()?;
            for name in excluded {
                let literal = || to_identifier_literal(&name.name);
                if is_internal_alias(&name.name) {
                    reject!(
                        name.span,
                        "Cannot use EXCEPT with internal alias {}",
                        literal()
                    );
                }
                if names.count(&name.name) == 0 {
                    return Err(Error::name_not_found(
                        name.span,
                        format!(
                            "Column {} in SELECT * EXCEPT list does not exist",
                            literal()
                        ),
                    ));
                }
                let listed = CaseInsensitiveName(&name.name);
                if replacements.0.insert(listed, Cell::default()).is_some() {
                    reject!(
                        name.span,
                        "Duplicate column {} in SELECT * EXCEPT list",
                        literal()
                    );
                }
            }
        }

        for item in &modifiers.replace_items {
            let literal = || to_identifier_literal(&item.name.name);
            let name = Arc::clone(&item.name.name);
            let context = ExprContext {
                select_item: Some((item.expr.span(), Arc::clone(&name))),
                ..kind.expr_context()
            };
            let (resolved, trace) = self.resolve_traced(context, &item.expr, scope)?;
            if self.expr_calls(&resolved).analytic {
                reject!(
                    item.expr.span(),
                    "Cannot use analytic functions inside SELECT * REPLACE"
                );
            }
            if is_internal_alias(&item.name.name) {
                reject!(
                    item.span,
                    "Cannot use REPLACE with internal alias {}",
                    literal()
                );
            }
            let replacement = SelectItem {
                name,
                resolved,
                kind: SelectItemKind::Expr {
                    ast: &item.expr,
                    order: None,
                    group_by_modifier_calls: None,
                    trace,
                },
            };
            let name = CaseInsensitiveName(&item.name.name);
            let listed = (replacements.0).insert(name, Cell::new(Some(replacement)));
            match listed.map(Cell::into_inner) {
                None => {}
                Some(None) => reject!(
                    item.name.span,
                    "Column {} cannot occur in both SELECT * EXCEPT and REPLACE",
                    literal()
                ),
                Some(Some(_)) => reject!(
                    item.name.span,
                    "Duplicate column {} in SELECT * REPLACE list",
                    literal()
                ),
            }
            match names.count(&item.name.name) {
                0 => {
                    return Err(Error::name_not_found(
                        item.name.span,
                        format!(
                            "Column {} in SELECT * REPLACE list does not exist",
                            literal()
                        ),
                    ));
                }
                1 => {}
                _ => reject!(
                    item.name.span,
                    "Column {} in SELECT * REPLACE list is ambiguous",
                    literal()
                ),
            }
        }
        Ok(replacements)
    }
}
