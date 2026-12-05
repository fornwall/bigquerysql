#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod analysis;
mod analyzer;
mod ascii;
/// Parsed syntax trees with byte spans into the original SQL.
pub mod ast;
mod catalog;
/// Stored column types and their written type parameters, as a catalog keeps them.
pub mod column_schema;
/// Shared SQL value encodings and literal conversion helpers.
pub mod encoding;
mod error;
mod function;
mod labelled_enum;
mod lexer;
mod options;
mod parser;
mod product;
/// Typed, name-resolved trees for inspection or lowering to an execution engine.
pub mod resolved;
mod script;
mod spine;
mod stack;
mod system_variable;
mod types;
mod visit_nodes;

pub use analysis::{
    Analysis, DeprecationKind, DeprecationWarning, ExpressionAnalysis, ExpressionContext,
    UndeclaredParameters,
};
pub use analyzer::alter::alter_table_if_exists_refusal;
pub use analyzer::analyses::Analyses;
pub use analyzer::is_a_report_format_refusal;
pub use analyzer::is_an_unregistered_differential_privacy_function;
pub use analyzer::stored_body_reads::{StoredBodyReads, stored_body_reads};
pub use analyzer::tvf::relation_schema_text;
pub use analyzer::types::type_is_assignable;
pub use catalog::{
    Catalog, CatalogError, CatalogFailure, Column, Connection, Constant, DdlOptionEvaluation,
    GraphEdgeTable, GraphNodeTable, GraphPropertyKind, GraphPropertyValue,
    InstalledGraphElementLabel, InstalledGraphElementTable, InstalledGraphNodeTableReference,
    InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, MaterializedViewPredicate,
    Model, Procedure, PropertyGraph, SimpleCatalog, SimpleConnection, SimpleConstant, SimpleModel,
    SimplePropertyGraph, SimpleTable, SimpleTableValuedFunction, SnapshotReading, StoredBodyRead,
    Table, TableKind, TableSnapshot, TableSnapshotReading, TableValuedFunction,
    TableValuedFunctionArgument, TableValuedFunctionArgumentKind, TableValuedFunctionOutput,
    TableValuedFunctionResult, TableValuedFunctionSignature, VectorSearchEmbedding,
};
pub use error::{AnalysisContext, AnalysisKind, Error, ErrorKind, Position, Result, Span};
pub use function::{
    ArgumentCardinality, BuiltinFunction, CatalogFunctionOptions, Function, FunctionKind,
    ResolvedFunctionBody, TemplatedFunctionBody, UserDefinedArgumentInfo, UserDefinedArgumentType,
    UserDefinedFunction, UserDefinedFunctionNameOptions, UserDefinedFunctionSignature,
    WindowOrdering, WindowSupport,
};
pub use lexer::keyword::{to_always_quoted_identifier_literal, to_identifier_literal};
pub use options::{
    AnalyzeOptions, NamedParameters, QueryParameters, StoredBodies, TemporaryTableHolder, TimeZone,
    TimeZoneOffsets, ZoneOffset,
};
pub use parser::next::{Statements, script_statements, statements};
pub use parser::{parse, parse_expression, parse_script, parse_type};
pub use product::dcl::{
    DCL_OBJECT_TYPE_IS_REQUIRED, DclObjectKind, INVALID_DCL_OBJECT_TYPE, dcl_object_kind,
};
pub use product::ddl_pseudo_column::DdlPseudoColumn;
pub use product::field_name::{
    a_reserved_field_name, published_column_name, published_field_names,
    the_first_reserved_field_name,
};
pub use product::materialized_view_sources::{
    MOST_NESTED_STORED_BODIES, TOO_MANY_NESTED_STORED_BODIES,
};
pub use product::option_setting::{
    OptionList, PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE, ROUNDING_MODES, an_evaluation_error,
    not_a_valid_value, rounding_mode_named,
};
pub use product::resource::{
    DEFAULT_DATASET_LOCATION, KmsKeyNameScope, MAX_RANGE_PARTITIONS, derived_name_index,
    provided_schema_mismatch, range_partition_count, validate_constraint_name,
    validate_kms_key_name, validate_labels,
};
pub use product::routine_language::{
    A_TEMPORARY_FUNCTION_RUNS_JS_OR_PYTHON, A_TEMPORARY_PYTHON_FUNCTION_IS_NOT_SUPPORTED,
};
pub use product::script_evaluation::{ScriptExpressionEvaluation, script_expression_evaluation};
pub use product::statement_type::{DmlKind, StatementCategory, StatementType};
pub use product::table_schema::{
    CLUSTERING_WITHOUT_FIELDS, ConstraintError, ConstraintSurface, ForeignKeyTarget,
    QueryClusteringRefusal, SchemaColumn, a_snapshot_is_immutable, a_value_over_its_maximum_length,
    allocate_derived_names, repeated_clustering_field, too_many_clustering_fields,
    validate_clustering, validate_constraints, validate_foreign_key_target,
    validate_query_clustering,
};
pub use product::temporary_table::{
    SESSION_IS_NOT_ALLOWED_HERE, SessionReading, dotted_pieces, session_reading,
    temporary_table_name, written_path_segments,
};
pub use product::time_travel::{
    TABLE_SNAPSHOT_OF_A_WILDCARD, table_snapshot_failed_to_evaluate,
    table_snapshot_is_not_a_timestamp, table_snapshot_is_null,
};
pub use product::with_recursive::{NESTED_WITH_RECURSIVE, PIPE_WITH_RECURSIVE_IS_NOT_SUPPORTED};
pub use product::{
    AGGREGATE_FUNCTION_ANY_TYPE_ARGUMENT, ANY_TYPE_PROCEDURE_PARAMETER_NEEDS_LOOSE_STRICT_MODE,
    CREATE_APPROX_VIEW_IS_NOT_SUPPORTED, CREATE_TEMP_EXTERNAL_TABLE_IS_NOT_SUPPORTED,
    CREATE_TEMP_PROCEDURE_IS_NOT_SUPPORTED, GENERIC_ENTITY_TYPES, GENERIC_SUB_ENTITY_TYPES,
    INVALID_SELECT_WITH_MODE, MEASURE_TYPE_REWRITER_REFUSALS, ProcedureStatementAnalysis,
    SIMPLE_PATH_MODE_IS_NOT_SUPPORTED, STATEMENT_KINDS_THE_ANALYZER_LACKS,
    TEMP_AGGREGATE_FUNCTION_TEMPLATE_ARGUMENT, TRUNCATE_TABLE_WITH_WHERE_IS_NOT_SUPPORTED,
    analyzes_statement_kind, procedure_statement_analysis, procedure_strict_mode_is_off,
    reservable_keyword_names, reserves_keyword, supports_generic_entity_type,
};
pub use script::{
    RequestShape, SuppliedParameters, declared_variable, declares_a_temporary_function,
    defines_a_procedure, query_behind_temporary_functions, refuse_mixed_using,
    refuse_repeated_assignment_targets, refuse_repeated_into_targets,
    refuse_unsupplied_placeholders, request_shape, statement_kind_refused_by_dynamic_sql,
    validate as validate_script, validate_session_script,
};
pub use stack::REQUIRED_STACK_SIZE;
pub use system_variable::{
    SystemVariable, SystemVariableSupport, assignment_target as assignment_target_system_variable,
    assignment_to_read_only as assignment_to_read_only_system_variable, canonical_location,
    canonical_or_given_location, dataset_id_is_valid, initial_script_location, invalid_dataset_id,
    invalid_location, invalid_query_label_list_unpositioned, invalid_time_zone,
    location_needs_a_string_literal, lookup as system_variable, normalized_query_label_list,
};
pub use types::{
    AnalyzedType, Collation, CollationName, CollationNameTree, DateTimestampPart, EnumType,
    EnumValue, ExtensionLookup, GraphElementKind, GraphElementType, GraphPathType,
    GraphPropertyType, MeasureType, NormalizeMode, ParameterBound, ProtoField,
    ProtoFieldCardinality, ProtoType, StructField, Type, TypeParameterTree, TypeParameters,
    struct_type_name,
};

/// A parsed node paired with the exact SQL source its byte spans refer to.
#[derive(Debug)]
pub struct ParsedIn<'a, T> {
    /// The parsed node, which may be a subtree of the original input.
    pub node: &'a T,
    /// The complete original input; do not substitute a slice around the node.
    pub sql: &'a str,
}

impl<'a, T> ParsedIn<'a, T> {
    /// Pairs a node with its source without checking that its spans match.
    pub fn new(node: &'a T, sql: &'a str) -> Self {
        ParsedIn { node, sql }
    }
}

impl<T> Clone for ParsedIn<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ParsedIn<'_, T> {}

/// Parses and analyzes one statement with default options, without executing it.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze(sql: &str, catalog: &dyn Catalog) -> Result<Analysis> {
    analyze_with(sql, catalog, &AnalyzeOptions::default())
}

/// Parses and analyzes one statement using the supplied catalog and options.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_with(
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    let stmt = parse(sql)?;
    analyze_statement(ParsedIn::new(&stmt, sql), catalog, options)
}

/// Analyzes successive SQL statements with default options, stopping at the first error.
pub fn analyze_statements<'sql, 'catalog>(
    sql: &'sql str,
    catalog: &'catalog dyn Catalog,
) -> Analyses<'sql, 'catalog> {
    analyze_statements_with(sql, catalog, &AnalyzeOptions::default())
}

/// Analyzes successive statements with a shared catalog and a copy of the options.
///
/// Statements are not executed, so this does not install objects declared by earlier statements.
pub fn analyze_statements_with<'sql, 'catalog>(
    sql: &'sql str,
    catalog: &'catalog dyn Catalog,
    options: &AnalyzeOptions,
) -> Analyses<'sql, 'catalog> {
    Analyses::new(sql, catalog, options.clone())
}

/// Resolves an already parsed statement against a catalog and analysis options.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_statement(
    stmt: ParsedIn<'_, ast::Statement>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyzer::analyze(stmt.node, stmt.sql, catalog, options)
}

/// Analyzes a stored view's query as a statement reading the view does: the tables it names and
/// the views among them first, then the query.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_stored_view_body(
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    let stmt = parse(sql)?;
    analyzer::table_prefetch::look_up_tables_before_analysis(&stmt, sql, catalog, options)?;
    analyzer::analyze(&stmt, sql, catalog, options)
}

/// Analyzes a stored property graph's definition as a statement reading the graph does.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_stored_property_graph(
    sql: &str,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    let stmt = parse(sql)?;
    analyzer::analyze(
        &stmt,
        sql,
        catalog,
        &options.clone().reading_a_stored_property_graph(),
    )
}

/// Analyzes a stored routine's statement as a call reads it: what it names first, then the body.
///
/// The calling thread must provide [`REQUIRED_STACK_SIZE`] bytes of stack.
pub fn analyze_stored_routine(
    stmt: ParsedIn<'_, ast::Statement>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyzer::table_prefetch::look_up_what_a_routine_reads(stmt.node, stmt.sql, catalog, options)?;
    analyzer::analyze(stmt.node, stmt.sql, catalog, options)
}

/// Reads statement snapshot times through the catalog before resolving table identifiers.
pub fn analyze_request_snapshot_times(
    stmt: ParsedIn<'_, ast::Statement>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::table_prefetch::read_snapshot_times_before_ids(stmt.node, stmt.sql, catalog, options)
}

/// Performs snapshot-time and encryption-key evaluation needed before request routing.
pub fn evaluate_request_before_routing(
    stmt: ParsedIn<'_, ast::Statement>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyze_request_snapshot_times(stmt, catalog, options)?;
    analyzer::key_before_analysis::evaluate_kms_keys(stmt.node, stmt.sql, catalog, options)?;
    Ok(())
}

/// Reads snapshot times inside an expression before resolving table identifiers.
pub fn analyze_request_expression_snapshot_times(
    expression: ParsedIn<'_, ast::Expr>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::table_prefetch::read_expression_snapshot_times_before_ids(
        expression.node,
        expression.sql,
        catalog,
        options,
    )
}

/// Returns a source-positioned rejection for an unsupported `ALTER VIEW` action, if any.
pub fn alter_view_clause_refusal(statement: ParsedIn<'_, ast::AlterStatement>) -> Option<Error> {
    analyzer::alter::refused_view_action(statement.node)
        .map(|error| error.with_source(statement.sql))
}

/// The catalog table paths [`analyze_request_statement`] looks up before it analyzes `stmt`, as the
/// service does for a query, CREATE TABLE AS SELECT, CREATE VIEW and CREATE MATERIALIZED VIEW;
/// empty for a statement it analyzes without that lookup.
pub fn tables_looked_up_before_analysis(stmt: &ast::Statement) -> Vec<&ast::PathExpression> {
    analyzer::table_prefetch::tables_looked_up_first(stmt)
}

/// Analyzes a parsed statement with request-level evaluation and validation.
pub fn analyze_request_statement(
    stmt: ParsedIn<'_, ast::Statement>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<Analysis> {
    analyzer::analyze_request(stmt.node, stmt.sql, catalog, options)
}

/// Validates procedure options after their checks were deferred during analysis.
pub fn validate_procedure_options(
    statement: ParsedIn<'_, ast::CreateProcedureStatement>,
    resolved: &resolved::CreateProcedureStmt,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
) -> Result<()> {
    analyzer::procedure_options::validate_procedure_options(statement, resolved, catalog, options)
}

/// Resolves a parsed type and its parameters and collation against the catalog.
pub fn analyze_type(ty: ParsedIn<'_, ast::Type>, catalog: &dyn Catalog) -> Result<AnalyzedType> {
    analyzer::types::resolve_standalone_type(ty.node, catalog, ty.sql)
        .map_err(|error| error.with_source(ty.sql))
}

/// Resolves a parsed type using the restrictions for script variable declarations.
pub fn analyze_variable_type(
    ty: ParsedIn<'_, ast::Type>,
    catalog: &dyn Catalog,
) -> Result<AnalyzedType> {
    analyzer::types::resolve_variable_type(ty.node, catalog, ty.sql)
        .map_err(|error| error.with_source(ty.sql))
}

/// Resolves an expression in the selected context, optionally coercing it to an assignment type.
pub fn analyze_expression(
    expr: ParsedIn<'_, ast::Expr>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    context: ExpressionContext,
    assigned_to: Option<&Type>,
) -> Result<ExpressionAnalysis> {
    analyzer::standalone::analyze_expression(
        expr.node,
        expr.sql,
        catalog,
        options,
        context,
        assigned_to,
        |_| false,
    )
}

/// Resolves and optionally coerces a script expression before passing it to `fold`.
///
/// Returning `true` from `fold` marks evaluation as successful and clears deferred
/// execution-time function rejections; the resolved expression is retained.
pub fn analyze_script_expression(
    expr: ParsedIn<'_, ast::Expr>,
    catalog: &dyn Catalog,
    options: &AnalyzeOptions,
    assigned_to: Option<&Type>,
    fold: impl FnOnce(&resolved::Expr) -> bool,
) -> Result<ExpressionAnalysis> {
    analyzer::standalone::analyze_expression(
        expr.node,
        expr.sql,
        catalog,
        options,
        ExpressionContext::Script,
        assigned_to,
        fold,
    )
}
