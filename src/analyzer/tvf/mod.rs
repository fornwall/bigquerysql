use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::table_function::is_unsupported_table_function;
use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::catalog::{
    Column, GraphEdgeTable, GraphNodeTable, GraphPropertyDefinition, GraphPropertyKind,
    GraphPropertyValue, TableValuedFunctionArgument, TableValuedFunctionArgumentKind,
    TableValuedFunctionResult, TableValuedFunctionSignature,
};
use crate::error::plural;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{Collation, Type, TypeParameterTree};

use super::array::FROM_CLAUSE;
use super::connection::DefaultConnection;
use super::functions::message::{argument_user_facing_name, unable_to_coerce};
use super::functions::named::{
    at_argument, bind_tvf_arguments, declared_tvf_slot, named_argument_value, tvf_argument_name,
    tvf_argument_slots,
};
use super::functions::{ArgumentName, misplaced_argument, not_found_in_signature};
use super::query::QueryRole;
use super::{
    Analyzer, Lookup, NamedColumn, Scope, SharedNames, columns_of, no_columns, shared_names, types,
};

mod arguments;
mod builtins;
mod graph_expand;
mod signature;

use arguments::BoundArguments;
pub use signature::relation_schema_text;
pub(crate) use signature::signature_text;
use signature::{Call, arity_mismatch, check_arguments, tvf_signature_error};

#[derive(Clone)]
struct TvfArgumentResolution {
    argument: r::TvfArgument,
    /// The columns of a relation argument, none for another kind.
    relation_columns: SharedNames,
    is_descriptor_name_scope: bool,
    span: Span,
}

/// A TVF call resolved up to its output schema, before its columns are allocated.
struct ResolvedTvfCall {
    identity: r::TableValuedFunctionIdentity,
    bound: BoundArguments,
    result_schema: Vec<Column>,
    history_bounds: Option<r::HistoryBounds>,
}

impl Analyzer<'_> {
    /// Resolves a call, whose table argument `input` provides in a pipe or graph `CALL`.
    pub(super) fn resolve_tvf(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<(r::Scan, SharedNames)> {
        let implicit_relation =
            input.map(|(scan, names)| relation_argument(scan, names, true, tvf.span));
        self.check_postfix_table_operators(tvf.pivot.is_some(), &tvf.postfix)?;
        let hint_list = self.resolve_hint(tvf.hint.as_deref())?;
        let path = tvf.name.name_strs();
        let builtin = match path[..] {
            [name] => r::BuiltinTableValuedFunction::lookup(name),
            _ => None,
        };
        let call = match builtin {
            Some(builtin) => self.resolve_builtin_tvf(builtin, tvf, scope, implicit_relation)?,
            None if tvf.is_lateral => return Err(Error::unsupported("LATERAL TVF resolution")),
            None if calls_graph_expand(tvf) => {
                self.resolve_graph_expand(tvf, scope, implicit_relation)?
            }
            None => self.resolve_catalog_tvf(tvf, scope, &path, implicit_relation)?,
        };
        let producer = builtin.map_or_else(
            || Cow::Owned(path.join(".")),
            |builtin| Cow::Borrowed(builtin.name()),
        );
        let (column_list, names) = self.tvf_output_columns(&producer, &call.result_schema);
        Ok((
            r::Scan::Tvf(Box::new(r::TvfScan {
                hint_list,
                tvf: call.identity,
                signature: r::ConcreteTvfSignature {
                    arguments: call.bound.concrete,
                    result_schema: call.result_schema,
                },
                function_call_signature: call.bound.signature,
                argument_list: call.bound.arguments,
                column_index_list: (0..column_list.len()).collect(),
                alias: tvf.alias.as_ref().map(|alias| alias.name.name.clone()),
                node_source: None,
                history_bounds: call.history_bounds,
                column_list,
            })),
            names,
        ))
    }

    fn resolve_catalog_tvf(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        path: &[&str],
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<ResolvedTvfCall> {
        let segments = crate::catalog::path_segments(path);
        let owned = match (self.templated_functions.default_project, segments.as_ref()) {
            (Some(project), [dataset, function]) => Some([project, *dataset, *function]),
            _ => None,
        };
        let lookup = owned.as_ref().map_or(path, |path| path.as_slice());
        let found = super::catalog_hit(
            self.catalog.find_table_valued_function(lookup),
            Some(tvf.name.span),
        )?;
        let Some(function) = found else {
            if is_unsupported_table_function(path) {
                return Err(Error::unsupported(format!(
                    "table function {}",
                    path.join(".")
                )));
            }
            return Err(Error::table_valued_function_not_found(
                Some(tvf.name.span),
                format!(
                    "Table-valued function not found: {}",
                    crate::lexer::keyword::to_path_literal(path)
                ),
            ));
        };
        let signature = function.signature();
        let name = path.join(".");
        let sql_name = if function.uses_upper_case_sql_name() {
            name.to_upper()
        } else {
            name.clone()
        };
        let bound =
            self.resolve_tvf_arguments(tvf, scope, signature, &sql_name, true, implicit_relation)?;
        self.catalog
            .read_stored_body(crate::catalog::StoredBodyRead::CalledTableFunction(
                &*function,
            ))?;
        if let Some(reason) = function.unsupported_call_reason() {
            return Err(Error::unsupported(reason));
        }
        let result_schema = function
            .resolve(&bound.concrete)
            .ok_or_else(|| Error::catalog_failure(Some(tvf.span), invalid_tvf_message(&name)))?;
        self.uses.stored_body = true;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Catalog(function),
            bound,
            result_schema,
            history_bounds: None,
        })
    }

    fn tvf_output_columns(
        &mut self,
        producer: &str,
        schema: &[Column],
    ) -> (Vec<r::ResolvedColumn>, SharedNames) {
        let column_list: Vec<_> = schema
            .iter()
            .map(|column| {
                self.new_column_with_collation(
                    producer,
                    Arc::<str>::from(column.name()),
                    column.ty().clone(),
                    column.collation().clone(),
                )
            })
            .collect();
        let names = shared_names(column_list.iter().cloned().map(NamedColumn::explicit_of));
        (column_list, names)
    }

    fn materialize_tvf_arguments(
        &mut self,
        call: &Call<'_>,
        resolutions: Vec<TvfArgumentResolution>,
    ) -> Result<(Vec<r::ConcreteTvfArgument>, Vec<r::TvfArgument>)> {
        let mut concrete_arguments = Vec::with_capacity(resolutions.len());
        let mut argument_list = Vec::with_capacity(resolutions.len());
        for (index, (mut resolution, expected)) in resolutions
            .into_iter()
            .zip(&call.signature.arguments)
            .enumerate()
        {
            let collation = match &resolution.argument {
                r::TvfArgument::Expr(expr) => Some((expr.value_collation(), String::new())),
                r::TvfArgument::Relation(_) => resolution
                    .relation_columns
                    .iter()
                    .find(|named| named.column.collation.is_specified())
                    .map(|named| {
                        let column = format!("column {} of ", named.name);
                        (named.column.collation.clone(), column)
                    }),
                r::TvfArgument::Omitted
                | r::TvfArgument::Model(_)
                | r::TvfArgument::Connection(_)
                | r::TvfArgument::Descriptor(_) => None,
            };
            if let Some((collation, column)) = collation
                && collation.is_specified()
            {
                return Err(Error::invalid_clause_argument(
                    Some(resolution.span),
                    format!(
                        "Collation {} on {column}argument of TVF call is not allowed",
                        super::functions::collation_debug(&collation)
                    ),
                ));
            }
            if let TableValuedFunctionArgumentKind::RelationWithSchema {
                columns,
                extra_input_columns_allowed,
            } = &expected.kind
                && !matches!(resolution.argument, r::TvfArgument::Omitted)
            {
                let extra = *extra_input_columns_allowed;
                let matches = match_relation_schema(call, &resolution, columns, extra, index)?;
                self.fit_relation_argument_to_schema(&mut resolution, &matches);
            }
            let relation_columns = resolution.relation_columns;
            let (concrete, argument) = match resolution.argument {
                r::TvfArgument::Expr(expr) => {
                    let ty = expected
                        .kind
                        .scalar_type()
                        .unwrap_or_else(|| expr.ty())
                        .clone();
                    let coerced = types::add_cast_or_convert_literal(
                        expr,
                        &ty,
                        self.fold_env(),
                        Some(resolution.span),
                    )?;
                    let literal_value = match &coerced {
                        r::Expr::Literal { value, .. } => Some(value.clone()),
                        _ => None,
                    };
                    (
                        r::ConcreteTvfArgument::Scalar { ty, literal_value },
                        r::TvfArgument::Expr(coerced),
                    )
                }
                relation @ r::TvfArgument::Relation(_) => {
                    let columns = relation_columns
                        .iter()
                        .map(|named| Column::new(named.name.as_ref(), named.column.ty.clone()))
                        .collect();
                    (r::ConcreteTvfArgument::Relation(columns), relation)
                }
                omitted @ r::TvfArgument::Omitted => (r::ConcreteTvfArgument::Omitted, omitted),
                model @ r::TvfArgument::Model(_) => (r::ConcreteTvfArgument::Model, model),
                connection @ r::TvfArgument::Connection(_) => {
                    (r::ConcreteTvfArgument::Connection, connection)
                }
                descriptor @ r::TvfArgument::Descriptor(_) => {
                    (r::ConcreteTvfArgument::Descriptor, descriptor)
                }
            };
            concrete_arguments.push(concrete);
            argument_list.push(argument);
        }

        Ok((concrete_arguments, argument_list))
    }

    fn resolve_tvf_argument(
        &mut self,
        argument: &ast::TvfArgument,
        scope: &Scope,
        expected: Option<&TableValuedFunctionArgument>,
        sql_name: &str,
        index: usize,
    ) -> Result<TvfArgumentResolution> {
        let span = argument.span;
        let argument = match &argument.value {
            ast::TvfArgumentValue::Table(clause) => {
                let (scan, names) = self.resolve_tvf_table_clause(clause, scope)?;
                return Ok(relation_argument(scan, names, false, span));
            }
            ast::TvfArgumentValue::Model(clause) => {
                r::TvfArgument::Model(self.find_model(&clause.path)?)
            }
            ast::TvfArgumentValue::Connection(clause) => {
                let name = super::connection::connection_name(clause)?;
                r::TvfArgument::Connection(self.find_connection(name, DefaultConnection::Rejected)?)
            }
            ast::TvfArgumentValue::Descriptor(descriptor) => {
                r::TvfArgument::Descriptor(Box::new(r::DescriptorArgument {
                    descriptor_column_list: Vec::new(),
                    descriptor_column_name_list: descriptor
                        .columns
                        .iter()
                        .map(|column| column.name.name.clone())
                        .collect(),
                }))
            }
            ast::TvfArgumentValue::Graph(_) => {
                return Err(Error::unsupported("graph TVF arguments"));
            }
            ast::TvfArgumentValue::Expr(expr) => {
                let span = expr.span();
                let value = named_argument_value(expr);
                let requirement: Cow<'_, str> = match expected.map(|expected| &expected.kind) {
                    None
                    | Some(
                        TableValuedFunctionArgumentKind::Scalar(_)
                        | TableValuedFunctionArgumentKind::AnyScalar,
                    ) => {
                        let expr = self.resolve_expr_in_clause(FROM_CLAUSE, value, scope)?;
                        return Ok(plain(r::TvfArgument::Expr(expr), span));
                    }
                    Some(
                        TableValuedFunctionArgumentKind::AnyRelation
                        | TableValuedFunctionArgumentKind::RelationWithSchema { .. },
                    ) => match value.unparenthesized() {
                        ast::Expr::ExpressionSubquery {
                            modifier: ast::SubqueryModifier::Scalar,
                            query,
                            ..
                        } => {
                            let alias = self.new_subquery_producer();
                            let (scan, scope) =
                                self.resolve_query(query, &alias, QueryRole::Nested)?;
                            return Ok(relation_argument(scan, scope.columns, true, span));
                        }
                        ast::Expr::Path(path) => {
                            let table = path.to_sql();
                            format!(
                                "must be a relation (i.e. table subquery); if you meant to refer \
                                 to table {table} then add the TABLE keyword before the table \
                                 name (i.e. TABLE {table})"
                            )
                            .into()
                        }
                        _ => "must be a relation (i.e. table subquery)".into(),
                    },
                    Some(TableValuedFunctionArgumentKind::AnyModel) => {
                        "must be a model specified with the MODEL keyword".into()
                    }
                    Some(TableValuedFunctionArgumentKind::AnyConnection) => {
                        "must be a connection specified with the CONNECTION keyword".into()
                    }
                    Some(TableValuedFunctionArgumentKind::AnyDescriptor { .. }) => {
                        "must be a DESCRIPTOR".into()
                    }
                };
                let name = expected
                    .and_then(|expected| expected.name.as_deref())
                    .map_or_else(String::new, |name| format!(" ('{name}')"));
                return Err(Error::invalid_clause_argument(
                    Some(value.unparenthesized().span()),
                    format!(
                        "Table-valued function {sql_name} argument {}{name} {requirement}",
                        index + 1
                    ),
                ));
            }
        };
        Ok(plain(argument, span))
    }

    pub(super) fn find_model(
        &self,
        path: &ast::PathExpression,
    ) -> Result<Arc<dyn crate::catalog::Model>> {
        let names = path.name_strs();
        super::catalog_hit(self.catalog.find_model(&names), Some(path.span))?.ok_or_else(|| {
            Error::model_not_found(
                Some(path.span),
                format!("Model not found: {}", names.join(".")),
            )
        })
    }

    fn resolve_tvf_table_clause(
        &mut self,
        clause: &ast::TableClause,
        scope: &Scope,
    ) -> Result<(r::Scan, SharedNames)> {
        if clause.where_clause.is_some() {
            return Err(Error::invalid_clause(
                Some(clause.span),
                "TABLE clause with WHERE is not supported",
            ));
        }
        let (mut scan, names) = match &clause.source {
            ast::TableClauseSource::Tvf(inner) => self.resolve_tvf(inner, scope, None)?,
            ast::TableClauseSource::Path(path) => {
                let path_names = path.name_strs();
                if let Some(index) = self.find_named_subquery(&path_names) {
                    let range_var = path_names
                        .last()
                        .expect("a path expression always has a last name")
                        .to_string();
                    let (scan, scope) = self.with_ref_scan(index, range_var, path.span)?;
                    (scan, scope.columns)
                } else {
                    let (scan, table_names) = self.scan_table(path, None)?;
                    self.read_view_body(path, &*scan.table)?;
                    (r::Scan::Table(Box::new(scan)), table_names.columns)
                }
            }
        };
        scan.set_node_source(r::NodeSource::TableClause);
        Ok((scan, names))
    }

    fn fit_relation_argument_to_schema(
        &mut self,
        resolution: &mut TvfArgumentResolution,
        matches: &[RelationColumnMatch],
    ) {
        let provided = &resolution.relation_columns[..];
        let passes_unchanged = |(slot, (index, cast_to)): (usize, &RelationColumnMatch)| {
            slot == *index && cast_to.is_none()
        };
        if provided.len() == matches.len() && matches.iter().enumerate().all(passes_unchanged) {
            return;
        }
        let producer = self.new_subquery_producer();
        let mut names = Vec::with_capacity(matches.len());
        let mut exprs = Vec::new();
        for (index, cast_to) in matches {
            let source = &provided[*index];
            let name = Arc::clone(&source.name);
            let mut column = source.column.clone();
            if let Some(ty) = cast_to {
                let cast = r::Expr::cast(r::Expr::local_column_ref(column), ty.clone());
                column = self.new_column(producer.as_str(), Arc::clone(&name), ty.clone());
                exprs.push(r::ComputedColumn {
                    column: column.clone(),
                    expr: cast,
                });
            }
            names.push(NamedColumn::explicit(name, column));
        }
        let r::TvfArgument::Relation(relation) = &mut resolution.argument else {
            unreachable!("a relation argument matched a relation signature slot")
        };
        let column_list: Vec<r::ResolvedColumn> = columns_of(&names);
        let input = std::mem::replace(&mut *relation.scan, r::Scan::SingleRow);
        *relation.scan = super::project_scan(input, exprs, column_list.clone());
        relation.argument_column_list = column_list;
        resolution.relation_columns = shared_names(names);
    }
}

fn invalid_tvf_message(name: &str) -> String {
    format!("Invalid table-valued function {name}")
}

fn invalid_tvf_message_because(name: &str, reason: &str) -> String {
    format!("{}\n{reason}", invalid_tvf_message(name))
}

fn pipe_input_slot(
    tvf: &ast::Tvf,
    sql_name: &str,
    signature: &TableValuedFunctionSignature,
    names: &[Option<ArgumentName<'_>>],
) -> Result<usize> {
    let supported = signature_text(sql_name, signature, true);
    let Some(table) = signature.first_relation_argument() else {
        return Err(Error::no_matching_signature(
            Some(tvf.span),
            format!(
                "Table-valued function cannot be called with pipe CALL syntax because its \
                 signature does not include a table-typed argument; Supported signature: \
                 {supported}"
            ),
        ));
    };
    let is_optional = |argument: &TableValuedFunctionArgument| argument.optional;
    if signature.arguments[..table].iter().any(is_optional)
        || signature.arguments[table].named_only && signature.arguments.iter().any(is_optional)
    {
        return Err(Error::unsupported(
            "implicit pipe input for catalog TVFs with optional preceding or named-only table \
             arguments",
        ));
    }
    if names.len() < table {
        let has = match names.len() {
            0 => "no arguments".to_string(),
            1 => "only 1 argument".to_string(),
            found => format!("only {found} arguments"),
        };
        return Err(Error::no_matching_signature(
            Some(tvf.span),
            format!(
                "Table-valued function call in pipe CALL requires at least {table} positional \
                 argument{} because its first table argument is in position {}, but the call has \
                 {has}; Supported signature: {supported}",
                plural(table),
                table + 1,
            ),
        ));
    }
    let positional_prefix = names
        .iter()
        .position(Option::is_some)
        .unwrap_or(names.len());
    if positional_prefix < table {
        let at = names[positional_prefix].expect("`position` found a named argument at this index");
        return Err(Error::no_matching_signature(
            Some(at.span),
            format!(
                "Table-valued function call in pipe CALL requires at least {table} positional \
                 argument{} before any named arguments because its first table argument is in \
                 position {}; Supported signature: {supported}",
                plural(table),
                table + 1,
            ),
        ));
    }
    Ok(table)
}

fn plain(argument: r::TvfArgument, span: Span) -> TvfArgumentResolution {
    TvfArgumentResolution {
        argument,
        relation_columns: no_columns(),
        is_descriptor_name_scope: false,
        span,
    }
}

fn relation_argument(
    scan: r::Scan,
    names: SharedNames,
    is_descriptor_name_scope: bool,
    span: Span,
) -> TvfArgumentResolution {
    TvfArgumentResolution {
        argument: r::TvfArgument::Relation(Box::new(r::RelationArgument {
            argument_column_list: columns_of(&names),
            scan: r::ScanSpine::new(scan),
        })),
        relation_columns: names,
        is_descriptor_name_scope,
        span,
    }
}

/// The index of the provided column that supplies a required one, and the type to cast it to.
type RelationColumnMatch = (usize, Option<Type>);

fn match_relation_schema(
    call: &Call<'_>,
    resolution: &TvfArgumentResolution,
    required: &[Column],
    extra_input_columns_allowed: bool,
    index: usize,
) -> Result<Vec<RelationColumnMatch>> {
    let provided = &resolution.relation_columns[..];
    let argument = index + 1;
    let mismatch = |message: String| {
        Err(Error::no_matching_signature(
            Some(resolution.span),
            format!(
                "{message} of {}",
                signature_text(call.sql_name, call.signature, false)
            ),
        ))
    };
    if required.iter().any(|wanted| {
        *wanted.collation() != Collation::Unspecified
            || *wanted.type_parameter_tree() != TypeParameterTree::default()
    }) {
        return Err(Error::unsupported(
            "a table argument to a table-valued function whose declared schema gives a column a \
             collation or type parameters",
        ));
    }
    let provided_is_value_table = resolution.relation_columns.is_value_table();
    let mut supplying: Vec<(&str, usize)> = Vec::with_capacity(required.len());
    for (provided_index, column) in provided.iter().enumerate() {
        if !required
            .iter()
            .any(|wanted| wanted.name().eq_ignore_case(&column.name))
        {
            if extra_input_columns_allowed || provided_is_value_table {
                continue;
            }
            return mismatch(format!(
                "Function does not allow extra input column named \"{}\" for argument \
                     {argument}",
                column.name
            ));
        }
        if supplying
            .iter()
            .any(|(seen, _)| seen.eq_ignore_case(&column.name))
        {
            return mismatch(format!(
                "Table-valued function does not allow duplicate input columns named \"{}\" \
                     for argument {argument}",
                column.name
            ));
        }
        supplying.push((&column.name, provided_index));
    }
    let mut matches = Vec::with_capacity(required.len());
    for wanted in required {
        let Some(&(_, provided_index)) = supplying
            .iter()
            .find(|(name, _)| name.eq_ignore_case(wanted.name()))
        else {
            return mismatch(format!(
                "Required column \"{}\" not found in table passed as argument {argument}",
                wanted.name()
            ));
        };
        let supplied = &provided[provided_index].column.ty;
        let cast_to = if supplied.equals(wanted.ty()) {
            None
        } else if types::coerces_implicitly(supplied, wanted.ty()) {
            Some(wanted.ty().clone())
        } else {
            return mismatch(format!(
                "Invalid type {} for column \"{} {}\" of argument {argument}",
                supplied.short_type_name(),
                wanted.name(),
                wanted.ty().short_type_name()
            ));
        };
        matches.push((provided_index, cast_to));
    }
    Ok(matches)
}

fn calls_graph_expand(tvf: &ast::Tvf) -> bool {
    matches!(tvf.name.names.as_slice(), [name] if name.name.eq_ignore_case("GRAPH_EXPAND"))
}
