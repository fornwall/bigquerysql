# Changelog

All notable changes to this crate are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate is
experimental: any release may change its API.

## Unreleased

### Changed

- `ast::Script::parameters` holds a `QueryParameter`, a name and a span, for each query parameter,
  and `ast::TransformClause` a `TransformList`. The nodes of the syntax tree are not `Clone`.
- A `CatalogTablePath` says whether it is the argument `TABLE t` of a table function, in
  `is_argument`. `CreateViewBase::recursive` is gone, as BigQuery refuses every recursive view.
- `Statement::Drop` also drops table functions, materialized views and snapshot tables, and
  `Statement::AlterObject` is every `ALTER TABLE`, one that only sets options too. The statements
  that stood for these are gone.
- `ast::DropStatement` is every `DROP` of a schema object, with the parameters of a function and the
  table of an index. `DropObjectStatement` is gone.
- `resolved::DropStmt::object_kind` is a `SchemaObjectKind` in place of a text. The generic objects,
  such as a reservation, are dropped by `Statement::DropEntity`, and
  `dialect::supports_generic_entity_type` and `schema_object_kind` of `UndropStmt` are gone.
- `Statement::Transaction` with its `TransactionCommand` replaces `Begin`, `Commit` and `Rollback`.
- A resolved statement no longer holds the hints ahead of it. BigQuery refuses or ignores them.
- A system variable has one dotted name, such as `error.message`: `SystemVariable::name()`, which
  replaces `name_path()`, and `name` of `resolved::Expr::SystemVariable`.
- What a `Type` holds, `TypeParameterTree`, `Collation` and `OperationCollation` no longer implement
  `Hash`; a `Type` hashes its kind alone.
- `AnalyzeOptions` has public fields in place of its getters and `with_*` methods, and
  `in_script_or_session` and `is_stored_definition` in place of `TemporaryTableHolder` and
  `StoredBodies`.
- `SimpleCatalog::with_shared_function` is gone; `find_function` returns the shared function.
- `UserDefinedFunction::window` gives the `OVER` clause that calls may have, in place of
  `catalog_function_options` and `CatalogFunctionOptions`. `UserDefinedFunction::is_volatile` is
  gone, as BigQuery treats no routine as volatile.
- `ResolvedFunctionBody::nodes()` yields the aggregates of a function's body before its expression,
  which reads them. It was the other way round.
- `QueryParameters` holds each parameter's type and value as a `QueryParameter`. Parameters are
  declared or inferred, all of them, as in BigQuery, and
  `undeclared_parameters()` lists each inferred `UndeclaredParameter`.
- `TimeZone` is an enum of its two forms, and `TimeZoneOffsets` returns seconds, or `None` for a zone
  that does not exist.
- `Analysis`, the statements and scans of the resolved tree, and the objects of a catalog are not
  `PartialEq`; resolved expressions are, and a subquery equals only itself.

### Removed

- `deprecation_warnings()` and `DeprecationWarning`: BigQuery reports no warnings.
- `QueryParameters::None`, `NamedParameters` and `ZoneOffset`.
- `encoding::decimal::NumericFromDoubleError`; `numeric_coefficient_from_double` returns `None`.
  `encoding::unicode_version`, `encoding::interval::parse_range_from_string` and
  `encoding::temporal::seconds_of_day` are private.

## 0.4.0 - 2026-12-29

### Added

- `Catalog::find_table_at` looks up the definition that a table had at the time of its
  `FOR SYSTEM_TIME AS OF` clause, so that a query, `CLONE` or `COPY` reads the columns of that
  time. By default it is the present one.
- `catalog_table_paths()` of `ast::visit::Node` gives each `CatalogTablePath`, a reference to a
  catalog table, with its `FOR SYSTEM_TIME AS OF` clause.
- `RETURN` and `WITH` of a graph query group by their items without an aggregate if they
  aggregate and have no `GROUP BY`.
- `IS [NOT] SOURCE OF` and `IS [NOT] DESTINATION OF` resolve to `BuiltinFunction::InternalIsSourceNode`
  and `InternalIsDestNode`.
- `REGEXP_EXTRACT_GROUPS` resolves to `BuiltinFunction::RegexpExtractGroups`, whose `STRUCT` has the
  groups of the pattern as its fields.
- The system variables `@@dataset_project_id` and `@@max_staleness_override`. A caller that runs
  scripts completes the names of datasets with the value of the former.
- `CALL` resolves the system procedures `BQ.JOBS.CANCEL`, `BQ.REFRESH_EXTERNAL_METADATA_CACHE`,
  `BQ.CANCEL_INDEX_ALTERATION` and `BQ.SHOW_GRAPH_EXPAND_SCHEMA` to new `SystemProcedure`s.
- `with_stack_size` lets the parser and the analyzer use more stack than `REQUIRED_STACK_SIZE`, and
  accept SQL that nests deeper in proportion: about 1,000 levels on 16 MiB, as BigQuery does, where
  128 is the most without it. `stack_size` returns what is set.
- `service::object_name::project_id_error` gives BigQuery's error for a text that is not the ID of a
  project, and `job_id_error` for one that is not the ID of a job.
- `service::resource::name_with_slash` finds the column or field of a result with a slash in its
  name, which a table cannot have.
- `Catalog::check_partition_filters` lets a catalog refuse a statement that reads a table without the
  filter over its partitions that the table requires, before analysis reports an error that comes
  later in BigQuery, such as those for the names and types of a result.
- `service::script::variable_type_error` gives BigQuery's error for a variable whose type nests more
  than 15 `STRUCT`s, for a variable that a script declares without a type.
  `procedure_type_error` gives that for a stored procedure with too deep a parameter, which comes
  after the errors in its body.
- `service::check_before_target_dataset` checks what BigQuery checks before it finds the dataset of
  the table, view, function or model that a statement creates or changes.
- `ast::Statement::unhinted` is the statement without its leading hint, and `ast::Identifier`
  implements `Borrow<str>`.
- `resolved::IndexType::Ai` and `index_auto_columns` and `connection` of `resolved::CreateIndexStmt`
  for `CREATE AI INDEX`, and `condition` of `resolved::CreateEntityStmt` and
  `resolved::AlterAction::SetCondition` for data policies. `service::StatementType` has the variants
  `CreateAiIndex`, `DropAiIndex` and `AlterAssignment`.

### Changed

- The crate needs Rust 1.101.0.
- `ast::Identifier::name` and the `alias` of the resolved `TableScan` and `TvfScan` are
  `Arc<str>`, which the syntax tree and the resolved tree share.
- `components` of `ast::Expr::StringLiteral` and `BytesLiteral` is `LiteralComponents`, the first
  piece and a list of those after it, in place of one list.
- `CallArgument::expr` of an `OUT` parameter is the caller's variable with its own type, no longer
  coerced to the type of the parameter. Whoever runs the call has to coerce the value of an `OUT`
  or `INOUT` parameter to the type of the variable that gets it when the procedure ends.
- `SystemProcedure::signature` returns `None` for a number of arguments that the procedure does not
  accept.
- `SystemProcedure` has the four procedures named above as new variants, which a `match` on it has to
  handle.
- A column of a result, a table or a view may nest 14 `STRUCT`s, a variable 15, and the type of an
  argument or of the result of a stored routine 15 levels of any kind, as in BigQuery.
- A `STRUCT` made in a grouping key is refused after the query has resolved, so that an error with a
  position comes first.
- The tables in a `QUALIFY` or a `WINDOW` clause are looked up before analysis like the others of the
  statement, which BigQuery used not to do. `catalog_paths()` and `catalog_table_paths()` of
  `ast::visit::Node` return them too, and `prefetched_descendants()`, with its
  `PrefetchedDescendants`, is gone: `descendants()` makes the same walk.
- `CALL` takes the arguments of a stored procedure by name, in any order, as it takes those of a
  system procedure.
- The error of an argument of a `CALL` that does not analyze starts with `Query error: `.
- `|> AS q` hides the dataset `q` in later table paths, and a table path hidden by an alias finds
  no table where the alias is out of scope.
- `CREATE AI INDEX` and `DROP AI INDEX` are supported.
- `ALTER ASSIGNMENT` and the condition of a data policy are supported.
- The options of reservations, reservation groups, capacities, assignments, data policies and
  BI capacity are checked by name, type and number.
- `VECTOR_SEARCH` names the column that is missing or has no type to search as BigQuery now does,
  and refuses an empty name of a column.
- An array constructor analyzes all its elements before it refuses one that is an array.
- The connections in a `CONNECTION (key = value, ...)` argument of a table-valued function are
  looked up.
- `GRAPH_EXPAND` takes a graph with several node tables and no edge that it can follow, if
  `start_node` says where to start.
- `JSON_FLATTEN` folds in the dry run of a script.
- Of several tables that a catalog does not find, the first without a dataset whose name it refuses
  is reported, and only then the first in the order of their paths.
- A query may return a column or a field with a slash in its name. A dry run refuses it, which
  `service::check_dry_run_names` checks.
- A path in a `FROM` clause may start from an alias of the select list or a variable of a
  `WITH(...)` expression, and then names no table. The name of an item of the select list hides the
  tables of a dataset with that name from the later items.
- `SAFE.` no longer lets a call of `AEAD.ENVELOPE_ENCRYPT` or `AEAD.ENVELOPE_DECRYPT_*` through.

### Fixed

- A `MERGE` with both `WHEN NOT MATCHED` and `WHEN NOT MATCHED BY SOURCE` clauses is refused like a
  `FULL JOIN` if its condition has no equality that BigQuery can join on.
- The literals of a table's `FOR SYSTEM_TIME AS OF` clause are in the time zone of
  `Catalog::request_option_time_zone`, as in BigQuery, not in that of the statement.
- `Catalog::read_table_snapshot` gets the path of a table in the body of a templated SQL function
  with the function's project, as `find_table` does.
- The time of a table in a `FOR SYSTEM_TIME AS OF` clause, and an option that BigQuery sets
  before analysis, such as `kms_key_name`, find builtin functions and script variables only: a
  user-defined function, a table function, a table or a system variable in them is not found, as
  in BigQuery. The time of `UNDROP SCHEMA` refuses to call a user-defined function.
- A subquery that reads a variable of a `WITH(...)` expression refers to the column of that variable
  in a select list that calls window functions, not to one that nothing computes.
- `GROUP BY ALL` refuses a struct constructor in one of its keys, as `GROUP BY` does, and both
  refuse one in the SQL functions that a key calls.
- The error for two like names in the list of a graph query quotes the first of them.
- The type of an `OUT` parameter has to coerce to that of the caller's variable, not the other way
  round, and that of an `INOUT` parameter in both directions.
- The second argument of `CONTAINS_SUBSTR`, and `json_scope`, `analyzer` and `analyzer_options` of
  `SEARCH`, have to be constant expressions.
- The time to resolve aggregating subqueries that nest, where each reads a variable of a `WITH(...)`
  expression, a column by which the query around it groups or a column from further outside, no
  longer doubles with each level. It still does if the grouping key is a field, such as `s.a`.
- A label after `BEGIN` may be named `READ`, `TRANSACTION` or `ISOLATION`.
- The `library` option of a temporary SQL function is not read, whatever its value.
- `EXPORT DATA` reports an error in its options before one of a `FULL JOIN` in its query.
- `description` is an unknown option of a temporary function, and unknown options are reported in the
  order in which they are written.
- `partition_expiration_days` and `require_partition_filter` may be expressions that evaluate to
  `NULL` for a table without partitions, not only a literal `NULL`.
- An option that BigQuery sets before analysis, such as `kms_key_name`, does not find `MAX_BY`,
  `MIN_BY`, `AI.AGG`, `TF_IDF` or the analytic functions of `ML`, and suggests the functions that
  BigQuery does for one that is not found.

## 0.3.0 - 2026-12-23

### Changed

- `catalog::Table`, `UserDefinedFunction` and `TableValuedFunction` no longer require
  `Debug`. A handle such as `dyn Table` prints as the name of its object.
- The nodes of `ast` no longer implement `PartialEq`, `Eq` and `Hash`.
- `resolved::ScanSpine` is `resolved::Spine<Scan>`, the type that links the chains of `ast`.
  `WithScan::query` is one too, so `Scan::spine_child` now continues through a `WITH`.
- In `ast`, a node that is only a list is a type of its own with the field
  `items`, such as `StatementList`, `SelectList`, `InList` or `OptionsList`. It
  dereferences to a slice, and `&list` can be iterated. The `*_span` fields that
  stood beside a `Vec` are gone.
- `ast::StatementKind` boxes every statement, and `QueryBody`, `QueryPrimary`,
  `PipeSetInput` and `TvfArgumentValue` box their `TableClause`. `ast::Expr` and
  `ast::TableExpr` no longer implement `Drop`, so a `match` can move their fields
  out.
- `AnalysisKind` names only what a program can act on: an object, name or parameter that
  does not exist, a wrong type, an exceeded limit, and what BigQuery reports other than as an
  invalid query. Every other broken rule is `Invalid`, in place of 15 kinds such as
  `InvalidClause`, `DuplicateName` and `ProductRestriction`.
- An enum that the syntax tree and the resolved tree share, such as `DropMode` or
  `AlterObject`, is in `ast` alone.
- Every line of a syntax tree's `debug_string` has a node, such as `Location` for
  `Join::op_loc`.
- `ast` has the versions that BigQuery parses after a table or the target of DML and refuses,
  `AtVersionClause` and `ForVersionClause::version_type`, and what may stand in the parentheses
  of `TABLE (...)`. `TableClause::where_clause` is gone, and `PipeOperatorKind::Call` has named
  fields.
- `CREATE PROPERTY GRAPH` needs no `NODE TABLES` and takes `WITH CONNECTION`, as in BigQuery:
  `CreatePropertyGraphStatement::node_tables` is optional, and `CreatePropertyGraphStmt` has a
  `connection`.
- `AlterAction::AddStoredColumn` and `DropStoredColumn` of `ast`, for a vector index.
- A resolved node has one field where it always has one value: `ArrayScan::array_expr` and
  `element_column`, and `MatchRecognizeScan::analytic_function_group`. `Expr::Constant` and
  `GraphGetElementProperty` have the type of their constant or property, and
  `Scan::PrivacyAggregate`, with a `mode`, replaces the two privacy scans.
- A user-defined function and a table function have one signature, as in BigQuery:
  `signature()` replaces `signatures()`, `SimpleTableValuedFunction::new` takes
  one, and `TableValuedFunction::resolve` no longer receives the matched one. An
  argument has a type and is required; a SQL function with an `ANY TYPE` argument
  has a `TemplatedFunctionBody`.
- An argument of a table function call may read a column of an enclosing query
  block, as in BigQuery. An engine that expands the function's stored body must give
  the body column ids of its own: `map_column_ids`, now a method of
  `resolved::visit::VisitableMut`, also renumbers a scan.
- `resolved::FunctionSignature` is the signature of a user-defined function both in
  `CreateFunctionStmt` and from `UserDefinedFunction::signature()`, in place of
  `ScalarFunctionSignature` and `UserDefinedFunctionSignature`, and its arguments are
  `FunctionSignatureArgument`, in place of `UserDefinedArgument`. A type in it, or in a
  `ProcedureSignature`, is `None` for `ANY TYPE`. `CreateFunctionStmt::return_type` and
  `TemplatedFunctionBody::signature`, which repeated it, are gone, as is the
  `argument_name_list` of `CreateTableFunctionStmt` and `CreateProcedureStmt`: the
  signature's arguments have the names.
- `Table` and `TableValuedFunction` have one method, which returns what analysis reads
  as a `SimpleTable` or `SimpleTableValuedFunction` with public fields. A handle
  dereferences to it: `table.name`, `table.columns`. Models, connections, procedures,
  property graphs and variables are such structs themselves instead of traits.
- `SimpleTable` has fields in place of its builders. `with_vector_search_embedding` is
  `embedded_columns`, the names of the columns with an embedding, and
  `with_anonymization_user_id_column` and `with_anonymization_user_id_column_path` are the
  `bool` `has_privacy_unit_column`.
- `Column` has public fields in place of accessors and of all builders but
  `with_collation`: `Column { is_writable: false, ..Column::new("x", ty) }`. A column
  that is writable only as `DEFAULT`, which BigQuery does not have, is gone.
- `types::GraphElementType` and its neighbours have public fields in place of accessors.
- `TIME`, `DATETIME`, `TIMESTAMP` and `RANGE` values count microseconds, the only
  precision BigQuery has; the functions and variants for nanoseconds are gone.
- `encoding` holds only what analysis and an engine share. What only an engine needs is
  gone from it: printing a `RANGE` as JSON or `%T`, `parse_decimal`, rounding digits, and
  the modules `text`, `hex` and `rfc4648`. `range::parse` returns the caller's error type.
- Analysis evaluates no function calls itself. `Catalog::evaluate_constant` replaces
  `evaluate_request_option` and `evaluate_ddl_option`, its `ConstantEvaluator` says which
  it was, and it also gets the location of a `CREATE SCHEMA` and the key arguments of
  `KEYS.NEW_WRAPPED_KEYSET` and its like.
- `types::Collation::nested` builds the collation of an `ARRAY` or `STRUCT`, which is
  `Unspecified` when no element or field has one, and `Collation::child` returns a
  reference. `CollationSpec` is an `Arc<str>`, and `TypeParameters::validate` is gone:
  `is_compatible_with` answers whether a type takes them.
- A resolved call has `alias: Option<u8>`, an index into
  `BuiltinFunction::aliases()`, in place of `written_alias`.
- `BuiltinFunction::lookup(&[name])` replaces `lookup_by_name_or_alias(name)` and
  leaves out internal functions such as `$add`.
- `types::TypeParameters` holds lengths and precisions as `i64`:
  `StringLength(ParameterBound::Written(5))` is `StringLength(5)`, and `MAX` has the
  variants `MaxStringLength` and `MaxNumericDigits`. `StoredColumn::type_params` of
  `column_schema` is a `types::TypeParameterTree`.
- `types::EnumType` is one of BigQuery's few builtin enums. `Type::Enum` holds a
  `&'static EnumType`, and its field `values` lists names with their numbers. The mode
  of `NORMALIZE` is one of them in place of `types::NormalizeMode`.
- `encoding::interval::Interval` is always within BigQuery's limits. Build one with
  `Interval::new`, read it with `months()`, `days()` and `nanos()`, and print it
  with `Display`; the functions `render` and `validate` and the `MAX_*` limits are
  gone.
- `AnalysisKind::InvalidValue` replaces `InvalidOptionValue`,
  `InvalidColumnDefault` and `ExternalQueryConnection`, and is also the kind of
  the errors in field names, clustering and keys that BigQuery reports as an
  invalid value.
- `analyze_type` and `service::script::analyze_variable_type` take no catalog.
- `Catalog::read_table_snapshot` returns `Result<(), CatalogError>`, and analysis
  itself rejects a `NULL` snapshot time.
- `StoredBodies::AsRead` also covers `CREATE PROPERTY GRAPH`, where an edge may
  have keys of other types than its nodes' keys. It replaces
  `service::stored_body::analyze_property_graph`.
- `service::rejects_alter_before_names` replaces `alter_table_if_exists_error` and
  `alter_view_action_error`. It only answers whether analysis rejects the statement.
- `service::read_snapshot_times` takes the `ast::visit::Node` of a statement or an
  expression, and replaces `read_expression_snapshot_times`.
- `service::resource` holds what is left of `service::location`, `service::session`
  and `service::message`, except for `TOO_MANY_NESTED_STORED_BODIES`, which is in
  `service::stored_body`.
- The walks of `service::prefetch` are the methods `prefetched_descendants()`,
  `catalog_paths()` and `local_table_paths()` of `ast::visit::Node`. A table parameter
  of a function is a local path in the function's body.
- `service::stored_body::analyze_routine` takes the stored statement as text and
  leaves out its options.
- `service::request_statement_type` replaces `request_shape` and `RequestShape`; the
  type of a script is `StatementType::Script`.
- `service::script::validate` takes the names of the variables that the session
  has declared, and replaces `validate_session`.
- `service::system_variable` checks an assignment with
  `SystemVariable::check_writable()` and `assigned_text()`, which replace
  `SystemVariableSupport` and a function for each kind of value.
- `service::resource::validate_range_partitions` replaces `range_partition_count`
  and `MAX_RANGE_PARTITIONS`.
- `service::resource::foreign_key_types` and `key_columns` check the columns of a
  table's keys and replace `validate_constraints`, `validate_foreign_key_target`,
  `ConstraintError` and `SchemaColumn`. Analysis applies both to `CREATE TABLE` and
  `ALTER TABLE`; the REST API calls them itself.
- `catalog::Table::primary_key` returns a slice, empty for a table without a key.
- `service::resource::too_many_clustering_fields` takes the number of fields.
- `service::resource::validate_default_kms_key_name` replaces `validate_kms_key_name`
  and `KmsKeyNameScope`: analysis checks the key of a table or a materialized view.
- `UndeclaredParameters` takes the representation of a type as a parameter, `Type`
  by default, and converts it with `try_map()`.
- `resolved::Expr::Cast` has the `type_parameters` of its type. BigQuery refuses such a cast
  where a query runs it, and so accepts it in the body of a view or a function, in a column's
  default, in a row access policy and in a script expression.
- `resolved::validate` returns the text of each violation. `Violation` and `ViolationKind`
  are gone.
- `resolved::GraphPathSearchPrefix` is an enum. `GraphPathSearchPrefixType` and `path_count`,
  which BigQuery does not have, are gone.

### Renamed

| Before | After |
| --- | --- |
| `ast::ColumnMatchList`, `PipeDropList` | `IdentifierOrUnpackList` |
| `ast::ReturningClause::columns` | `select_list` |
| `ast::AuxLoadDataStatement::is_temp_table` | `is_temp` |
| `ast::PathExpression::written_path()` | `to_string()` |
| `catalog::written_path_segments` | `path_segments` |
| `BuiltinFunction::bigquery_allows_safe_prefix()` | `supports_safe_prefix()` |
| `resolved` `create_scope`, `written_path`, `referenced_written_path` | `is_temp`, `path`, `referenced_path` |
| `resolved::GrantStmt`, `RevokeStmt` | `GrantOrRevokeStmt` |
| `resolved::ForeignKeyMatchMode`, `ForeignKeyActionOperation` | `ast::ForeignKeyMatch`, `ForeignKeyAction` |
| `resolved::ProcedureArgumentMode` | `ast::ProcedureParameterMode` |
| `resolved::AggregateHavingModifierKind` | `ast::HavingModifierKind` |
| `resolved::GraphLabelLogicalOp`, `GraphEdgeOrientation`, `GraphPathMode` | `ast::GraphLabelOp`, `EdgeOrientation`, `GraphPathModeKind` |
| `resolved::MatchRecognizePatternAnchor`, `MatchRecognizePatternOperationType` | `ast::RowPatternAnchor`, `RowPatternOp` |
| `resolved::GraphExpandJoin` `entered_keys`, `left_keys` | `from_keys`, `to_keys` |
| `resolved::AlterObject::written()` | `sql()` |
| `resolved::SignatureArgument::named_owned()` | `named()` |
| `resolved::OperationCollation::one()`, `with_result()` | `new()` |
| `types` `CollationName::Unwritten`, `TypeParameters::Unwritten`, `is_written()` | `Unspecified`, `is_specified()` |
| `types::CollationName::written()` | `new()` |
| `types::EnumType::descriptor_name()` | `name()` |
| `encoding::decimal::numeric_coefficient_image` | `numeric_coefficient_to_string` |
| `encoding::decimal::bignumeric_coefficient_image` | `bignumeric_coefficient_to_string` |
| `encoding::decimal::image_to_numeric_coefficient` | `parse_numeric_coefficient` |
| `encoding::decimal::image_to_bignumeric_coefficient` | `parse_bignumeric_coefficient` |
| `encoding::decimal::bignumeric_image_to_numeric` | `bignumeric_to_numeric` |
| `encoding::decimal::image_to_int64` | `to_int64` |
| `service::script::query_behind_temporary_functions` | `query_after_temporary_functions` |
| `service::script::procedure_statement_analysis`, `ProcedureStatementAnalysis` | `statement_check`, `StatementCheck` |
| `service::script::statement_kind_rejected_by_dynamic_sql` | `unsupported_dynamic_statement` |
| `service::session::session_reading` | `service::resource::session_path`, an `Option<SessionPath>` |
| `service::message::SESSION_IS_NOT_ALLOWED_HERE` | `service::resource::SESSION_NOT_ALLOWED` |

### Removed

- What GoogleSQL has and BigQuery does not: `Type::Proto` and `Type::Uuid` with the
  types, functions and resolved nodes that served them, the `Int32`, `Uint32`,
  `Uint64` and `Float32` of `Type` and `column_schema::ScalarType`, and
  `Catalog::find_type` and `SimpleCatalog::with_type`. The syntax still parses and
  is an error in analysis, as in BigQuery.
- Arguments of a table function for a model, a connection or a descriptor, which no
  function takes that BigQuery can create. A `TABLE<...>` argument accepts a table with
  other columns too, as in BigQuery: `RelationWithSchema` holds only the columns.
- `TvfScan::signature` and `function_call_signature`, which repeated the function and the
  arguments of the call. `TvfScan::result_schema` and `RelationArgument::schema` have what
  they added.
- The syntax nodes of the 28 statements that BigQuery lacks, such as `ExplainStatement` or
  `CreateSequenceStatement`. `StatementKind::NotSupported` has the name and the span of any of
  them, and the query parameters in a script are in `Script::parameters`.
- What the syntax tree held of other syntax that BigQuery refuses wherever it stands, except for
  the expressions in it: `Expr::BracedConstructor` is every braced constructor, `NewConstructor`
  and `ReplaceFields` have a list of expressions, `GqlOperator::Dml` is `INSERT`, `SET`,
  `REMOVE` and `DELETE` in a graph query, and `GraphInlinedEdgeDefinition` has its labels.
- `StatementKind::name()`; match on the variant.
- `AlterObject::admits`, and `is_compatible_with` of `types::TypeParameterTree` and
  `CollationNameTree`: analysis has rejected what does not fit. `resolved::validate` checks
  only how the nodes of a tree fit together, not the rules a statement can break.
- `ScalarType::is_sql_type` and `ColumnType::unwritable_scalar`: every type can be
  written in SQL now.
- `AnalyzeOptions::with_deferred_procedure_options` and `service::validate_procedure_options`:
  the options of a procedure are checked where it is created. `CreateProcedureStmt` has no
  `language`, `code` or `external_security`: only a SQL procedure is accepted.
- The parts of the resolved tree that the analyzer never filled or that had one
  possible value, such as `InsertMode`, `AssertRowsModified`, and the enforcement
  and actions of a key. Also those that only GoogleSQL's rewriters read:
  `is_ordered`, `has_using`, `column_propagation_mode`, `field_expr_is_positional`
  and `preserve_in_literal_remover`. `PivotScan::pivot_value_list` holds expressions.
- `UserDefinedFunction::sql_parameter_name`. The arguments in the signature of a SQL
  function have the names its body uses.
- `FunctionNameInErrors` and `TableValuedFunction::uses_upper_case_sql_name`, which
  gave functions the spelling of GoogleSQL's test catalog. `UserDefinedFunction::group()`
  is the `js` of `js:dataset.f`, in place of `name_in_errors()`.
- `BuiltinFunction::allows_distinct` and `orders_by_match_row_number`: analysis has
  rejected the `DISTINCT` and `ORDER BY` that a function does not take.
- `column_access_list` of the DML statements, and `ObjectAccess`: the statement tells
  which columns of its target it reads and writes.
- `SignatureArgument::has_concrete_type` and `supplies_no_argument`; compare `ty` and
  `occurrences`.
- `catalog::SimpleFunction`; implement `UserDefinedFunction` instead.
- `as_any()` of the catalog object traits; call `downcast_ref()` on the object.
- `catalog::Table::graph_key`; `primary_key` must give the table's real key.
- `Column::with_type_parameters`; call `with_type_parameter_tree`.
- `PropertyGraph::find_node_table` and `find_edge_table`; search `node_tables()` and
  `edge_tables()`.
- `collect()` into a `SimpleCatalog`; call `extend` on one.
- `Analyses`; `analyze_statements` returns an unnamed iterator.
- `Statements::resume_offset()` and `at_end_of_input()`,
  `ast::visit::Descendants::depth()`, `Node::as_expr_raw`, `as_identifier` and
  `as_path`, and `kind_name()` of the syntax tree's enums; match on the variant.
- `BuiltinFunction::bare_name` and `name_group`; split `name()` at its last `.`.
- `ErrorExt` and `DeprecationWarningExt` of `dialect`, which gave messages the form of
  GoogleSQL's tools.
- `resolved::GraphExpandJoin::direction()` and `GraphEdgeDirection`; `node_table` is the one
  that the edge leads to.
- `is_report_format_error`, `is_unregistered_differential_privacy_function`,
  `analyzes_statement_kind` and `UNANALYZED_STATEMENT_KINDS` of `dialect`,
  `encoding::range::UNBOUNDED`,
  `encoding::temporal::nanos_of_day` and `TIMESTAMP_PICOS`.
- `service::resource::ConstraintOrigin` and `ForeignKeyTarget`.
- `service::prefetch::dml_table_paths`; chain `dml_target_path()` and
  `catalog_paths()`.
- `service::stored_body::analyze_view`; `service::analyze_request` does the same for
  the view's query.
- `service::prefetch::tables_looked_up_before_analysis`, and `named_objects` and
  `NamedObjects` of `service::stored_body`.
- `TvfScan::history_bounds` with `HistoryBounds`, `HistoryInput` and
  `HistoryBoundsEvaluation`: the scan has the function and its arguments, and
  `node_source` tells a table read in a `TABLE` clause from another.
- `resolved::visit::Node::for_each_column`: analysis numbers columns from 1, so an
  engine can take ids of its own from 2³² up.
- What only a program that runs scripts needs: `service::defines_procedure` and, in
  `service::script`, `declared_variable`, the `reject_*` functions for the variables
  and parameters of a statement, and `SuppliedParameters`.
- Rules and texts for the settings of tables that only the REST API or an engine
  applies: `validate_clustering`, `validate_query_clustering`, `QueryClusteringError`,
  `DdlPseudoColumn`, `DclObjectKind` and `dcl_object_kind` of `service::resource`,
  where `clusters_by` tells the types a table can cluster by;
  `canonical_or_given_location`, `initial_script_location` and
  `DEFAULT_DATASET_LOCATION` of `service::location`; and `snapshot_is_immutable`,
  `provided_schema_mismatch`, `CLUSTERING_WITHOUT_FIELDS`,
  `TABLE_SNAPSHOT_OF_WILDCARD`, `PARTITION_EXPIRATION_DAYS_MUST_BE_POSITIVE`,
  `invalid_option_value`, `option_evaluation_failed` and `options_for_field` of
  `service::message`.

### Added

- `resolved::Expr::literal`, `typed_literal` and `call` build a constant and a plain
  function call.
- Analysis refuses the names of tables, datasets, projects and routines that BigQuery
  refuses, and `service::object_name` checks a name from another place. It also answers a
  `CREATE TEMP FUNCTION` that is a request of its own, and gives the errors of such a
  `CREATE PROCEDURE` the prefix `Query error: ` or `Invalid value: `.
- `AlterAction::AddReplica` and `DropReplica`, for `ALTER SCHEMA`.
- `CREATE FUNCTION ... LANGUAGE python` and custom masking routines, those with the option
  `data_governance_type`, resolve.
- `SimpleTable::partitioning`, in place of `is_partitioned`, says how a table is partitioned,
  which the partitions of an incremental materialized view over it have to match.
- `GENERATED ... AS IDENTITY` in `CREATE TABLE` and `ALTER COLUMN ... SET GENERATED`:
  `resolved::ColumnDefinition::identity` holds an `IdentityColumn`, and
  `AlterAction` has the variant `AlterColumnSetGenerated`.
- `catalog::SimpleCatalog::with_table_alias` gives a table a second path.
- `encoding::json::check_nesting` checks the depth of a `JSON` value, and
  `encoding::unicode_version` tells which characters BigQuery does not know yet.
- `column_schema::StoredColumn::to_column()`.
- `resolved::IndexItem::option_list` and `resolved::CreateIndexStmt::partition_by_list`.
- `OPTIONS` of `CREATE PROPERTY GRAPH`, in `option_list` of
  `resolved::CreatePropertyGraphStmt` and `resolved::GraphElementLabel`, and the
  argument `max_distance` of `VECTOR_SEARCH`.
- `resolved::Expr::as_literal()`, `resolved::Statement::node_name()`,
  `Type::is_simple_type()`, `ast::PathExpression::name_strs()`,
  `resolved::ColumnDefinition::type_parameter_tree()`, and `validate()` and
  `to_sql()` of `types::TypeParameters`.

### Fixed

- A foreign key to a table without a primary key, or to a column of another
  type, is an error, as in BigQuery. So are a primary key of more than 16 columns
  or with a column of a type that keys do not take, a collated key column, and a
  second primary key (`AnalysisKind::AlreadyExists`).
- `LOAD DATA` rejects the `FROM FILES` options that BigQuery does: a value an
  option does not have, options that exclude each other or that the file format
  does not take, and a missing `format`.
- `EXPORT DATA` rejects a `uri`, a `format` and a `compression` that BigQuery does
  not take, and an option that the format does not have.
- `CREATE TEMP TABLE FUNCTION` is refused, as BigQuery does before it reads anything
  else in the statement. `CreateTableFunctionStmt::is_temp` is gone.
- `CREATE EXTERNAL TABLE` checks its options by the same rules as `LOAD DATA`, with
  BigQuery's differences. Both reject declared columns together with
  `column_name_character_map` or `source_column_match = 'NAME'`.
- `CREATE SEARCH INDEX` and `CREATE VECTOR INDEX` check their options and the types
  of their columns, and `CREATE EXTERNAL TABLE` the names and defaults of its
  columns.
- `CREATE SEARCH INDEX` and `CREATE VECTOR INDEX` answer as BigQuery to the options of a
  column, `ALL COLUMNS WITH COLUMN OPTIONS`, `PARTITION BY`, `WITH CONNECTION` and `UNNEST`.
- A generated embedding column (`asynchronous = FALSE`) gets BigQuery's error, for
  no expression that generates one is supported yet.
- `ALTER TABLE` rejects a partition option for a table without partitions, and
  `ALTER VIEW` and `ALTER SCHEMA` take `+=` and `-=` for `tags`.
- More SQL that BigQuery rejects is rejected with BigQuery's error, at its
  position and in its order, among others:
  - an alias on a function's argument, and `SAFE.` or a modifier on a call to a
    user-defined scalar function;
  - a call to a table function in an expression, also to one of the `ML` and `AI`
    functions, and `PERCENTILE_CONT` or `PERCENTILE_DISC` without `OVER`;
  - `HIDDEN` columns, and a column attribute given twice;
  - too many grouping sets, and too many columns in them;
  - `TABLESAMPLE` of a table that the query reads again;
  - the options of `SELECT WITH AGGREGATION_THRESHOLD` and
    `SELECT WITH DIFFERENTIAL_PRIVACY`;
  - `ANY STRING` as the type of a parameter, a table parameter of a procedure,
    a table function without a body, and one that declares a table with an
    unnamed or a repeated column;
  - `EXPORT DATA` of a value table, and a table read by a subquery in a join
    condition.
- A subquery reads every alias of the enclosing `SELECT` in `HAVING`, `QUALIFY` and
  `ORDER BY`, also a computed one of a grouped query and one with the name of a
  table alias or a column. The variables of a `WITH` expression hide only what has
  their name and may be read by an aggregate function in a subquery, and two of
  them may share a name.
- The errors in a call of `APPENDS`, `CHANGES`, `GAP_FILL`, `VECTOR_SEARCH` or
  `EXTERNAL_OBJECT_TRANSFORM` that BigQuery finds when it plans a query, such as a start
  after the end, are errors in every statement that runs the call, and in no
  statement that only stores it: the definition of a view or a function.
- `TABLE x` in a table function's body names its parameter `x`.
  `RelationArgumentScan::node_source` marks the clause.
- A generated column gives BigQuery's error, such as the unknown name in its
  expression or `Unsupported generated column expression.`, where analysis
  answered `Unsupported`.
- The tables that a statement names are found before the statement is analyzed, in the order of their
  paths, as BigQuery does. `service::analyze_request` did so for queries, views and `CREATE TABLE AS
  SELECT`; it now does so for the other statements too, with the tables of foreign keys, options and
  default values, those of `LIKE`, `CLONE` and `COPY`, the target of a DML statement, and that of an
  `ALTER TABLE` that needs its columns or keys. `service::check_before_target_dataset` gives the
  errors that come before the one for a missing dataset of the changed object.
- `CREATE INDEX` with a clause that it does not support, `TRUNCATE TABLE ... WHERE` and `LOAD DATA`
  into a table for Apache Iceberg are refused before a name in them.
- The arguments `json_scope`, `analyzer` and `analyzer_options` of `SEARCH` must be constant.
- `ML.BAG_OF_WORDS`, `ML.LABEL_ENCODER`, `ML.MULTI_HOT_ENCODER` and `ML.ONE_HOT_ENCODER` name the
  range of a bad vocabulary size or threshold, before they check the other arguments.
- The errors for `FOR SYSTEM_TIME AS OF` on a joined array and for a column of an outer query in
  `UNPIVOT` have BigQuery's present words.

## 0.2.0 - 2026-12-09

This release reshapes the public API. Every changed item is listed below with
its replacement.

### Added

- `ZSTD_COMPRESS`, `ZSTD_DECOMPRESS_TO_BYTES` and `ZSTD_DECOMPRESS_TO_STRING`
  resolve, with new `resolved::BuiltinFunction` variants.
- The graph functions `SAME`, `ALL_DIFFERENT` and `PATH` resolve.
- `Analysis::output_columns()` returns the result columns of a query, and
  `Analysis::table_scans()` the table scans of any statement, so the common
  questions need neither a match on the statement nor a tree walk.
- `DeprecationWarning` implements `Display`, rendering its message and
  position as a positioned `Error` does: `message at [line:column]`.
- `catalog::SimpleFunction` is a user-defined function known by its name, kind
  and signatures, such as a JavaScript UDF, for `SimpleCatalog::with_function`
  without implementing `UserDefinedFunction`.
- `catalog::UserDefinedArgument::new(name, ty)` builds a required argument
  of a concrete type, as `CREATE FUNCTION` declares one.
- `TableValuedFunction::uses_upper_case_sql_name` and
  `unsupported_call_reason` have defaults, `false` and `None`, so an
  implementation leaves them out.
- `types::EnumType` and `types::ProtoType` expose `descriptor_name()`, and
  `EnumType::find_number()`, `ProtoType::find_field()`,
  `ProtoField::extension_name_path()` and `MeasureType::result_type()` are
  public.
- `service::message::OptionList` has an `ExternalTable` variant.

### Changed

- `ParsedIn` is removed. Functions that analyze or check an already parsed
  node now take the node and the SQL it was parsed from as two arguments:
  replace `f(ParsedIn::new(node, sql), ...)` with `f(node, sql, ...)`. This
  applies to `analyze_parsed`, `analyze_expression`, `analyze_type` and the
  `service` functions that took a `ParsedIn`.
- `analyze_expression` no longer takes an `ExpressionContext`, which is
  removed: it analyzes an expression on its own, as
  `ExpressionContext::Standalone` did. For an expression a script statement
  evaluates, which `ExpressionContext::Script` selected, call
  `service::script::analyze_expression(expression, sql, catalog, options,
  assigned_to, |_| false)`.
- `SimpleCatalog` adds every kind of object through a `with_*` builder method.
  `add_table` and `add_function` are removed: use `with_table` and
  `with_function`, or `extend` a catalog with tables in a loop.
  `add_function_handle` becomes `with_shared_function`.
- `Error` is a struct instead of an enum. Read it through `kind()`,
  `message()`, `span()`, `position()`, `object_path()` and `catalog_cause()`;
  build one with `Error::analysis(kind, message)`, `Error::unsupported(feature)`
  or `Error::from(catalog_failure)`, and adjust it with `with_location` and
  `with_object_path`. Replace a match on `Error::Lex { .. }`,
  `Error::Parse { .. }`, `Error::Analysis { kind, .. }` or
  `Error::Unsupported { .. }` with a match on `error.kind()`, which returns
  `ErrorKind::Lex`, `ErrorKind::Parse`, `ErrorKind::Analysis(kind)` or
  `ErrorKind::Unsupported`.
- `Error::analysis_kind()` and `Error::is_unsupported()` are removed: compare
  `kind()` with `ErrorKind::Analysis(kind)` or `ErrorKind::Unsupported`.
- `Display` for `Error` renders the error as BigQuery reports it, which
  `bigquery_string()` did before; `bigquery_string()` is removed. Use
  `to_string()`.
- `Error::message()` of a syntax error starts with `Syntax error: ` where
  BigQuery's message does, so it is BigQuery's message without the position.
  `sentence()` is removed: it is `message()`, prefixed with `unsupported: ` for
  an `ErrorKind::Unsupported` error.
- The byte renderings `message_bytes()`, `upstream_bytes()`, `bigquery_bytes()`
  and `caret_bytes()` are removed. A message that quotes a bytes literal cut
  inside a UTF-8 sequence has always rendered the cut with U+FFFD in the string
  renderings, which remain.
- `Error::upstream_string()`, GoogleSQL's `ERROR: message [at line:column]`
  rendering, moves to the `dialect::ErrorExt` extension trait: add
  `use bigquerysql::dialect::ErrorExt as _;` where it is called.
- `Error::caret_string()` and `DeprecationWarning::caret_string()` write the
  position as BigQuery does, `message at [line:column]`, instead of
  GoogleSQL's `message [at line:column]`, so the first line of an error's caret
  rendering is its `Display` rendering. GoogleSQL's form of a warning is
  `dialect::DeprecationWarningExt::upstream_caret_string()`.
- `unresolved_table_path()`, `constraint_table_path()`,
  `unresolved_property_graph_path()` and `schema_mismatch_table_path()` are
  replaced by `object_path()`; check `kind()` for the kind of object.
- `AnalysisContext` is removed; its fields are reached through `object_path()`
  and `catalog_cause()`, and `Error::from_catalog_failure(None, failure)` is
  `Error::from(failure)`.
- The methods `Error` had for reading stored bodies are functions in the new
  `service::stored_body` module: `failing_to_parse_view` is `view_error`,
  `failing_to_parse_function` is `function_error`,
  `failing_to_parse_table_function` is `table_function_error`,
  `too_many_nested_stored_bodies` is `too_deeply_nested`,
  `names_its_stored_body` is `names_the_body`, `answers_unpositioned_in_script`
  is `unpositioned_in_script` and `read_by_script_statement_at` is
  `positioned_in_script`. `repositioned(f)` is
  `with_location(error.span(), error.position().map(f))`.
- `service::stored_body` also holds what `service` had for stored bodies:
  `analyze_stored_view_body`, `analyze_stored_property_graph` and
  `analyze_stored_routine` are `analyze_view`, `analyze_property_graph` and
  `analyze_routine`; `StoredBodyReads` and `stored_body_reads` are
  `NamedObjects` and `named_objects`; `MOST_NESTED_STORED_BODIES` is
  `MAX_NESTING_DEPTH`.
- The walk and table paths BigQuery looks up before analysis move from `ast`
  to the new `service::prefetch` module: `node.prefetched_descendants()` is
  `prefetch::descendants(node)`, `node.local_table_paths()` is
  `prefetch::local_table_paths(node)`, `statement.dml_table_paths()` is
  `prefetch::dml_table_paths(statement)`, `expr.catalog_table_paths()` is
  `prefetch::catalog_table_paths(Node::Expr(expr))`, and
  `ast::PrefetchedDescendants` is `prefetch::PrefetchedDescendants`.
  `service::tables_looked_up_before_analysis` is
  `prefetch::tables_looked_up_before_analysis`.
- `service::alter_table_if_exists_refusal(statement)` is
  `service::alter_table_if_exists_error(statement, sql)`, and
  `service::alter_view_clause_refusal(ParsedIn::new(alter, sql))` is
  `service::alter_view_action_error(statement, sql)`, which takes the whole
  statement. Both return the error positioned in `sql`.
- In `service::resource`, `reserved_field_name_refusal` and
  `reserved_column_name_refusal` are `reserved_field_name_error` and
  `reserved_column_name_error`, and `QueryClusteringRefusal` is
  `QueryClusteringError`. `dialect::is_report_format_refusal` is
  `dialect::is_report_format_error`.
- In `service::script`, `refuse_mixed_using`, `refuse_repeated_into_targets`,
  `refuse_repeated_assignment_targets` and `refuse_unsupplied_placeholders`
  are `reject_mixed_using`, `reject_repeated_into_targets`,
  `reject_repeated_assignment_targets` and `reject_unsupplied_placeholders`,
  and `statement_kind_refused_by_dynamic_sql` is
  `statement_kind_rejected_by_dynamic_sql`.
- `encoding::range::ParseFailure::Refused` is `ParseFailure::Invalid`.
- In `column_schema`, `ScalarType::to_frontend` and `ColumnType::to_frontend`
  are `to_type`, `ColumnType::from_frontend` is `from_type`, and
  `StoredTypeParameters::to_frontend` is `to_type_parameter_tree`.
- The catalog's property graph types lose their `Installed` prefix:
  `catalog::InstalledGraphElementLabel`, `InstalledGraphElementTable`,
  `InstalledGraphNodeTableReference`, `InstalledGraphPropertyDeclaration` and
  `InstalledGraphPropertyDefinition` are `catalog::GraphElementLabel`,
  `GraphElementTable`, `GraphNodeTableReference`, `GraphPropertyDeclaration`
  and `GraphPropertyDefinition`, alongside `GraphNodeTable` and
  `GraphEdgeTable`. The `resolved` module's nodes of the same names, which a
  `CREATE PROPERTY GRAPH` statement resolves to, are unchanged.
- `UserDefinedFunction::name_options` is `name_in_errors`, and the
  `UserDefinedFunctionNameOptions` it returns is `FunctionNameInErrors`, whose
  fields `uses_upper_case_sql_name` and `sql_name_includes_group` are
  `upper_case` and `group_in_every_error`.
- `Statements::next_statement()` and `Analyses::next_analysis()` are removed:
  both types are iterators, so call `next()`, which returns the same outcome
  as an `Option<Result<_>>`.
- `StoredBodies` and `TemporaryTableHolder`, which `AnalyzeOptions`'
  `with_stored_bodies` and `with_temporary_table_holder` take, move to the
  crate root from `service` and `service::session`: use
  `bigquerysql::StoredBodies` and `bigquerysql::TemporaryTableHolder`.
- `catalog::dotted_pieces` is removed. It split each name at its dots, which
  `names.flat_map(|name| name.split('.'))` does;
  `catalog::written_path_segments` remains.
- `catalog::UserDefinedArgumentInfo` is `catalog::UserDefinedArgument`.
- `catalog::GraphPropertyValue::ExpressionOverInputColumnOffsets` is
  `GraphPropertyValue::Expression`, as `GraphPropertyDefinition::from_expression`
  builds it.
- `TemporaryTableHolder::NoneForALoneStatement` is `TemporaryTableHolder::None`.
- `service::resource::ConstraintSurface` is `ConstraintOrigin`; its variants
  `Ddl` and `TablesInsert` are unchanged.
- `resolved::BuiltinFunction::refuses_distinct_by_name` is replaced by
  `allows_distinct`, which answers whether a call may write `DISTINCT` at all:
  `false` for every function that is not an aggregate and for aggregates such
  as `GROUPING`, not only for `CORR`, `COVAR_POP` and `COVAR_SAMP`. Replace
  `f.refuses_distinct_by_name()` with `!f.allows_distinct()` where `f` is one
  of the aggregates that take `DISTINCT` or one of those three.
- A `SELECT` list with window functions and no aggregation is resolved twice,
  as GoogleSQL resolves it, so the column ids in its resolved tree are
  GoogleSQL's.
- The messages of `ErrorKind::Unsupported` errors name the unsupported SQL
  rather than GoogleSQL's internals.

### Fixed

- More SQL that BigQuery rejects is rejected with BigQuery's error, among
  others:
  - `OVER` on a differential privacy aggregate, and an aggregate over a
    `SELECT` alias that computes a window function;
  - a temporary model's name, and a `NULL` or quoted
    `group_selection_strategy`;
  - `rounding_mode` on a field that is neither `NUMERIC` nor `BIGNUMERIC`;
  - a determinism specifier on a stored SQL function, and `IMMUTABLE`,
    `STABLE` or `VOLATILE` on a stored JavaScript function;
  - `MAP` and `FUNCTION` types in columns and routine signatures, which were
    reported as `ErrorKind::Unsupported`.
- `CREATE EXTERNAL TABLE` follows BigQuery's rules: it requires `uris`, and
  `format` unless `object_metadata` is set; it checks format names and
  collations, and which columns and column options an external table may have.
- `JOIN` reports a duplicate table alias ahead of a missing join condition, as
  BigQuery does.
- A `WITH(...)` expression in parentheses parses wherever an expression may
  stand, as in `1 + (WITH(x AS 1, x + 1))`.
- A key written twice in one grouping set is grouped once.

## 0.1.0 - 2026-12-08

The first release.
