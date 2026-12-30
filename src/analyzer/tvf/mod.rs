use crate::ascii::AsciiCase as _;
use crate::bigquery::table_function;
use std::borrow::Cow;
use std::sync::Arc;

use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::tables_before_analysis::unsupported_table;
use crate::catalog::{
    Column, GraphEdgeTable, GraphPropertyDefinition, GraphPropertyValue, Model,
    TableValuedFunctionArgument, TableValuedFunctionArgumentKind,
};
use crate::error::plural;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::{Collation, Type, TypeParameterTree};

use super::array::FROM_CLAUSE;
use super::ddl::function::is_value_table_schema;
use super::functions::message::{argument_user_facing_name, unable_to_coerce};
use super::functions::named::{
    argument_name, argument_value, at_argument, does_not_exist_in_signature,
    duplicates_positional_argument, position_of_name, required_argument_is_not_provided,
    requires_argument_name,
};
use super::functions::{ArgumentName, misplaced_argument};
use super::{
    Analyzer, NamedColumn, POSITIONAL_PARAMETERS, Scope, SharedNames, columns_of,
    range_variable_name, shared_names, types,
};

mod arguments;
mod builtins;
mod graph_expand;
mod prefixed;
mod signature;

pub(crate) use builtins::check_planned_builtin_tvf;
pub use signature::relation_schema_text;
pub(crate) use signature::signature_text;
use signature::{Call, arity_mismatch, check_arguments, tvf_signature_error};

/// An argument of a call, before it is matched to one that the function declares.
struct PassedArgument {
    value: PassedValue,
    span: Span,
}

enum PassedValue {
    Omitted,
    Expr(r::Expr),
    Model(Arc<Model>),
    Relation(r::Scan, SharedNames),
    /// What no function takes, by the name that errors give it.
    Unfit(&'static str),
}

/// A TVF call resolved up to its output schema, before its columns are allocated.
pub(crate) struct ResolvedTvfCall {
    identity: r::TableValuedFunctionIdentity,
    arguments: Vec<r::TvfArgument>,
    result_schema: Vec<Column>,
}

/// The arguments that a function declares.
pub(crate) fn declared_arguments(
    function: &r::TableValuedFunctionIdentity,
) -> Cow<'_, [TableValuedFunctionArgument]> {
    match function {
        r::TableValuedFunctionIdentity::Builtin(builtin) => builtins::declared(builtin).into(),
        r::TableValuedFunctionIdentity::GraphExpand(_) => graph_expand::declared().into(),
        r::TableValuedFunctionIdentity::Prefixed(name) => {
            let signature = table_function::signature(&[name]);
            signature
                .map_or_else(Vec::new, table_function::declared)
                .into()
        }
        r::TableValuedFunctionIdentity::Catalog(function) => {
            function.signature.arguments[..].into()
        }
    }
}

fn table_function_not_found(name: &ast::PathExpression) -> Error {
    Error::analysis_of(
        AnalysisKind::TableValuedFunctionNotFound,
        name.span,
        format!("Table-valued function not found: {}", name.to_sql()),
    )
}

impl Analyzer<'_> {
    /// Resolves a call, whose table argument `input` provides in a pipe or graph `CALL`.
    pub(super) fn resolve_tvf(
        &mut self,
        tvf: &ast::Tvf,
        scope: &Scope,
        input: Option<(r::Scan, SharedNames)>,
    ) -> Result<(r::Scan, SharedNames)> {
        self.check_postfix_table_operators(tvf.pivot.is_some(), &tvf.postfix)?;
        let hint_list = self.resolve_hint(tvf.hint.as_deref())?;
        if self.enclosing.evaluated_before_analysis {
            return Err(table_function_not_found(&tvf.name));
        }
        let path = tvf.name.name_strs();
        let builtin = match path[..] {
            [name] => r::BuiltinTableValuedFunctionCall::unresolved(name),
            _ => None,
        };
        let call = match builtin {
            Some(builtin) => self.resolve_builtin_tvf(builtin, tvf, scope, input)?,
            None if matches!(path[..], [name] if name.eq_ignore_case(graph_expand::SQL_NAME)) => {
                self.resolve_graph_expand(tvf, scope, input)?
            }
            None => self.resolve_catalog_tvf(tvf, scope, &path, input)?,
        };
        let producer = match &call.identity {
            r::TableValuedFunctionIdentity::Builtin(call) => Cow::Borrowed(call.name()),
            _ => Cow::Owned(path.join(".")),
        };
        let (column_list, names) = self.tvf_output_columns(&producer, &call.result_schema);
        Ok((
            r::Scan::Tvf(Box::new(r::TvfScan {
                hint_list,
                tvf: call.identity,
                argument_list: call.arguments,
                result_schema: call.result_schema,
                column_index_list: (0..column_list.len()).collect(),
                alias: tvf.alias.as_ref().map(|alias| alias.name.name.clone()),
                node_source: None,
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
        input: Option<(r::Scan, SharedNames)>,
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
            return match table_function::signature(&segments) {
                Some(signature) => self.resolve_prefixed_tvf(signature, tvf, scope, input),
                None => Err(table_function_not_found(&tvf.name)),
            };
        };
        let name = path.join(".");
        let declared = &function.signature.arguments;
        let arguments = self.resolve_tvf_arguments(tvf, scope, declared, &name, input)?;
        self.catalog
            .read_stored_body(crate::catalog::StoredBodyRead::CalledTableFunction(
                &*function,
            ))?;
        let function = match function.templated_body() {
            Some(body) => self.specialize_table_function(&*function, &body, tvf, &arguments)?,
            None => function,
        };
        let result_schema = function.resolve(&arguments).ok_or_else(|| {
            Error::analysis_of(
                AnalysisKind::CatalogFailure,
                tvf.span,
                invalid_tvf_message(&name),
            )
        })?;
        self.uses.stored_body = true;
        Ok(ResolvedTvfCall {
            identity: r::TableValuedFunctionIdentity::Catalog(function),
            arguments,
            result_schema,
        })
    }

    fn tvf_output_columns(
        &mut self,
        producer: &str,
        schema: &[Column],
    ) -> (Vec<r::ResolvedColumn>, SharedNames) {
        let is_value_table = is_value_table_schema(schema);
        let column_list: Vec<_> = schema
            .iter()
            .map(|column| {
                let name = if is_value_table {
                    "$col0".into()
                } else {
                    Arc::clone(&column.name)
                };
                let collation = column.collation.clone();
                self.new_column_with_collation(producer, name, column.ty.clone(), collation)
            })
            .collect();
        let named = if is_value_table {
            NamedColumn::value_table_of
        } else {
            NamedColumn::explicit_of
        };
        let names = shared_names(column_list.iter().cloned().map(named));
        (column_list, names)
    }

    /// Turns an argument that matches `expected` into the one of the resolved call.
    fn fit_tvf_argument(
        &mut self,
        argument: PassedArgument,
        expected: &TableValuedFunctionArgument,
        matches: Option<Vec<RelationColumnMatch>>,
    ) -> Result<r::TvfArgument> {
        let span = argument.span;
        let reject_collation = |collation: &Collation, of_column: &dyn std::fmt::Display| {
            if !collation.is_specified() {
                return Ok(());
            }
            Err(invalid!(
                span,
                "Collation {} on {of_column}argument of TVF call is not allowed",
                super::functions::collation_debug(collation)
            ))
        };
        Ok(match argument.value {
            PassedValue::Omitted => r::TvfArgument::Omitted,
            PassedValue::Expr(expr) => {
                reject_collation(&expr.value_collation(), &"")?;
                let ty = expected.kind.scalar_type().unwrap_or_else(|| expr.ty());
                let ty = ty.clone();
                r::TvfArgument::Expr(types::add_cast_or_convert_literal(
                    expr,
                    &ty,
                    self.fold_env(),
                    Some(span),
                )?)
            }
            PassedValue::Model(model) => r::TvfArgument::Model(model),
            PassedValue::Relation(scan, names) => {
                for named in names.iter() {
                    let of_column = format_args!("column {} of ", named.name);
                    reject_collation(&named.column.collation, &of_column)?;
                }
                let (scan, names) = match matches {
                    Some(matches) => self.fit_relation_to_schema(scan, names, &matches),
                    None => (scan, names),
                };
                let is_value_table = names.is_value_table();
                let column = |named: &NamedColumn| {
                    let name = if is_value_table { "" } else { &*named.name };
                    Column::new(name, named.column.ty.clone())
                };
                r::TvfArgument::Relation(Box::new(r::RelationArgument {
                    argument_column_list: columns_of(&names),
                    schema: names.iter().map(column).collect(),
                    scan: r::Spine::new(scan),
                }))
            }
            PassedValue::Unfit(name) => unreachable!("{name} matched a declared argument"),
        })
    }

    fn resolve_tvf_argument(
        &mut self,
        argument: &ast::TvfArgument,
        scope: &Scope,
        expected: Option<&TableValuedFunctionArgument>,
        sql_name: &str,
        index: usize,
    ) -> Result<PassedArgument> {
        let mut span = argument.span;
        let value = match &argument.value {
            ast::TvfArgumentValue::Table(clause) => {
                let (scan, names) = self.resolve_tvf_table_clause(clause, scope)?;
                PassedValue::Relation(scan, names)
            }
            ast::TvfArgumentValue::Model(clause) => {
                PassedValue::Model(self.find_model(&clause.path)?)
            }
            ast::TvfArgumentValue::Connection(clause) => {
                self.check_connection_argument(clause)?;
                PassedValue::Unfit("CONNECTION")
            }
            ast::TvfArgumentValue::Descriptor(_) => PassedValue::Unfit("INT64"),
            // BigQuery looks for the graph where none is, so even one that exists is not found.
            ast::TvfArgumentValue::Graph(clause) => reject!(
                clause.path.span,
                "Property graph not found: {}",
                clause.path.to_sql()
            ),
            ast::TvfArgumentValue::Expr(expr) => {
                span = expr.span();
                let value = argument_value(expr);
                if matches!(
                    value,
                    ast::Expr::Lambda { .. } | ast::Expr::FunctionRefArg { .. }
                ) {
                    reject!(value.span(), "Lambda arguments are not implemented for TVF");
                }
                match expected {
                    Some(expected) if expected.kind == TableValuedFunctionArgumentKind::Model => {
                        reject!(
                            value.span(),
                            "Table-valued function {sql_name} argument {} must be a model \
                             specified with the MODEL keyword",
                            index + 1
                        )
                    }
                    Some(expected) if expected.kind.is_relation() => {
                        let query = relation_subquery(value, expected, sql_name, index)?;
                        let alias = self.new_subquery_producer();
                        let (scan, scope) = self.resolve_query(query, &alias)?;
                        PassedValue::Relation(scan, scope.columns)
                    }
                    _ => PassedValue::Expr(self.resolve_expr_in(FROM_CLAUSE, value, scope)?),
                }
            }
        };
        Ok(PassedArgument { value, span })
    }

    pub(super) fn find_model(&self, path: &ast::PathExpression) -> Result<Arc<Model>> {
        let names = path.name_strs();
        super::catalog_hit(self.catalog.find_model(&names), Some(path.span))?.ok_or_else(|| {
            Error::analysis_of(
                AnalysisKind::ModelNotFound,
                path.span,
                format!("Model not found: {}", names.join(".")),
            )
            .with_object_path(names.iter().copied())
        })
    }

    fn resolve_tvf_table_clause(
        &mut self,
        clause: &ast::TableClause,
        scope: &Scope,
    ) -> Result<(r::Scan, SharedNames)> {
        if let Some(error) = unsupported_table_clause(clause) {
            return Err(error);
        }
        let (mut scan, names) = match &clause.source {
            ast::TableClauseSource::StringLiteral(_)
            | ast::TableClauseSource::PathWithVersion(_)
            | ast::TableClauseSource::Query(_) => unreachable!("an unsupported TABLE clause"),
            ast::TableClauseSource::Tvf(inner) => self.resolve_tvf(inner, scope, None)?,
            ast::TableClauseSource::Path(path) => {
                if let Some(index) = self.find_named_subquery(&path.names) {
                    let range_var = range_variable_name(None, path);
                    let (scan, scope) = self.with_ref_scan(index, range_var, path.span)?;
                    (scan, scope.columns)
                } else if let Some((scan, names)) = self.scan_relation_argument(&path.names) {
                    (scan, names.columns)
                } else {
                    let (scan, names) = self.scan_queried_table(path, None, None)?;
                    (scan, names.columns)
                }
            }
        };
        scan.set_node_source(r::NodeSource::TableClause);
        Ok((scan, names))
    }

    /// Projects a table to the columns that supply those of a declared schema.
    fn fit_relation_to_schema(
        &mut self,
        scan: r::Scan,
        provided: SharedNames,
        matches: &[RelationColumnMatch],
    ) -> (r::Scan, SharedNames) {
        let passes_unchanged = |(slot, (index, cast_to)): (usize, &RelationColumnMatch)| {
            slot == *index && cast_to.is_none()
        };
        if provided.len() == matches.len() && matches.iter().enumerate().all(passes_unchanged) {
            return (scan, provided);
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
                let computed = self.compute_column(&producer, Arc::clone(&name), cast);
                column = computed.column.clone();
                exprs.push(computed);
            }
            names.push(NamedColumn::explicit(name, column));
        }
        let scan = super::project_scan(scan, exprs, columns_of(&names));
        (scan, shared_names(names))
    }
}

fn invalid_tvf_message(name: &str) -> String {
    format!("Invalid table-valued function {name}")
}

/// Names the call in the error for a rule of the function itself.
fn invalid_tvf(tvf: &ast::Tvf, name: &str, kind: AnalysisKind, error: Error) -> Error {
    if error.analysis_kind() != Some(AnalysisKind::Invalid) {
        return error;
    }
    let message = format!("{}\n{}", invalid_tvf_message(name), error.message());
    Error::analysis_of(kind, tvf.span, message)
}

/// The subquery that an argument other than `TABLE ...` must be for a declared table.
fn relation_subquery<'a>(
    value: &'a ast::Expr,
    expected: &TableValuedFunctionArgument,
    sql_name: &str,
    index: usize,
) -> Result<&'a ast::Query> {
    let value = value.unparenthesized();
    let hint = match value {
        ast::Expr::ExpressionSubquery {
            modifier: ast::SubqueryModifier::Scalar,
            query,
            ..
        } => return Ok(query),
        ast::Expr::Path(path) => {
            let table = path.to_sql();
            format!(
                "; if you meant to refer to table {table} then add the TABLE keyword before the \
                 table name (i.e. TABLE {table})"
            )
        }
        _ => String::new(),
    };
    let name = expected.name.as_deref();
    let name = name.map_or_else(String::new, |name| format!(" ('{name}')"));
    Err(invalid!(
        value.span(),
        "Table-valued function {sql_name} argument {}{name} must be a relation (i.e. table \
         subquery){hint}",
        index + 1
    ))
}

/// The position among the declared arguments of the table that a pipe or graph `CALL` passes.
fn pipe_input_slot(
    tvf: &ast::Tvf,
    sql_name: &str,
    declared: &[TableValuedFunctionArgument],
    names: &[Option<ArgumentName<'_>>],
) -> Result<usize> {
    let supported = || signature_text(sql_name, declared, true);
    let Some(table) = declared
        .iter()
        .position(|argument| argument.kind.is_relation())
    else {
        reject!(
            tvf.span,
            "Table-valued function cannot be called with pipe CALL syntax because its signature \
             does not include a table-typed argument; Supported signature: {}",
            supported()
        );
    };
    if declared[..table].iter().any(|argument| argument.optional) {
        reject!(
            tvf.span,
            "Table-valued function cannot be called with pipe CALL syntax because it has an \
             optional argument before its first table-typed argument; Supported signature: {}",
            supported()
        );
    }
    if names.len() < table {
        let has = match names.len() {
            0 => "no arguments".to_string(),
            1 => "only 1 argument".to_string(),
            found => format!("only {found} arguments"),
        };
        reject!(
            tvf.span,
            "Table-valued function call in pipe CALL requires at least {table} positional \
             argument{} because its first table argument is in position {}, but the call has \
             {has}; Supported signature: {}",
            plural(table),
            table + 1,
            supported()
        );
    }
    let positional_prefix = names
        .iter()
        .position(Option::is_some)
        .unwrap_or(names.len());
    if positional_prefix < table {
        let at = names[positional_prefix].expect("`position` found a named argument at this index");
        reject!(
            at.span,
            "Table-valued function call in pipe CALL requires at least {table} positional \
             argument{} before any named arguments because its first table argument is in \
             position {}; Supported signature: {}",
            plural(table),
            table + 1,
            supported()
        );
    }
    Ok(table)
}

/// The index of the provided column that supplies a required one, and the type to cast it to.
type RelationColumnMatch = (usize, Option<Type>);

fn match_relation_schema(
    call: &Call<'_>,
    provided: &SharedNames,
    span: Span,
    required: &[Column],
    index: usize,
) -> Result<Vec<RelationColumnMatch>> {
    let argument = index + 1;
    let mismatch = |message: String| {
        Err(invalid!(
            span,
            "{message} of {}",
            signature_text(call.sql_name, call.declared, false)
        ))
    };
    if required.iter().any(|wanted| {
        wanted.collation != Collation::Unspecified
            || wanted.type_parameters != TypeParameterTree::default()
    }) {
        return Err(Error::unsupported(
            "a table argument to a table-valued function whose declared schema gives a column a \
             collation or type parameters",
        ));
    }
    let mut supplying: Vec<(&str, usize)> = Vec::with_capacity(required.len());
    for (provided_index, column) in provided.iter().enumerate() {
        if !required
            .iter()
            .any(|wanted| wanted.name.eq_ignore_case(&column.name))
        {
            continue;
        }
        if supplying
            .iter()
            .any(|(seen, _)| seen.eq_ignore_case(&column.name))
        {
            return mismatch(format!(
                "Table-valued function does not allow duplicate input columns named \"{}\" for \
                 argument {argument}",
                column.name
            ));
        }
        supplying.push((&column.name, provided_index));
    }
    let mut matches = Vec::with_capacity(required.len());
    for wanted in required {
        let Some(&(_, provided_index)) = supplying
            .iter()
            .find(|(name, _)| name.eq_ignore_case(&wanted.name))
        else {
            return mismatch(format!(
                "Required column \"{}\" not found in table passed as argument {argument}",
                wanted.name
            ));
        };
        let supplied = &provided[provided_index].column.ty;
        let cast_to = if supplied.equals(&wanted.ty) {
            None
        } else if types::coerces_implicitly(supplied, &wanted.ty) {
            Some(wanted.ty.clone())
        } else {
            return mismatch(format!(
                "Invalid type {} for column \"{} {}\" of argument {argument}",
                supplied.short_type_name(),
                wanted.name,
                wanted.ty.short_type_name()
            ));
        };
        matches.push((provided_index, cast_to));
    }
    Ok(matches)
}

/// Why BigQuery refuses a `TABLE` clause wherever it is written, if it does.
pub(super) fn unsupported_table_clause(clause: &ast::TableClause) -> Option<Error> {
    let is_unsupported = clause.partition_by.is_some()
        || clause.order_by.is_some()
        || matches!(clause.source, ast::TableClauseSource::Query(_));
    unsupported_table(Node::TableClause(clause)).or_else(|| {
        is_unsupported.then(|| invalid!(clause.span, "Parenthesized TABLE clause is not supported"))
    })
}
