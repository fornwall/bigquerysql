use crate::analyzer::{
    Analyzer, ExprContext, NameList, Scope, SelectForm, SelectItem, SelectItemKind,
    is_internal_alias, scope,
};
use crate::ascii::CaseInsensitiveName;
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use crate::types::Type;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default)]
pub(in crate::analyzer) struct StarReplacements<'a> {
    pub(in crate::analyzer) excluded: HashSet<CaseInsensitiveName<'a>>,
    pub(in crate::analyzer) replaced:
        HashMap<CaseInsensitiveName<'a>, Cell<Option<SelectItem<'a>>>>,
}

impl<'a> StarReplacements<'a> {
    fn is_excluded(&self, name: &str) -> bool {
        self.excluded.contains(&CaseInsensitiveName(name))
    }

    fn take_replacement(&self, name: &str) -> Option<SelectItem<'a>> {
        self.replaced.get(&CaseInsensitiveName(name)).map(|slot| {
            slot.take()
                .expect("a validated REPLACE name expands exactly once")
        })
    }

    pub(in crate::analyzer) fn expand_struct_fields(
        &mut self,
        span: Span,
        fields: &[crate::types::StructField],
        source: r::Expr,
        excluded_fields: &[Arc<str>],
        items: &mut Vec<SelectItem<'a>>,
    ) {
        for (idx, field) in fields.iter().enumerate() {
            let name: Arc<str> = match &field.name {
                Some(name) => name.as_str().into(),
                None => format!("$field{}", idx + 1).into(),
            };
            if excluded_fields
                .iter()
                .any(|excluded| excluded.eq_ignore_case(&name))
                || self.is_excluded(&name)
            {
                continue;
            }
            if let Some(replacement) = self.take_replacement(&name) {
                items.push(replacement);
                continue;
            }
            items.push(SelectItem {
                name,
                resolved: r::Expr::GetStructField {
                    ty: field.ty.clone(),
                    expr: Box::new(source.clone()),
                    field_idx: idx,
                    field_expr_is_positional: false,
                },
                kind: SelectItemKind::Star {
                    span,
                    name_is_written: false,
                    dot_star_source: None,
                },
            });
        }
    }
}

pub(in crate::analyzer) enum StarDomain<'a> {
    Columns(&'a NameList),
    Fields(&'a [crate::types::StructField]),
    Indexed(HashMap<CaseInsensitiveName<'a>, usize>),
}

impl<'a> StarDomain<'a> {
    pub(in crate::analyzer) fn columns(columns: &'a NameList) -> Self {
        let mut expands_fields = false;
        let width: usize = columns
            .iter()
            .map(|column| match &column.column.ty {
                Type::Struct(fields) if column.is_value_table_column && !fields.is_empty() => {
                    expands_fields = true;
                    fields.len()
                }
                _ => 1,
            })
            .sum();
        if !expands_fields || width < scope::NAME_INDEX_THRESHOLD {
            return Self::Columns(columns);
        }
        let mut names = HashMap::with_capacity(width);
        for column in columns.iter() {
            if column.is_value_table_column
                && let Type::Struct(fields) = &column.column.ty
                && !fields.is_empty()
            {
                for field in fields.iter() {
                    if let Some(name) = field.name.as_deref()
                        && !name.is_empty()
                        && !column
                            .excluded_field_names
                            .iter()
                            .any(|excluded| excluded.eq_ignore_case(name))
                    {
                        count_name(&mut names, name);
                    }
                }
            } else if !column.name.is_empty() {
                count_name(&mut names, &column.name);
            }
        }
        Self::Indexed(names)
    }

    pub(in crate::analyzer) fn fields(fields: &'a [crate::types::StructField]) -> Self {
        if fields.len() < scope::NAME_INDEX_THRESHOLD {
            return Self::Fields(fields);
        }
        let mut names = HashMap::with_capacity(fields.len());
        for name in fields.iter().filter_map(|field| field.name.as_deref()) {
            count_name(&mut names, name);
        }
        Self::Indexed(names)
    }

    fn count(&self, name: &str) -> usize {
        match self {
            StarDomain::Columns(columns) => scope::star_column_count(columns, name),
            StarDomain::Fields(fields) => fields
                .iter()
                .filter(|field| {
                    field
                        .name
                        .as_deref()
                        .is_some_and(|field_name| field_name.eq_ignore_case(name))
                })
                .count(),
            StarDomain::Indexed(names) => {
                names.get(&CaseInsensitiveName(name)).copied().unwrap_or(0)
            }
        }
    }
}

fn count_name<'a>(names: &mut HashMap<CaseInsensitiveName<'a>, usize>, name: &'a str) {
    *names.entry(CaseInsensitiveName(name)).or_default() += 1;
}

pub(in crate::analyzer) fn unpack_is_not_supported(unpack: &ast::Expr) -> Error {
    Error::feature_not_enabled(Some(unpack.span()), "Unpack expression is not supported")
}

pub(in crate::analyzer) fn reject_star_without_columns(
    has_from: bool,
    scope: &Scope,
    span: crate::Span,
) -> Result<()> {
    if !has_from {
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
        span: crate::Span,
        spelling: &str,
        columns: &NameList,
        replacements: &mut StarReplacements<'a>,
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
                    self.column_ref(&nc.column),
                    &nc.excluded_field_names,
                    items,
                );
                continue;
            }
            if replacements.is_excluded(&nc.name) {
                continue;
            }
            if let Some(replacement) = replacements.take_replacement(&nc.name) {
                items.push(replacement);
                continue;
            }
            items.push(SelectItem {
                name: Arc::clone(&nc.name),
                resolved: self.column_ref(&nc.column),
                kind: SelectItemKind::Star {
                    span,
                    name_is_written: nc.name_is_written,
                    dot_star_source: None,
                },
            });
        }
        if items.len() == before {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!("SELECT {spelling} expands to zero columns after applying EXCEPT"),
            ));
        }
        Ok(())
    }

    pub(in crate::analyzer) fn resolve_star_modifiers<'a>(
        &mut self,
        modifiers: &'a ast::StarModifiers,
        scope: &Scope,
        domain: StarDomain<'_>,
        form: SelectForm,
    ) -> Result<StarReplacements<'a>> {
        let mut replacements = StarReplacements {
            excluded: HashSet::with_capacity(
                modifiers
                    .except
                    .as_ref()
                    .map_or(0, |except| except.columns.len()),
            ),
            replaced: HashMap::with_capacity(modifiers.replace_items.len()),
        };
        if let Some(except) = &modifiers.except {
            if let Some(unpack) = except.columns.iter().find_map(|column| match column {
                ast::IdentifierOrUnpack::Identifier(_) => None,
                ast::IdentifierOrUnpack::Unpack(unpack) => Some(unpack),
            }) {
                return Err(unpack_is_not_supported(unpack));
            }
            for name in except.columns.iter().filter_map(|column| match column {
                ast::IdentifierOrUnpack::Identifier(id) => Some(id),
                ast::IdentifierOrUnpack::Unpack(_) => None,
            }) {
                let literal = to_identifier_literal(&name.name);
                if is_internal_alias(&name.name) {
                    return Err(Error::invalid_clause_argument(
                        Some(name.span),
                        format!("Cannot use EXCEPT with internal alias {literal}"),
                    ));
                }
                if domain.count(&name.name) == 0 {
                    return Err(Error::name_not_found(
                        Some(name.span),
                        format!("Column {literal} in SELECT * EXCEPT list does not exist"),
                    ));
                }
                if replacements.is_excluded(&name.name) {
                    return Err(Error::duplicate_name(
                        Some(name.span),
                        format!("Duplicate column {literal} in SELECT * EXCEPT list"),
                    ));
                }
                replacements
                    .excluded
                    .insert(CaseInsensitiveName(&name.name));
            }
        }

        for item in &modifiers.replace_items {
            let literal = to_identifier_literal(&item.name.name);
            let name: Arc<str> = item.name.name.as_str().into();
            let context = ExprContext {
                top_level_alias: Some(Arc::clone(&name)),
                top_level_expr: Some(item.expr.unparenthesized().span()),
                ..form.expr_context()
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
            if replacements.is_excluded(&item.name.name) {
                return Err(Error::invalid_clause_argument(
                    Some(item.name.span),
                    format!("Column {literal} cannot occur in both SELECT * EXCEPT and REPLACE"),
                ));
            }
            match domain.count(&item.name.name) {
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
            if replacements
                .replaced
                .contains_key(&CaseInsensitiveName(&item.name.name))
            {
                return Err(Error::duplicate_name(
                    Some(item.name.span),
                    format!("Duplicate column {literal} in SELECT * REPLACE list"),
                ));
            }
            replacements.replaced.insert(
                CaseInsensitiveName(&item.name.name),
                Cell::new(Some(SelectItem {
                    name,
                    resolved,
                    kind: SelectItemKind::Expr {
                        ast: &item.expr,
                        group_by_modifier_findings: None,
                        is_dot_star_replacement: false,
                    },
                })),
            );
        }
        Ok(replacements)
    }
}
