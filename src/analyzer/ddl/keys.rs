use super::*;
use crate::error::plural;

impl Analyzer<'_> {
    pub(super) fn resolve_primary_key(
        &mut self,
        elements: &[ast::TableElement],
        columns: &[(&str, &Type)],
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
                    key = Some(self.resolve_primary_key_spec(pk, columns)?);
                }
                ast::TableElement::Column(column) => {
                    let attributes = column_attributes(&column.schema);
                    let mut attributes = attributes.filter_map(|attribute| match attribute {
                        ast::ColumnAttribute::PrimaryKey { enforced, .. } => Some(*enforced),
                        _ => None,
                    });
                    let Some(enforced) = attributes.next() else {
                        continue;
                    };
                    if key.is_some() || attributes.next().is_some() {
                        reject!(column.span, "{MULTIPLE}");
                    }
                    self.defer_primary_key_error(enforced, false);
                    let offset = column_offset(columns, &column.name.name)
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
        columns: &[(&str, &Type)],
    ) -> Result<r::PrimaryKey> {
        let mut column_offset_list = Vec::new();
        let mut column_name_list: Vec<String> = Vec::new();
        let mut column_names = NameSet::default();
        for element in pk.elements.iter().flat_map(|list| list.iter()) {
            let (name, at) = (&element.name.name, element.span);
            if !column_names.insert(name) {
                reject!(
                    at,
                    "Duplicate column {name} specified in PRIMARY KEY of CREATE TABLE"
                );
            }
            column_name_list.push(name.to_string());
            if columns.is_empty() {
                continue;
            }
            column_offset_list.push(column_offset(columns, name).ok_or_else(|| {
                not_found!(
                    at,
                    "Unsupported primary key column {name} either does not exist or is a \
                     pseudocolumn"
                )
            })?);
        }
        let options =
            self.resolve_options_list(pk.options.as_ref(), OptionTarget::TableConstraint)?;
        self.defer_primary_key_error(pk.enforced, !options.is_empty());
        if pk.constraint_name.is_some() {
            let message = "Named primary key constraint is not supported.";
            self.deferred_errors
                .defer(Before::Names, Error::invalid_value(message));
        }
        Ok(r::PrimaryKey {
            column_offset_list,
            column_name_list,
        })
    }

    fn defer_primary_key_error(&mut self, enforced: bool, has_options: bool) {
        let refused = match (enforced, has_options) {
            (true, _) => "Enforcement of primary keys is",
            (false, true) => "Primary key options are",
            (false, false) => return,
        };
        let error = invalid!("{refused} not supported");
        self.deferred_errors.defer(Before::Declaration, error);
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
        columns: &[(&str, &Type)],
    ) -> Result<Vec<r::ForeignKey>> {
        let mut out: Vec<r::ForeignKey> = Vec::new();
        let mut names = NameSet::default();
        for element in elements {
            let mut resolved = Vec::new();
            match element {
                ast::TableElement::Constraint(c) => {
                    let ast::TableConstraint::ForeignKey(fk) = &**c else {
                        continue;
                    };
                    let key = self.resolve_foreign_key_table_constraint(fk, columns)?;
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
                        let key = self.resolve_foreign_key(
                            constraint_name.as_ref(),
                            std::slice::from_ref(&column.name),
                            reference,
                            None,
                            columns,
                        )?;
                        resolved.push((key, constraint_name.as_ref(), *span));
                    }
                }
            }
            for (key, constraint_name, span) in resolved {
                if let Some(name) = constraint_name
                    && !names.insert(&name.name)
                {
                    reject!(span, "Duplicate constraint name {name}");
                }
                out.push(key);
            }
        }
        Ok(out)
    }

    pub(crate) fn resolve_foreign_key_table_constraint(
        &mut self,
        fk: &ast::ForeignKey,
        columns: &[(&str, &Type)],
    ) -> Result<r::ForeignKey> {
        self.resolve_foreign_key(
            fk.constraint_name.as_ref(),
            &fk.columns,
            &fk.reference,
            fk.options.as_ref(),
            columns,
        )
    }

    fn resolve_foreign_key(
        &mut self,
        constraint_name: Option<&ast::Identifier>,
        referencing: &[ast::Identifier],
        reference: &ast::ForeignKeyReference,
        options: Option<&ast::OptionsList>,
        columns: &[(&str, &Type)],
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
            let (from, from_span, to, to_span) = (&from.name, from.span, &to.name, to.span);
            if !seen_referencing.insert(from) {
                reject!(from_span, "Duplicate foreign key column name");
            }
            if !seen_referenced.insert(to) {
                reject!(to_span, "Duplicate referenced column name");
            }
            let Some(offset) = column_offset(columns, from) else {
                return Err(not_found!(
                    from_span,
                    "Unsupported foreign key column {from} either does not exist or is a \
                     pseudocolumn"
                ));
            };
            let (name, referencing_type) = columns[offset];
            key.referencing_column_offset_list.push(offset);
            key.referencing_column_list.push(name.to_string());

            let is_named = |at: &usize| table.columns[*at].name.eq_ignore_case(to);
            let mut matches = (0..table.columns.len()).filter(is_named);
            let referenced_offset = match (matches.next(), matches.next()) {
                (Some(offset), None) => offset,
                (Some(_), Some(_)) => reject!(
                    to_span,
                    "Column name {to} found more than once in {table_name}"
                ),
                (None, _) => {
                    let message = format!("Column name {to} not found in {table_name}");
                    return Err(not_found!(to_span, "{message}"));
                }
            };
            key.referenced_column_offset_list.push(referenced_offset);

            let referenced_type = &table.columns[referenced_offset].ty;
            if !supports_equality(referencing_type, referenced_type) {
                if !types::supports_equality(referencing_type) {
                    return Err(mismatch!(
                        from_span,
                        "The type of the referencing column {from} does not support equality \
                         ('=') and therefore is not compatible with foreign keys"
                    ));
                }
                reject!(
                    to_span,
                    "Referenced column {to} from {table_name} is not compatible with the \
                     referencing column {from}"
                );
            }
        }
        let options = self.resolve_options_list(options, OptionTarget::TableConstraint)?;
        self.defer_foreign_key_error(&key, reference, !options.is_empty());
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

/// Where the last of `columns` with this name is.
fn column_offset(columns: &[(&str, &Type)], name: &str) -> Option<usize> {
    columns.iter().rposition(|(it, _)| it.eq_ignore_case(name))
}

fn supports_equality(a: &Type, b: &Type) -> bool {
    types::common_supertype(a, b).is_some_and(|supertype| types::supports_equality(&supertype))
}
