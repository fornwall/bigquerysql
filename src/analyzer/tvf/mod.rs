use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use crate::ast;
use crate::catalog::{
    Column, GraphEdgeTable, GraphNodeTable, GraphPropertyDefinition, GraphPropertyKind,
    GraphPropertyValue, TableValuedFunctionArgumentKind, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};
use crate::error::plural;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{Collation, Type, TypeParameterTree};

use super::array::FROM_CLAUSE;
use super::connection::DefaultConnection;
use super::functions::message::{argument_user_facing_name, unable_to_coerce};
use super::functions::named::{
    at_argument, bind_tvf_arguments, declared_tvf_slot, named_argument_value, tvf_argument_slots,
    written_argument_name,
};
use super::functions::{
    WrittenName, duplicate_or_trailing_positional, misplaced_argument, not_found_in_signature,
};
use super::scope::{Lookup, NameList};
use super::{Analyzer, ExprContext, NamedColumn, Scope, types};

mod arguments;
mod builtins;
mod graph_expand;
mod signature;

use arguments::{BoundArguments, OmittedArguments, TvfCall, match_signatures};
pub use signature::relation_schema_text;
use signature::{
    SignatureMismatch, TvfMatchCost, WrittenCall, arity_mismatch, match_tvf_signature,
    signature_text, tvf_signature_error, wrong_argument_kind,
};

const NON_SCALAR_GRAPH_EXPAND_ARGUMENT: &str = "non-scalar GRAPH_EXPAND argument";

#[derive(PartialEq, Eq, Clone, Copy)]
enum ArgumentSlot {
    Scalar,
    Relation,
    Model,
    Connection,
    Descriptor {
        resolution_table_offset: Option<usize>,
    },
}

impl ArgumentSlot {
    fn of(kind: &TableValuedFunctionArgumentKind) -> Self {
        match kind {
            TableValuedFunctionArgumentKind::Scalar(_)
            | TableValuedFunctionArgumentKind::AnyScalar => Self::Scalar,
            TableValuedFunctionArgumentKind::AnyRelation
            | TableValuedFunctionArgumentKind::RelationWithSchema { .. } => Self::Relation,
            TableValuedFunctionArgumentKind::AnyModel => Self::Model,
            TableValuedFunctionArgumentKind::AnyConnection => Self::Connection,
            TableValuedFunctionArgumentKind::AnyDescriptor {
                resolution_table_offset,
            } => Self::Descriptor {
                resolution_table_offset: *resolution_table_offset,
            },
        }
    }
}

#[derive(Clone)]
struct TvfArgumentResolution {
    argument: r::TvfArgument,
    relation_names: Option<Vec<NamedColumn>>,
    is_descriptor_name_scope: bool,
    span: Option<Span>,
}

/// A TVF call resolved up to its output schema, before its columns are allocated.
struct ResolvedTvfCall {
    identity: r::TableValuedFunctionIdentity,
    bound: BoundArguments,
    result_schema: Vec<Column>,
    history_bounds: Option<r::HistoryBounds>,
}

impl Analyzer<'_> {
    pub(super) fn resolve_tvf(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.resolve_tvf_with_implicit_relation(tvf, scope, None)
    }

    pub(super) fn resolve_pipe_call(
        &mut self,
        tvf: &ast::Tvf,
        input: r::Scan,
        input_scope: &Scope,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let argument_scope = Scope::empty().correlated_by(self.correlation.clone());
        self.resolve_tvf_with_input_relation(
            tvf,
            input,
            input_scope.columns.entries().to_vec(),
            &argument_scope,
        )
    }

    pub(super) fn resolve_tvf_with_input_relation(
        &mut self,
        tvf: &ast::Tvf,
        input: r::Scan,
        names: Vec<NamedColumn>,
        argument_scope: &Scope,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        if let Some(span) = tvf.args.iter().find_map(|argument| match argument.value {
            ast::TvfArgumentValue::Expr(ast::Expr::InputTableArgument { span }) => Some(span),
            _ => None,
        }) {
            return Err(Error::invalid_clause_argument(
                Some(span),
                "INPUT TABLE arguments are not supported",
            ));
        }
        let implicit = relation_argument(input, names, true);
        self.resolve_tvf_with_implicit_relation(tvf, argument_scope, Some(implicit))
    }

    fn resolve_tvf_with_implicit_relation(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        self.check_postfix_table_operators(tvf.pivot.is_some(), &tvf.postfix)?;
        let hint_list = self.resolve_hint(tvf.hint.as_deref())?;
        let builtin = match tvf.name.names.as_slice() {
            [name] => r::BuiltinTableValuedFunction::lookup(&name.name),
            _ => None,
        };
        let (name, call) = match builtin {
            Some(builtin) => (
                Cow::Borrowed(builtin.name()),
                self.resolve_builtin_tvf(builtin, tvf, scope, implicit_relation)?,
            ),
            None => {
                let (name, call) = self.resolve_named_tvf(tvf, scope, implicit_relation)?;
                (Cow::Owned(name), call)
            }
        };
        let (column_list, names) = self.tvf_output_columns(&name, &call.result_schema);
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

    /// Resolves a call to a catalog TVF or to `GRAPH_EXPAND`, returning its written name.
    fn resolve_named_tvf(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<(String, ResolvedTvfCall)> {
        if tvf.is_lateral {
            return Err(Error::unsupported("LATERAL TVF resolution"));
        }
        let path = super::name_strs(&tvf.name);
        let name = path.join(".");
        let call = if calls_graph_expand(tvf) {
            let (call, bound) =
                self.resolve_graph_expand(tvf, scope, implicit_relation.is_some())?;
            let TableValuedFunctionResult::RelationWithSchema(columns) = &bound.signature.result
            else {
                unreachable!("resolve_graph_expand gives GRAPH_EXPAND a fixed schema")
            };
            ResolvedTvfCall {
                identity: r::TableValuedFunctionIdentity::GraphExpand(call),
                result_schema: columns.clone(),
                bound,
                history_bounds: None,
            }
        } else {
            let (function, bound) =
                self.resolve_catalog_tvf(tvf, scope, &path, implicit_relation)?;
            self.catalog
                .read_stored_body(crate::catalog::StoredBodyRead::CalledTableFunction(
                    &*function,
                ))?;
            if let Some(reason) = function.unsupported_call_reason() {
                return Err(Error::unsupported(reason));
            }
            let result_schema = function
                .resolve(&bound.signature, &bound.concrete)
                .ok_or_else(|| {
                    Error::catalog_failure(Some(tvf.span), invalid_tvf_sentence(&name))
                })?;
            self.facts.reads_stored_body = true;
            ResolvedTvfCall {
                identity: r::TableValuedFunctionIdentity::Catalog(function),
                bound,
                result_schema,
                history_bounds: None,
            }
        };
        Ok((name, call))
    }

    fn resolve_catalog_tvf(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        path: &[&str],
        implicit_relation: Option<TvfArgumentResolution>,
    ) -> Result<(Arc<dyn crate::catalog::TableValuedFunction>, BoundArguments)> {
        let segments = crate::catalog::written_path_segments(path);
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
            return Err(Error::table_valued_function_not_found(
                Some(tvf.name.span),
                format!(
                    "Table-valued function not found: {}",
                    crate::lexer::keyword::to_path_literal(path)
                ),
            ));
        };
        let signatures = function.signatures();
        if signatures
            .iter()
            .any(|signature| signature.arguments.iter().any(|argument| argument.optional))
        {
            let [signature] = signatures else {
                return Err(Error::unsupported(
                    "overloaded catalog TVFs with optional arguments",
                ));
            };
            if implicit_relation.is_some()
                && let Some(table) = signature.first_relation_argument()
                && (signature.arguments[table].named_only
                    || signature.arguments[..table]
                        .iter()
                        .any(|argument| argument.optional))
            {
                return Err(Error::unsupported(
                    "implicit pipe input for catalog TVFs with optional preceding or named-only table arguments",
                ));
            }
        }
        let sql_name = if function.uses_upper_case_sql_name() {
            path.join(".").to_upper()
        } else {
            path.join(".")
        };
        let bound = self.resolve_tvf_arguments(
            tvf,
            scope,
            TvfCall {
                signatures,
                sql_name: &sql_name,
                first_argument_check: None,
                omitted: OmittedArguments::TrimTrailing,
            },
            implicit_relation,
        )?;
        Ok((function, bound))
    }

    fn tvf_output_columns(
        &mut self,
        producer: &str,
        schema: &[Column],
    ) -> (Vec<r::ResolvedColumn>, Vec<NamedColumn>) {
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
        let names = column_list
            .iter()
            .cloned()
            .map(NamedColumn::explicit_of)
            .collect();
        (column_list, names)
    }

    fn materialize_tvf_arguments(
        &mut self,
        tvf: &ast::Tvf,
        signature: &TableValuedFunctionSignature,
        resolutions: Vec<TvfArgumentResolution>,
    ) -> Result<(Vec<r::ConcreteTvfArgument>, Vec<r::TvfArgument>)> {
        let mut concrete_arguments = Vec::with_capacity(resolutions.len());
        let mut argument_list = Vec::with_capacity(resolutions.len());
        for (index, (mut resolution, expected)) in resolutions
            .into_iter()
            .zip(&signature.arguments)
            .enumerate()
        {
            let collation = match &resolution.argument {
                r::TvfArgument::Expr(expr) => {
                    let collation = expr.value_collation();
                    collation.is_specified().then_some((collation, None))
                }
                r::TvfArgument::Relation(_) => {
                    resolution.relation_names.as_ref().and_then(|columns| {
                        columns
                            .iter()
                            .find(|column| column.column.collation.is_specified())
                            .map(|column| {
                                (column.column.collation.clone(), Some(column.name.clone()))
                            })
                    })
                }
                r::TvfArgument::Omitted
                | r::TvfArgument::Model(_)
                | r::TvfArgument::Connection(_)
                | r::TvfArgument::Descriptor(_) => None,
            };
            if let Some((collation, column)) = collation {
                let column = column.map_or_else(String::new, |name| format!("column {name} of "));
                return Err(Error::invalid_clause_argument(
                    resolution.span.or(Some(tvf.span)),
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
                let Ok(matches) = match_relation_schema(
                    &resolution,
                    columns,
                    *extra_input_columns_allowed,
                    index,
                ) else {
                    unreachable!("the matched signature already accepted this relation argument")
                };
                self.fit_relation_argument_to_schema(&mut resolution, columns, &matches);
            }
            let relation_names = resolution.relation_names;
            match resolution.argument {
                r::TvfArgument::Omitted => {
                    concrete_arguments.push(r::ConcreteTvfArgument::Omitted);
                    argument_list.push(r::TvfArgument::Omitted);
                }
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
                        resolution.span,
                    )?;
                    let literal_value = match &coerced {
                        r::Expr::Literal { value, .. } => Some(value.clone()),
                        _ => None,
                    };
                    concrete_arguments.push(r::ConcreteTvfArgument::Scalar { ty, literal_value });
                    argument_list.push(r::TvfArgument::Expr(coerced));
                }
                r::TvfArgument::Relation(relation) => {
                    concrete_arguments.push(r::ConcreteTvfArgument::Relation(
                        relation_names
                            .expect("a relation argument carries the name list it was resolved to")
                            .iter()
                            .map(|named| Column::new(named.name.as_ref(), named.column.ty.clone()))
                            .collect(),
                    ));
                    argument_list.push(r::TvfArgument::Relation(relation));
                }
                model @ r::TvfArgument::Model(_) => {
                    concrete_arguments.push(r::ConcreteTvfArgument::Model);
                    argument_list.push(model);
                }
                connection @ r::TvfArgument::Connection(_) => {
                    concrete_arguments.push(r::ConcreteTvfArgument::Connection);
                    argument_list.push(connection);
                }
                descriptor @ r::TvfArgument::Descriptor(_) => {
                    concrete_arguments.push(r::ConcreteTvfArgument::Descriptor);
                    argument_list.push(descriptor);
                }
            }
        }

        Ok((concrete_arguments, argument_list))
    }

    fn resolve_tvf_argument(
        &mut self,
        argument: &ast::TvfArgument,
        scope: &Scope,
        slot: ArgumentSlot,
        sql_name: &str,
        index: usize,
        argument_name: Option<&str>,
    ) -> Result<TvfArgumentResolution> {
        match &argument.value {
            ast::TvfArgumentValue::Table(clause) => {
                let (scan, names) = self.resolve_tvf_table_clause(clause, scope)?;
                Ok(relation_argument(scan, names, false))
            }
            ast::TvfArgumentValue::Model(clause) => {
                Ok(plain(r::TvfArgument::Model(self.find_model(&clause.path)?)))
            }
            ast::TvfArgumentValue::Connection(clause) => {
                let name = super::connection::connection_name(clause)?;
                Ok(plain(r::TvfArgument::Connection(
                    self.find_connection(name, DefaultConnection::Rejected)?,
                )))
            }
            ast::TvfArgumentValue::Descriptor(descriptor) => Ok(plain(r::TvfArgument::Descriptor(
                Box::new(r::DescriptorArgument {
                    descriptor_column_list: Vec::new(),
                    descriptor_column_name_list: descriptor
                        .columns
                        .columns
                        .iter()
                        .map(|column| column.name.name.clone())
                        .collect(),
                }),
            ))),
            ast::TvfArgumentValue::Graph(_) => Err(Error::unsupported("graph TVF arguments")),
            ast::TvfArgumentValue::Expr(expr) => match slot {
                ArgumentSlot::Scalar => Ok(plain(r::TvfArgument::Expr(
                    self.in_context(ExprContext::clause(FROM_CLAUSE), |analyzer| {
                        analyzer.resolve_expr(named_argument_value(expr), scope)
                    })?,
                ))),
                ArgumentSlot::Relation => {
                    let unparenthesized = named_argument_value(expr).unparenthesized();
                    let ast::Expr::ExpressionSubquery {
                        modifier: ast::SubqueryModifier::Scalar,
                        hint,
                        query,
                        ..
                    } = unparenthesized
                    else {
                        return Err(wrong_argument_kind(
                            sql_name,
                            index,
                            argument_name,
                            slot,
                            unparenthesized,
                        ));
                    };
                    debug_assert!(
                        hint.is_none(),
                        "a scalar expression subquery never carries a hint: the parser reads one \
                         only after EXISTS",
                    );
                    let alias = self.new_subquery_producer();
                    let (mut scan, names) = self.resolve_query(query, &alias)?;
                    scan.clear_is_ordered();
                    Ok(relation_argument(scan, names, true))
                }
                ArgumentSlot::Model
                | ArgumentSlot::Connection
                | ArgumentSlot::Descriptor { .. } => Err(wrong_argument_kind(
                    sql_name,
                    index,
                    argument_name,
                    slot,
                    named_argument_value(expr).unparenthesized(),
                )),
            },
        }
    }

    pub(super) fn find_model(
        &self,
        path: &ast::PathExpression,
    ) -> Result<Arc<dyn crate::catalog::Model>> {
        let names = super::name_strs(path);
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
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        if clause.where_clause.is_some() {
            return Err(Error::invalid_clause(
                Some(clause.span),
                "TABLE clause with WHERE is not supported",
            ));
        }
        let (mut scan, names) = match &clause.source {
            ast::TableClauseSource::Tvf(inner) => self.resolve_tvf(inner, scope)?,
            ast::TableClauseSource::Path(path) => {
                let path_names = super::name_strs(path);
                if let Some(index) = self.find_named_subquery(&path_names) {
                    let range_var = path_names
                        .last()
                        .expect("a path expression always has a last name")
                        .to_string();
                    let (scan, scope) = self.with_ref_scan(index, range_var, path.span)?;
                    let names = scope.columns.entries().to_vec();
                    (scan, names)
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
        required: &[Column],
        matches: &[RelationColumnMatch],
    ) {
        let provided = provided_relation_columns(resolution);
        if !relation_argument_needs_projection(provided, required, matches) {
            return;
        }
        let sources: Vec<(Arc<str>, r::ResolvedColumn, Option<Type>)> = matches
            .iter()
            .map(|matched| {
                let source = &provided[matched.provided_index];
                let cast_to = matched.cast_to.clone().or_else(|| {
                    (source.column.collation != Collation::Unspecified)
                        .then(|| source.column.ty.clone())
                });
                (Arc::clone(&source.name), source.column.clone(), cast_to)
            })
            .collect();
        let producer = self.new_subquery_producer();
        let mut names = Vec::with_capacity(sources.len());
        let mut exprs = Vec::new();
        for (name, source, cast_to) in sources {
            match cast_to {
                None => names.push(NamedColumn::explicit(name, source)),
                Some(ty) => {
                    let column = self.new_column(producer.as_str(), Arc::clone(&name), ty.clone());
                    exprs.push(r::ComputedColumn {
                        column: column.clone(),
                        expr: r::Expr::cast(r::Expr::local_column_ref(source), ty),
                    });
                    names.push(NamedColumn::explicit(name, column));
                }
            }
        }
        let r::TvfArgument::Relation(relation) = &mut resolution.argument else {
            unreachable!("a relation argument matched a relation signature slot")
        };
        let column_list: Vec<r::ResolvedColumn> =
            names.iter().map(|named| named.column.clone()).collect();
        let input = std::mem::replace(&mut *relation.scan, r::Scan::SingleRow);
        *relation.scan = super::project_scan(input, exprs, column_list.clone());
        relation.argument_column_list = column_list;
        resolution.relation_names = Some(names);
    }
}

fn invalid_tvf_sentence(name: &str) -> String {
    format!("Invalid table-valued function {name}")
}

fn invalid_tvf_sentence_because(name: &str, reason: &str) -> String {
    format!("{}\n{reason}", invalid_tvf_sentence(name))
}

fn pipe_call_without_table_argument(
    tvf: &ast::Tvf,
    sql_name: &str,
    signature: &TableValuedFunctionSignature,
) -> Error {
    Error::no_matching_signature(
        Some(tvf.span),
        format!(
            "Table-valued function cannot be called with pipe CALL syntax because its signature \
             does not include a table-typed argument; Supported signature: {}",
            signature_text(sql_name, signature, true)
        ),
    )
}

fn pipe_input_slot(
    tvf: &ast::Tvf,
    path: &[&str],
    sql_name: &str,
    slot_signature: Option<&TableValuedFunctionSignature>,
    signatures: &[TableValuedFunctionSignature],
    written: &[Option<WrittenName<'_>>],
) -> Result<usize> {
    debug_assert!(
        !(path.len() == 1 && path[0].eq_ignore_case("GRAPH_EXPAND")),
        "GRAPH_EXPAND resolves a pipe CALL from its property graph"
    );
    let [signature] = signatures else {
        return slot_signature
            .and_then(TableValuedFunctionSignature::first_relation_argument)
            .ok_or_else(|| {
                Error::no_matching_signature(
                    Some(tvf.span),
                    format!(
                        "Table-valued function {} does not have a relation argument for the \
                         input table",
                        path.join(".")
                    ),
                )
            });
    };
    let supported = signature_text(sql_name, signature, true);
    let Some(table) = signature.first_relation_argument() else {
        return Err(pipe_call_without_table_argument(tvf, sql_name, signature));
    };
    if written.len() < table {
        let has = match written.len() {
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
    let positional_prefix = written
        .iter()
        .position(Option::is_some)
        .unwrap_or(written.len());
    if positional_prefix < table {
        let at =
            written[positional_prefix].expect("`position` found a named argument at this index");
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

fn plain(argument: r::TvfArgument) -> TvfArgumentResolution {
    TvfArgumentResolution {
        argument,
        relation_names: None,
        is_descriptor_name_scope: false,
        span: None,
    }
}

fn relation_argument(
    scan: r::Scan,
    names: Vec<NamedColumn>,
    is_descriptor_name_scope: bool,
) -> TvfArgumentResolution {
    TvfArgumentResolution {
        argument: r::TvfArgument::Relation(Box::new(r::RelationArgument {
            argument_column_list: names.iter().map(|named| named.column.clone()).collect(),
            scan: r::ScanSpine::new(scan),
        })),
        relation_names: Some(names),
        is_descriptor_name_scope,
        span: None,
    }
}

struct RelationColumnMatch {
    provided_index: usize,
    cast_to: Option<Type>,
}

fn provided_relation_columns(resolution: &TvfArgumentResolution) -> &[NamedColumn] {
    resolution
        .relation_names
        .as_deref()
        .expect("a relation argument carries the name list it was resolved to")
}

fn match_relation_schema(
    resolution: &TvfArgumentResolution,
    required: &[Column],
    extra_input_columns_allowed: bool,
    index: usize,
) -> std::result::Result<Vec<RelationColumnMatch>, SignatureMismatch> {
    let provided = provided_relation_columns(resolution);
    let argument = index + 1;
    if required.iter().any(|wanted| {
        *wanted.collation() != Collation::Unspecified
            || *wanted.type_parameter_tree() != TypeParameterTree::default()
    }) {
        return Err(SignatureMismatch::Unported(
            "a table-valued function whose required relation schema declares a collation or a \
             type parameter on a column: upstream's CoerceOrRearrangeTVFRelationArgColumns casts \
             each provided column with those type modifiers applied, where the projection built \
             here casts to the required type alone and would drop them",
        ));
    }
    let provided_is_value_table = provided.len() == 1 && provided[0].is_value_table_column;
    let mut supplying: Vec<(&str, usize)> = Vec::with_capacity(required.len());
    for (provided_index, column) in provided.iter().enumerate() {
        if !required
            .iter()
            .any(|wanted| wanted.name().eq_ignore_case(&column.name))
        {
            if extra_input_columns_allowed || provided_is_value_table {
                continue;
            }
            return Err(SignatureMismatch::BadArgument {
                index,
                message: format!(
                    "Function does not allow extra input column named \"{}\" for argument \
                     {argument}",
                    column.name
                ),
            });
        }
        if supplying
            .iter()
            .any(|(seen, _)| seen.eq_ignore_case(&column.name))
        {
            return Err(SignatureMismatch::BadArgument {
                index,
                message: format!(
                    "Table-valued function does not allow duplicate input columns named \"{}\" \
                     for argument {argument}",
                    column.name
                ),
            });
        }
        supplying.push((&column.name, provided_index));
    }
    let mut matches = Vec::with_capacity(required.len());
    for wanted in required {
        let Some(&(_, provided_index)) = supplying
            .iter()
            .find(|(name, _)| name.eq_ignore_case(wanted.name()))
        else {
            return Err(SignatureMismatch::BadArgument {
                index,
                message: format!(
                    "Required column \"{}\" not found in table passed as argument {argument}",
                    wanted.name()
                ),
            });
        };
        let supplied = &provided[provided_index].column.ty;
        let cast_to = if supplied.equals(wanted.ty()) {
            None
        } else if types::coerces_implicitly(supplied, wanted.ty()) {
            Some(wanted.ty().clone())
        } else {
            return Err(SignatureMismatch::BadArgument {
                index,
                message: format!(
                    "Invalid type {} for column \"{} {}\" of argument {argument}",
                    supplied.short_type_name(),
                    wanted.name(),
                    wanted.ty().short_type_name()
                ),
            });
        };
        matches.push(RelationColumnMatch {
            provided_index,
            cast_to,
        });
    }
    Ok(matches)
}

fn relation_argument_needs_projection(
    provided: &[NamedColumn],
    required: &[Column],
    matches: &[RelationColumnMatch],
) -> bool {
    provided.len() != required.len()
        || matches.iter().enumerate().any(|(slot, matched)| {
            matched.cast_to.is_some()
                || matched.provided_index != slot
                || provided[matched.provided_index].column.collation != Collation::Unspecified
        })
}

fn is_written_string_reference(expr: &r::Expr) -> bool {
    matches!(
        expr,
        r::Expr::Literal { .. } | r::Expr::Parameter { .. } | r::Expr::Constant { .. }
    ) && *expr.ty() == Type::String
}

pub(super) fn calls_graph_expand(tvf: &ast::Tvf) -> bool {
    matches!(tvf.name.names.as_slice(), [name] if name.name.eq_ignore_case("GRAPH_EXPAND"))
}
