use super::columns::column_attributes;
use crate::analyzer::{Analyzer, types};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::product::ddl_option::OptionSite;
use crate::resolved as r;
use crate::types::Type;

impl Analyzer<'_> {
    pub(super) fn resolve_primary_key(
        &mut self,
        elements: &[ast::TableElement],
        index: &ColumnIndex,
    ) -> Result<Option<r::PrimaryKey>> {
        const MULTIPLE: &str = "Multiple PRIMARY KEY definitions found in CREATE TABLE";
        let mut key: Option<r::PrimaryKey> = None;
        for element in elements {
            match element {
                ast::TableElement::Constraint(c) => {
                    let ast::TableConstraint::PrimaryKey(pk) = &**c else {
                        continue;
                    };
                    if key.is_some() {
                        return Err(Error::duplicate_name(Some(pk.span), MULTIPLE));
                    }
                    key = Some(self.resolve_primary_key_spec(pk, index)?);
                }
                ast::TableElement::Column(column) => {
                    let mut attributes =
                        column_attributes(&column.schema).filter_map(|a| match a {
                            ast::ColumnAttribute::PrimaryKey { enforced, span } => {
                                Some((*enforced, *span))
                            }
                            _ => None,
                        });
                    let Some((enforced, _)) = attributes.next() else {
                        continue;
                    };
                    if key.is_some() || attributes.next().is_some() {
                        return Err(Error::duplicate_name(Some(column.span), MULTIPLE));
                    }
                    let offset = index
                        .find(&column.name.name)
                        .expect("a column attribute belongs to a column of the list");
                    key = Some(r::PrimaryKey {
                        column_offset_list: vec![offset],
                        option_list: Vec::new(),
                        unenforced: !enforced,
                        constraint_name: String::new(),
                        column_name_list: vec![column.name.name.clone()],
                    });
                }
            }
        }
        Ok(key)
    }

    pub(in crate::analyzer) fn resolve_primary_key_spec(
        &mut self,
        pk: &ast::PrimaryKey,
        index: &ColumnIndex,
    ) -> Result<r::PrimaryKey> {
        let mut column_offset_list = Vec::new();
        let mut column_name_list: Vec<String> = Vec::new();
        let mut column_names = NameSet::default();
        for element in pk.elements.iter().flat_map(|list| list.elements.iter()) {
            if !column_names.insert(&element.name.name) {
                return Err(Error::duplicate_name(
                    Some(element.span),
                    format!(
                        "Duplicate column {} specified in PRIMARY KEY of CREATE TABLE",
                        element.name.name
                    ),
                ));
            }
            column_name_list.push(element.name.name.clone());
            if index.is_empty() {
                continue;
            }
            let Some(offset) = index.find(&element.name.name) else {
                return Err(Error::name_not_found(
                    Some(element.span),
                    format!(
                        "Unsupported primary key column {} either does not exist or is a \
                         pseudocolumn",
                        element.name.name
                    ),
                ));
            };
            column_offset_list.push(offset);
        }
        Ok(r::PrimaryKey {
            column_offset_list,
            option_list: self
                .resolve_options_list(pk.options.as_ref(), Some(OptionSite::TableConstraint))?,
            unenforced: !pk.enforced,
            constraint_name: pk
                .constraint_name
                .as_ref()
                .map_or_else(String::new, |n| n.name.clone()),
            column_name_list,
        })
    }

    pub(super) fn resolve_foreign_keys(
        &mut self,
        elements: &[ast::TableElement],
        index: &ColumnIndex,
    ) -> Result<Vec<r::ForeignKey>> {
        let mut out: Vec<r::ForeignKey> = Vec::new();
        let mut names = NameSet::default();
        for element in elements {
            let mut resolved: Vec<(r::ForeignKey, Option<&ast::Identifier>, Span)> = Vec::new();
            match element {
                ast::TableElement::Constraint(c) => {
                    let ast::TableConstraint::ForeignKey(fk) = &**c else {
                        continue;
                    };
                    let key = self.resolve_foreign_key_table_constraint(fk, index)?;
                    resolved.push((key, fk.constraint_name.as_ref(), fk.span));
                }
                ast::TableElement::Column(column) => {
                    for attribute in column_attributes(&column.schema) {
                        let ast::ColumnAttribute::ForeignKey {
                            constraint_name,
                            reference,
                            span,
                        } = attribute
                        else {
                            continue;
                        };
                        if reference.columns.names.len() != 1 {
                            return Err(Error::invalid_clause(
                                Some(reference.columns.span),
                                "Foreign key definition must include exactly one column name",
                            ));
                        }
                        let mut key = self.resolve_foreign_key_reference(
                            std::slice::from_ref(&column.name),
                            reference,
                            index,
                        )?;
                        key.constraint_name = constraint_name
                            .as_ref()
                            .map_or_else(String::new, |n| n.name.clone());
                        resolved.push((key, constraint_name.as_ref(), *span));
                    }
                }
            }
            for (key, constraint_name, span) in resolved {
                if let Some(name) = constraint_name
                    && !names.insert(&name.name)
                {
                    return Err(Error::duplicate_name(
                        Some(span),
                        format!("Duplicate constraint name {}", name.name),
                    ));
                }
                out.push(key);
            }
        }
        Ok(out)
    }

    pub(in crate::analyzer) fn resolve_foreign_key_table_constraint(
        &mut self,
        fk: &ast::ForeignKey,
        index: &ColumnIndex,
    ) -> Result<r::ForeignKey> {
        let name = fk
            .constraint_name
            .as_ref()
            .map_or_else(String::new, |n| n.name.clone());
        let mut key =
            self.resolve_foreign_key_reference(&fk.columns.names, &fk.reference, index)?;
        key.constraint_name = name;
        key.option_list =
            self.resolve_options_list(fk.options.as_ref(), Some(OptionSite::TableConstraint))?;
        Ok(key)
    }

    fn resolve_foreign_key_reference(
        &self,
        referencing: &[ast::Identifier],
        reference: &ast::ForeignKeyReference,
        index: &ColumnIndex,
    ) -> Result<r::ForeignKey> {
        let referenced = &reference.columns.names;
        if referencing.len() != referenced.len() {
            return Err(Error::invalid_clause(
                Some(reference.columns.span),
                "Number of foreign columns does not match the number of referenced columns",
            ));
        }
        let table = self.find_table(&reference.path)?;
        let written_table = reference.path.written_path();

        let mut key = r::ForeignKey {
            constraint_name: String::new(),
            referencing_column_offset_list: Vec::new(),
            referenced_table: table.clone(),
            referenced_written_path: written_table.clone(),
            referenced_column_offset_list: Vec::new(),
            match_mode: match reference.match_mode {
                ast::ForeignKeyMatch::Simple => r::ForeignKeyMatchMode::Simple,
                ast::ForeignKeyMatch::Full => r::ForeignKeyMatchMode::Full,
                ast::ForeignKeyMatch::NotDistinct => r::ForeignKeyMatchMode::NotDistinct,
            },
            update_action: foreign_key_action(reference.actions.update),
            delete_action: foreign_key_action(reference.actions.delete),
            enforced: reference.enforced,
            option_list: Vec::new(),
            referencing_column_list: Vec::new(),
        };

        let mut seen_referencing = NameSet::default();
        let mut seen_referenced = NameSet::default();
        for (from, to) in referencing.iter().zip(referenced) {
            if !seen_referencing.insert(&from.name) {
                return Err(Error::duplicate_name(
                    Some(from.span),
                    "Duplicate foreign key column name",
                ));
            }
            if !seen_referenced.insert(&to.name) {
                return Err(Error::duplicate_name(
                    Some(to.span),
                    "Duplicate referenced column name",
                ));
            }
            let Some(offset) = index.find(&from.name) else {
                return Err(Error::name_not_found(
                    Some(from.span),
                    format!(
                        "Unsupported foreign key column {} either does not exist or is a \
                         pseudocolumn",
                        from.name
                    ),
                ));
            };
            let referencing = &index.entries[offset];
            key.referencing_column_offset_list.push(offset);
            key.referencing_column_list.push(referencing.0.to_string());

            let mut hits = table
                .columns()
                .iter()
                .enumerate()
                .filter(|(_, c)| c.name.eq_ignore_ascii_case(&to.name));
            let referenced_offset = match (hits.next(), hits.next()) {
                (Some((i, _)), None) => i,
                (Some(_), Some(_)) => {
                    return Err(Error::name_ambiguous(
                        Some(to.span),
                        format!(
                            "Column name {} found more than once in {written_table}",
                            to.name,
                        ),
                    ));
                }
                _ => {
                    return Err(Error::name_not_found(
                        Some(to.span),
                        format!("Column name {} not found in {written_table}", to.name),
                    ));
                }
            };
            key.referenced_column_offset_list.push(referenced_offset);

            let referencing_type = referencing.1;
            let referenced_type = &table.columns()[referenced_offset].ty;
            if !supports_equality(referencing_type, referenced_type)? {
                if !types::supports_equality(referencing_type) {
                    return Err(Error::type_mismatch(
                        Some(from.span),
                        format!(
                            "The type of the referencing column {} does not support equality \
                             ('=') and therefore is not compatible with foreign keys",
                            from.name
                        ),
                    ));
                }
                return Err(Error::no_common_supertype(
                    Some(to.span),
                    format!(
                        "Referenced column {} from {written_table} is not compatible with the \
                         referencing column {}",
                        to.name, from.name
                    ),
                ));
            }
        }
        Ok(key)
    }
}

pub(in crate::analyzer) struct ColumnIndex<'a> {
    entries: Vec<(&'a str, &'a Type)>,
}

impl<'a> ColumnIndex<'a> {
    pub(super) fn of_definitions(definitions: &'a [r::ColumnDefinition]) -> ColumnIndex<'a> {
        ColumnIndex {
            entries: definitions
                .iter()
                .map(|cd| (cd.name.as_str(), &cd.ty))
                .collect(),
        }
    }

    pub(in crate::analyzer) fn of_table(table: &'a dyn crate::catalog::Table) -> ColumnIndex<'a> {
        ColumnIndex {
            entries: table
                .columns()
                .iter()
                .map(|c| (c.name.as_ref(), &c.ty))
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.entries
            .iter()
            .rposition(|(n, _)| n.eq_ignore_ascii_case(name))
    }
}

fn foreign_key_action(action: ast::ForeignKeyAction) -> r::ForeignKeyActionOperation {
    match action {
        ast::ForeignKeyAction::NoAction => r::ForeignKeyActionOperation::NoAction,
        ast::ForeignKeyAction::Restrict => r::ForeignKeyActionOperation::Restrict,
        ast::ForeignKeyAction::Cascade => r::ForeignKeyActionOperation::Cascade,
        ast::ForeignKeyAction::SetNull => r::ForeignKeyActionOperation::SetNull,
    }
}

fn supports_equality(a: &Type, b: &Type) -> Result<bool> {
    if a == b {
        return Ok(types::supports_equality(a));
    }
    if a.is_numeric() && b.is_numeric() {
        return Ok(types::supports_equality(a) && types::supports_equality(b));
    }
    Ok(
        types::common_supertype(a, b)?
            .is_some_and(|supertype| types::supports_equality(&supertype)),
    )
}
