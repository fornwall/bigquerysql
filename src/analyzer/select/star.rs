use crate::analyzer::index::{NameIndex, Named};
use crate::analyzer::{
    Analyzer, ExprContext, NameList, Scope, SelectItem, SelectItemKind, SelectKind,
    is_internal_alias,
};
use crate::ascii::{self, AsciiCase as _, EqIgnoreCase as _, NameSet};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::hash::FastMap;
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::{StructField, Type};
use std::sync::Arc;

/// The validated EXCEPT and REPLACE lists of a star.
#[derive(Default)]
pub(in crate::analyzer) struct StarReplacements<'a> {
    excluded: NameSet<'a>,
    /// The REPLACE items by lowercased name.
    replaced: FastMap<String, SelectItem<'a>>,
}

impl<'a> StarReplacements<'a> {
    /// Adds what the star gives for one column or field: nothing where EXCEPT lists it, its
    /// REPLACE item, or `resolved`.
    fn expand(
        &mut self,
        name: Arc<str>,
        name_is_written: bool,
        resolved: impl FnOnce() -> r::Expr,
        span: Span,
        items: &mut Vec<SelectItem<'a>>,
    ) {
        if self.excluded.contains(&name) {
            return;
        }
        let replacement = self.replaced.remove(ascii::lower(&name).as_str());
        items.push(replacement.unwrap_or_else(|| SelectItem {
            name,
            resolved: resolved(),
            kind: SelectItemKind::Star {
                span,
                name_is_written,
                dot_star_source: None,
            },
        }));
    }

    pub(in crate::analyzer) fn expand_struct_fields(
        &mut self,
        span: Span,
        fields: &[StructField],
        source: &r::Expr,
        excluded_fields: &[Arc<str>],
        items: &mut Vec<SelectItem<'a>>,
    ) {
        for (field_idx, field) in fields.iter().enumerate() {
            let name: Arc<str> = match &field.name {
                Some(name) => name.as_str().into(),
                None => format!("$field{}", field_idx + 1).into(),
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
                field_expr_is_positional: false,
            };
            self.expand(name, false, get_field, span, items);
        }
    }
}

/// The names of the columns or fields a star expands to, which its modifiers may list.
pub(in crate::analyzer) struct StarNames<'a> {
    names: Vec<&'a str>,
    index: NameIndex,
}

impl Named for &str {
    fn name(&self) -> &str {
        self
    }
}

impl<'a> StarNames<'a> {
    fn new(names: impl Iterator<Item = &'a str>) -> Self {
        let names: Vec<&str> = names.collect();
        let index = NameIndex::new(&names);
        StarNames { names, index }
    }

    pub(in crate::analyzer) fn of_fields(fields: &'a [StructField]) -> Self {
        Self::new(fields.iter().filter_map(|field| field.name.as_deref()))
    }

    pub(in crate::analyzer) fn of_columns(columns: &'a NameList) -> Self {
        Self::new(columns.iter().flat_map(|column| {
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
        }))
    }

    /// How many of the names are `name`, counting no further than two.
    pub(in crate::analyzer) fn count(&self, name: &str) -> usize {
        match self.index.position(&self.names, name, 0) {
            None => 0,
            Some(first) => match self.index.position(&self.names, name, first + 1) {
                None => 1,
                Some(_) => 2,
            },
        }
    }
}

pub(in crate::analyzer) fn unpack_is_not_supported(unpack: &ast::Expr) -> Error {
    Error::feature_not_enabled(Some(unpack.span()), "Unpack expression is not supported")
}

/// The identifier of an EXCEPT or DROP item.
pub(in crate::analyzer) fn listed_identifier(
    item: &ast::IdentifierOrUnpack,
) -> Result<&ast::Identifier> {
    match item {
        ast::IdentifierOrUnpack::Identifier(identifier) => Ok(identifier),
        ast::IdentifierOrUnpack::Unpack(unpack) => Err(unpack_is_not_supported(unpack)),
    }
}

pub(in crate::analyzer) fn reject_star_without_columns(
    kind: SelectKind,
    scope: &Scope,
    span: Span,
) -> Result<()> {
    if kind == SelectKind::QueryWithoutFrom {
        return Err(Error::invalid_clause(
            Some(span),
            "SELECT * must have a FROM clause",
        ));
    }
    if scope.columns.is_empty() {
        return Err(Error::invalid_clause(
            Some(span),
            "SELECT * would expand to zero columns",
        ));
    }
    Ok(())
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn expand_star<'a>(
        &mut self,
        span: Span,
        star: &str,
        columns: &NameList,
        mut replacements: StarReplacements<'a>,
        items: &mut Vec<SelectItem<'a>>,
    ) -> Result<()> {
        let before = items.len();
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
            replacements.expand(
                Arc::clone(&nc.name),
                nc.name_is_written,
                column,
                span,
                items,
            );
        }
        if items.len() == before {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!("SELECT {star} expands to zero columns after applying EXCEPT"),
            ));
        }
        Ok(())
    }

    pub(in crate::analyzer) fn resolve_star_modifiers<'a>(
        &mut self,
        modifiers: &'a ast::StarModifiers,
        scope: &Scope,
        names: &StarNames<'_>,
        kind: SelectKind,
    ) -> Result<StarReplacements<'a>> {
        let mut replacements = StarReplacements::default();
        if let Some(except) = &modifiers.except {
            let excluded: Vec<_> = (except.columns.iter())
                .map(listed_identifier)
                .collect::<Result<_>>()?;
            for name in excluded {
                let literal = to_identifier_literal(&name.name);
                if is_internal_alias(&name.name) {
                    return Err(Error::invalid_clause_argument(
                        Some(name.span),
                        format!("Cannot use EXCEPT with internal alias {literal}"),
                    ));
                }
                if names.count(&name.name) == 0 {
                    return Err(Error::name_not_found(
                        Some(name.span),
                        format!("Column {literal} in SELECT * EXCEPT list does not exist"),
                    ));
                }
                if !replacements.excluded.insert(&name.name) {
                    return Err(Error::duplicate_name(
                        Some(name.span),
                        format!("Duplicate column {literal} in SELECT * EXCEPT list"),
                    ));
                }
            }
        }

        for item in &modifiers.replace_items {
            let literal = to_identifier_literal(&item.name.name);
            let name: Arc<str> = item.name.name.as_str().into();
            let context = ExprContext {
                top_level_alias: Some(Arc::clone(&name)),
                top_level_expr: Some(item.expr.unparenthesized().span()),
                ..kind.expr_context()
            };
            let resolved = self.in_context(context, |a| a.resolve_expr(&item.expr, scope))?;
            if self.reads_analytic(&resolved) {
                return Err(Error::invalid_clause(
                    Some(item.expr.span()),
                    "Cannot use analytic functions inside SELECT * REPLACE",
                ));
            }
            if is_internal_alias(&item.name.name) {
                return Err(Error::invalid_clause_argument(
                    Some(item.span),
                    format!("Cannot use REPLACE with internal alias {literal}"),
                ));
            }
            if replacements.excluded.contains(&item.name.name) {
                return Err(Error::invalid_clause_argument(
                    Some(item.name.span),
                    format!("Column {literal} cannot occur in both SELECT * EXCEPT and REPLACE"),
                ));
            }
            match names.count(&item.name.name) {
                0 => {
                    return Err(Error::name_not_found(
                        Some(item.name.span),
                        format!("Column {literal} in SELECT * REPLACE list does not exist"),
                    ));
                }
                1 => {}
                _ => {
                    return Err(Error::name_ambiguous(
                        Some(item.name.span),
                        format!("Column {literal} in SELECT * REPLACE list is ambiguous"),
                    ));
                }
            }
            let replacement = SelectItem {
                name,
                resolved,
                kind: SelectItemKind::Expr {
                    ast: &item.expr,
                    group_by_modifier_calls: None,
                    is_dot_star_replacement: false,
                },
            };
            let key = item.name.name.to_lower();
            if replacements.replaced.insert(key, replacement).is_some() {
                return Err(Error::duplicate_name(
                    Some(item.name.span),
                    format!("Duplicate column {literal} in SELECT * REPLACE list"),
                ));
            }
        }
        Ok(replacements)
    }
}
