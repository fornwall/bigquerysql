use super::columns::column_annotations_collation;
use crate::analyzer::with::SubqueryName;
use crate::analyzer::{Analyzer, NamedColumn, is_internal_alias, output_columns, types};
use crate::ascii::NameSet;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::product::ddl_option::OptionSite;
use crate::product::rejection_priority::RejectionPriority;
use crate::resolved as r;
use crate::types::{Collation, Type};
use std::sync::Arc;

pub(in crate::analyzer) const CREATE_AS_PRODUCER: &str = "$create_as";

const CREATE_AS_CAST_PRODUCER: &str = "$create_as_cast";

fn declares_the_querys_type(nc: &NamedColumn, definition: &r::ColumnDefinition) -> bool {
    nc.column.ty.equals(&definition.ty)
}

impl Analyzer<'_> {
    pub(in crate::analyzer) fn note_a_ddl_value_table(
        &mut self,
        object: &str,
        is_value_table: bool,
    ) {
        if !is_value_table {
            return;
        }
        self.collected_rejections.note(
            RejectionPriority::DdlValueTable,
            format!("CREATE {object} AS SELECT AS [VALUE|STRUCT] is unsupported"),
        );
    }

    pub(in crate::analyzer) fn resolve_query_and_output_columns(
        &mut self,
        query: &ast::Query,
        object_type: &str,
        producer: QueryProducer<'_>,
        table_name: &str,
        explicit: Option<&ast::ColumnWithOptionsList>,
        column_definitions: ColumnDefinitionList,
    ) -> Result<(QueryOutput, Vec<r::ColumnDefinition>)> {
        let (scan, namelist) = match producer {
            QueryProducer::RecursiveView(name) => self.resolve_recursive_view_query(name, query)?,
            QueryProducer::Named(producer) => self.resolve_statement_query(query, producer)?,
        };
        let is_value_table = crate::analyzer::select_as::is_value_table(&namelist);

        let mut seen = NameSet::default();
        let mut check_duplicate = |name, span: Span| -> Result<()> {
            if !seen.insert(name) {
                return Err(Error::duplicate_name(
                    Some(span),
                    format!(
                        "CREATE {object_type} has columns with duplicate name {}",
                        to_identifier_literal(name)
                    ),
                ));
            }
            Ok(())
        };

        let mut explicit_annotations = Vec::new();
        let output_column_list = match explicit {
            Some(list) => {
                if list.columns.len() != namelist.len() {
                    return Err(Error::invalid_clause(
                        Some(list.span),
                        format!(
                            "The number of view column names ({}) must be equal to the number of \
                             columns from the view query ({})",
                            list.columns.len(),
                            namelist.len(),
                        ),
                    ));
                }
                let mut out = Vec::with_capacity(list.columns.len());
                for (column, nc) in list.columns.iter().zip(namelist.iter()) {
                    if is_internal_alias(&column.name.name) {
                        return Err(Error::invalid_clause(
                            Some(column.name.span),
                            format!("Illegal column name: {}", column.name.name),
                        ));
                    }
                    check_duplicate(&column.name.name, column.name.span)?;
                    let option_list = self.resolve_options_list(
                        column.options.as_ref(),
                        Some(OptionSite::ViewColumn),
                    )?;
                    explicit_annotations.push((!option_list.is_empty()).then(|| {
                        r::ColumnAnnotations {
                            option_list,
                            ..r::ColumnAnnotations::default()
                        }
                    }));
                    out.push(r::OutputColumn {
                        name: column.name.name.as_str().into(),
                        column: nc.column.clone(),
                    });
                }
                out
            }
            None => {
                if !is_value_table {
                    for (i, nc) in namelist.iter().enumerate() {
                        if is_internal_alias(&nc.name) {
                            return Err(Error::invalid_clause(
                                Some(query.span),
                                format!(
                                    "CREATE {object_type} columns must be named, but column {} \
                                     has no name",
                                    i + 1
                                ),
                            ));
                        }
                        check_duplicate(&nc.name, query.span)?;
                    }
                }
                output_columns(&namelist)
            }
        };

        let column_definition_list = if column_definitions == ColumnDefinitionList::Unwanted {
            Vec::new()
        } else {
            namelist
                .iter()
                .zip(&output_column_list)
                .enumerate()
                .map(|(index, (nc, oc))| r::ColumnDefinition {
                    name: String::from(&*oc.name),
                    ty: nc.column.ty.clone(),
                    annotations: explicit_annotations.get(index).cloned().flatten(),
                    column: r::ResolvedColumn::new_with_collation(
                        self.new_column_id(),
                        table_name,
                        Arc::clone(&nc.name),
                        nc.column.ty.clone(),
                        nc.column.collation.clone(),
                    ),
                    default_value: None,
                })
                .collect()
        };
        Ok((
            QueryOutput {
                scan,
                output_column_list,
                is_value_table,
            },
            column_definition_list,
        ))
    }

    pub(super) fn resolve_and_adapt_query(
        &mut self,
        query: &ast::Query,
        definitions: &[r::ColumnDefinition],
        site: AdaptSite<'_>,
    ) -> Result<QueryOutput> {
        let (scan, namelist) = self.resolve_statement_query(query, CREATE_AS_PRODUCER)?;
        match site {
            AdaptSite::LikeTable(path) => {
                if namelist.len() != definitions.len() {
                    return Err(Error::invalid_clause(
                        Some(path.span),
                        "The number of columns in the LIKE table does not match the number of \
                         columns produced by the query",
                    ));
                }
            }
            AdaptSite::WrittenColumns { elements_span, .. } => {
                if crate::analyzer::select_as::is_value_table(&namelist) {
                    return Err(Error::invalid_clause(
                        Some(elements_span),
                        "Column definition list cannot be specified when creating a value table",
                    ));
                }
                if namelist.len() != definitions.len() {
                    return Err(Error::invalid_clause(
                        Some(elements_span),
                        "The number of columns in the column definition list does not match the \
                         number of columns produced by the query",
                    ));
                }
            }
        }
        for (i, (nc, definition)) in namelist.iter().zip(definitions).enumerate() {
            let from = &nc.column.ty;
            let to = &definition.ty;
            let assignment = types::assignment_coercion(
                from,
                to,
                crate::analyzer::produces_untyped_literal(&scan, &nc.column),
            );
            if matches!(assignment, types::AssignmentCoercion::Incompatible) {
                let tail = format!(
                    "{}' has type {} which cannot be coerced from query output type {}",
                    to_identifier_literal(&definition.name),
                    to.short_type_name(),
                    from.short_type_name(),
                );
                return Err(match site {
                    AdaptSite::LikeTable(path) => Error::type_mismatch(
                        Some(path.span),
                        format!("{}'s column '{tail}", path.to_sql()),
                    ),
                    AdaptSite::WrittenColumns { columns, .. } => {
                        Error::type_mismatch(Some(columns[i].span), format!("Column '{tail}"))
                    }
                });
            }
        }
        let (scan, adapted) =
            self.cast_query_columns_to_declared_types(scan, &namelist, definitions)?;
        Ok(QueryOutput {
            scan,
            output_column_list: definitions
                .iter()
                .zip(adapted)
                .map(|(definition, column)| r::OutputColumn {
                    name: definition.name.as_str().into(),
                    column,
                })
                .collect(),
            is_value_table: false,
        })
    }

    fn cast_query_columns_to_declared_types(
        &mut self,
        scan: r::Scan,
        namelist: &[NamedColumn],
        definitions: &[r::ColumnDefinition],
    ) -> Result<(r::Scan, Vec<r::ResolvedColumn>)> {
        if namelist
            .iter()
            .zip(definitions)
            .all(|(nc, definition)| declares_the_querys_type(nc, definition))
        {
            return Ok((scan, namelist.iter().map(|nc| nc.column.clone()).collect()));
        }
        let assignments = namelist
            .iter()
            .zip(definitions)
            .map(|(nc, definition)| AssignedColumn {
                source: &nc.column,
                ty: &definition.ty,
                collation: column_annotations_collation(
                    definition.annotations.as_ref(),
                    &definition.ty,
                ),
                at: None,
            });
        self.cast_query_output_to_assigned_types(scan, CREATE_AS_CAST_PRODUCER, assignments)
    }

    pub(in crate::analyzer) fn cast_query_output_to_assigned_types<'a>(
        &mut self,
        scan: r::Scan,
        producer: &'static str,
        assignments: impl IntoIterator<Item = AssignedColumn<'a>>,
    ) -> Result<(r::Scan, Vec<r::ResolvedColumn>)> {
        let mut column_list = Vec::new();
        let mut exprs = Vec::new();
        for AssignedColumn {
            source,
            ty,
            collation,
            at,
        } in assignments
        {
            if source.ty.equals(ty) && source.collation == collation {
                column_list.push(source.clone());
                continue;
            }
            let argument = match crate::analyzer::column_producing_expr(&scan, source) {
                Some(literal @ r::Expr::Literal { .. }) => literal.clone(),
                _ => r::Expr::local_column_ref(source.clone()),
            };
            let expr = types::add_cast_or_convert_literal_with_collation(
                argument,
                ty,
                collation.clone(),
                self.fold_env(),
                at,
            )?;
            let casted = self.new_column_with_collation(
                producer,
                Arc::clone(&source.name),
                ty.clone(),
                collation,
            );
            self.recorded_column_access.insert(casted.id);
            column_list.push(casted.clone());
            exprs.push(r::ComputedColumn {
                column: casted,
                expr,
            });
        }
        Ok((
            crate::analyzer::project_scan(scan, exprs, column_list.clone()),
            column_list,
        ))
    }
}

pub(in crate::analyzer) struct AssignedColumn<'a> {
    pub(in crate::analyzer) source: &'a r::ResolvedColumn,
    pub(in crate::analyzer) ty: &'a Type,
    pub(in crate::analyzer) collation: Collation,
    pub(in crate::analyzer) at: Option<Span>,
}

#[derive(Clone, Copy)]
pub(super) enum AdaptSite<'a> {
    LikeTable(&'a ast::PathExpression),
    WrittenColumns {
        columns: &'a [&'a ast::ColumnDefinition],
        elements_span: Span,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::analyzer) enum ColumnDefinitionList {
    Wanted,
    Unwanted,
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) enum QueryProducer<'a> {
    Named(&'a str),
    RecursiveView(&'a SubqueryName),
}

pub(in crate::analyzer) struct QueryOutput {
    pub(in crate::analyzer) scan: r::Scan,
    pub(in crate::analyzer) output_column_list: Vec<r::OutputColumn>,
    pub(in crate::analyzer) is_value_table: bool,
}
