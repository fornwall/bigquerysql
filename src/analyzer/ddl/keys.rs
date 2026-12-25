use super::columns::column_attributes;
use crate::analyzer::{Analyzer, types};
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::NameSet;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::deferred_errors::Before;
use crate::error::{AnalysisKind, Error, Result, Span, plural};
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
                        reject!(pk.span, "{MULTIPLE}");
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
                        reject!(column.span, "{MULTIPLE}");
                    }
                    self.defer_primary_key_error(enforced, false);
                    let offset = index
                        .find(&column.name.name)
                        .expect("a column attribute belongs to a column of the list");
                    key = Some(r::PrimaryKey {
                        column_offset_list: vec![offset],
                        column_name_list: vec![column.name.name.to_string()],
                    });
                }
            }
        }
        Ok(key)
    }

    pub(crate) fn resolve_primary_key_spec(
        &mut self,
        pk: &ast::PrimaryKey,
        index: &ColumnIndex,
    ) -> Result<r::PrimaryKey> {
        let mut column_offset_list = Vec::new();
        let mut column_name_list: Vec<String> = Vec::new();
        let mut column_names = NameSet::default();
        for element in pk.elements.iter().flat_map(|list| list.iter()) {
            if !column_names.insert(&element.name.name) {
                reject!(
                    element.span,
                    "Duplicate column {} specified in PRIMARY KEY of CREATE TABLE",
                    element.name.name
                );
            }
            column_name_list.push(element.name.name.to_string());
            if index.is_empty() {
                continue;
            }
            let Some(offset) = index.find(&element.name.name) else {
                return Err(Error::name_not_found(
                    element.span,
                    format!(
                        "Unsupported primary key column {} either does not exist or is a \
                         pseudocolumn",
                        element.name.name
                    ),
                ));
            };
            column_offset_list.push(offset);
        }
        let options =
            self.resolve_options_list(pk.options.as_ref(), Some(OptionTarget::TableConstraint))?;
        self.defer_primary_key_error(pk.enforced, !options.is_empty());
        if pk.constraint_name.is_some() {
            let message = "Named primary key constraint is not supported.";
            self.deferred_errors.defer(
                Before::Names,
                Error::analysis(AnalysisKind::InvalidValue, message),
            );
        }
        Ok(r::PrimaryKey {
            column_offset_list,
            column_name_list,
        })
    }

    fn defer_primary_key_error(&mut self, enforced: bool, has_options: bool) {
        self.deferred_errors.defer(
            Before::Declaration,
            if enforced {
                invalid!("Enforcement of primary keys is not supported")
            } else if has_options {
                invalid!("Primary key options are not supported")
            } else {
                return;
            },
        );
    }

    fn defer_foreign_key_error(
        &mut self,
        key: &r::ForeignKey,
        written: &ast::ForeignKeyReference,
        has_options: bool,
    ) {
        let error = if written.enforced {
            Some(invalid!("Enforcement of foreign keys is not supported yet"))
        } else if written.match_mode != ast::ForeignKeyMatch::Simple {
            Some(invalid!("MATCH is not supported for FOREIGN KEY"))
        } else if written.actions.update != ast::ForeignKeyAction::NoAction {
            Some(invalid!("ON UPDATE is not supported for FOREIGN KEY"))
        } else if written.actions.delete != ast::ForeignKeyAction::NoAction {
            Some(invalid!("ON DELETE is not supported for FOREIGN KEY"))
        } else if has_options {
            Some(invalid!("Options are not supported for FOREIGN KEY"))
        } else {
            unreferenced_primary_key(key)
        };
        self.deferred_errors.defer(Before::Declaration, error);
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
                        if reference.columns.len() != 1 {
                            reject!(
                                reference.columns.span,
                                "Foreign key definition must include exactly one column name"
                            );
                        }
                        let key = self.resolve_foreign_key_reference(
                            constraint_name.as_ref(),
                            std::slice::from_ref(&column.name),
                            reference,
                            index,
                        )?;
                        self.defer_foreign_key_error(&key, reference, false);
                        resolved.push((key, constraint_name.as_ref(), *span));
                    }
                }
            }
            for (key, constraint_name, span) in resolved {
                if let Some(name) = constraint_name
                    && !names.insert(&name.name)
                {
                    reject!(span, "Duplicate constraint name {}", name.name);
                }
                out.push(key);
            }
        }
        Ok(out)
    }

    pub(crate) fn resolve_foreign_key_table_constraint(
        &mut self,
        fk: &ast::ForeignKey,
        index: &ColumnIndex,
    ) -> Result<r::ForeignKey> {
        let key = self.resolve_foreign_key_reference(
            fk.constraint_name.as_ref(),
            &fk.columns,
            &fk.reference,
            index,
        )?;
        let options =
            self.resolve_options_list(fk.options.as_ref(), Some(OptionTarget::TableConstraint))?;
        self.defer_foreign_key_error(&key, &fk.reference, !options.is_empty());
        Ok(key)
    }

    fn resolve_foreign_key_reference(
        &self,
        constraint_name: Option<&ast::Identifier>,
        referencing: &[ast::Identifier],
        reference: &ast::ForeignKeyReference,
        index: &ColumnIndex,
    ) -> Result<r::ForeignKey> {
        let referenced = &reference.columns;
        if referencing.len() != referenced.len() {
            reject!(
                reference.columns.span,
                "Number of foreign columns does not match the number of referenced columns"
            );
        }
        let table = self.find_table(&reference.path)?;
        let table_name = reference.path.names.join(".");

        let mut key = r::ForeignKey {
            constraint_name: constraint_name.map_or_default(|name| name.name.to_string()),
            referencing_column_offset_list: Vec::new(),
            referenced_table: table.clone(),
            referenced_path: table_name.as_str().into(),
            referenced_column_offset_list: Vec::new(),
            referencing_column_list: Vec::new(),
        };

        let mut seen_referencing = NameSet::default();
        let mut seen_referenced = NameSet::default();
        for (from, to) in referencing.iter().zip(referenced) {
            if !seen_referencing.insert(&from.name) {
                reject!(from.span, "Duplicate foreign key column name");
            }
            if !seen_referenced.insert(&to.name) {
                reject!(to.span, "Duplicate referenced column name");
            }
            let Some(offset) = index.find(&from.name) else {
                return Err(Error::name_not_found(
                    from.span,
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

            let mut matches = table
                .columns
                .iter()
                .enumerate()
                .filter(|(_, c)| c.name.eq_ignore_case(&to.name));
            let referenced_offset = match (matches.next(), matches.next()) {
                (Some((i, _)), None) => i,
                (Some(_), Some(_)) => {
                    reject!(
                        to.span,
                        "Column name {} found more than once in {table_name}",
                        to.name
                    );
                }
                _ => {
                    return Err(Error::name_not_found(
                        to.span,
                        format!("Column name {} not found in {table_name}", to.name),
                    ));
                }
            };
            key.referenced_column_offset_list.push(referenced_offset);

            let referencing_type = referencing.1;
            let referenced_type = &table.columns[referenced_offset].ty;
            if !supports_equality(referencing_type, referenced_type) {
                if !types::supports_equality(referencing_type) {
                    return Err(Error::type_mismatch(
                        from.span,
                        format!(
                            "The type of the referencing column {} does not support equality \
                             ('=') and therefore is not compatible with foreign keys",
                            from.name
                        ),
                    ));
                }
                reject!(
                    to.span,
                    "Referenced column {} from {table_name} is not compatible with the \
                     referencing column {}",
                    to.name,
                    from.name
                );
            }
        }
        Ok(key)
    }
}

/// Refuses a foreign key that references anything but the primary key of the other table.
fn unreferenced_primary_key(key: &r::ForeignKey) -> Option<Error> {
    let (columns, table) = (&key.referenced_table.columns, &key.referenced_path);
    let primary = &key.referenced_table.primary_key;
    let referenced = &key.referenced_column_offset_list;
    let name = match &*key.constraint_name {
        "" => "Foreign Key constraint".to_owned(),
        name => format!("Foreign Key constraint {name}"),
    };
    if primary.is_empty() {
        return Some(invalid!(
            "Table {table} does not have Primary Key constraints"
        ));
    }
    if referenced.len() != primary.len() {
        return Some(invalid!(
            "{name} references {} column{}, but the referenced table {table} has {} primary key{}",
            referenced.len(),
            plural(referenced.len()),
            primary.len(),
            plural(primary.len())
        ));
    }
    let other = referenced.iter().find(|offset| !primary.contains(offset));
    other.map(|&offset| {
        invalid!(
            "{name} references the column {} but it is not a Primary Key column in the table \
             {table}",
            columns[offset].name
        )
    })
}

pub(crate) struct ColumnIndex<'a> {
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

    pub(crate) fn of_table(table: &'a dyn crate::catalog::Table) -> ColumnIndex<'a> {
        ColumnIndex {
            entries: table
                .columns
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
            .rposition(|(n, _)| n.eq_ignore_case(name))
    }
}

fn supports_equality(a: &Type, b: &Type) -> bool {
    types::common_supertype(a, b).is_some_and(|supertype| types::supports_equality(&supertype))
}
