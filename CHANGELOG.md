# Changelog

The crate is experimental: any release may change its API. This lists what a caller has to change
and what is new. How each answer moved closer to BigQuery's is in the history of the repository.

## 0.7.0 - 2027-01-02

### Changed

- `Table::definition` is the new name of `Table::schema`, as with the functions of a catalog.
- The `digits` of a literal, where the SQL has them, replace its `float_literal_id`.
- `ExpressionEvaluation::Unknown` tells a value that needs no query, but a variable that is not known,
  from a `Deferred` one.
- `MergeWhen::action` holds what a clause of a `MERGE` does with the columns, row or items of that
  action, in place of `action_type` and three lists; `MergeActionType` is gone.
- `CreateProcedureStmt::definition` tells the body of a procedure in SQL from the program of one for
  Spark, in Python, Java or Scala, which is now accepted. It replaces `procedure_body`.
- `CreateViewStmt::body` holds the query, text and columns of a view, and
  `CreateMaterializedViewStmt::source` such a body or the source of a replica, in place of fields of
  `CreateViewBase` and `replica_source`. In the parse tree `CreateViewStatement::source` replaces
  `query` and `replica_source`.
- `ast::NotSupported` is the node of every construct that BigQuery refuses wherever it stands: it
  holds the name that GoogleSQL gives the construct and the nodes that tables are looked up in.
  The nodes of the refused pipe operators, arguments and clauses are gone, as is
  `NotSupportedStatement`.
- In the parse tree `InsertStatement::source` and `ExportDataStatement::query` are not optional, and
  `version` replaces `version_aware` and `at_version`.
- `head` of a `CREATE` statement in the parse tree, a `CreateHead`, holds the `scope`,
  `is_or_replace` and `is_if_not_exists` that were fields of the statement.
- `ast::Expr::Variadic` holds a chain of `AND`, `OR` or `||` with its operator, in place of `And`, `Or`
  and `Concat`, and `ast::Expr::Binary` also a shift, in place of `BitwiseShift`.
- `ast::Expr::Between`, `In`, `Quantified`, `Case`, `Cast`, `Extract` and `IntervalExpr` hold a node
  with their parts, as `FunctionCall` does.
- The measures and definitions of a `MatchRecognizeClause` and the variables of a `WithExpression`
  in the parse tree are `NamedExpr`s, whose alias is always there, and not `SelectColumn`s.
- `PropertyGraph::created_by` makes the graph of a resolved `CREATE PROPERTY GRAPH`, and
  `PropertyGraph::parse` that of its text over the tables of a catalog.
- `service::Request` replaces `service::analyze_request`, `evaluate_before_routing` and
  `check_before_target_dataset`, and `analyze_expression` takes the `fold` of
  `service::script::analyze_expression`, which is gone.
- The lookups of a `Catalog` give an `Option`, and every method of it fails with an `Error`:
  `CatalogError` and `CatalogFailure` are gone. `Error::from_catalog` keeps the error of a caller,
  and `Error::catalog_cause` gives it back.
- `service::script_statement_type` replaces `request_statement_type`, and takes the script that its
  caller has parsed.
- `types::CollationName` is gone: a `collation_name` is the string of the `COLLATE`, if there is one,
  and `Collation::named` tells which collation it stands for.
- `Catalog::resolve_external_query` is gone. `EXTERNAL_QUERY` is unsupported once its arguments are
  checked.

### Added

- `StepAnalyzer::ends_early` is called if the check of a script leaves out steps that a run may come
  to.
- `encoding::literal::start_escaped` quotes a text as errors do that show only the start of it.
- `TypeParameters::widen_to()` tells whether a type with other parameters holds every value.
- `FieldMetadata::default_value_expression` is the SQL of the default value of a column.

### Removed

- `Error::caret_string`: `position` and `span` have what shows the line of an error.

## 0.6.0 - 2026-12-30

### Changed

- `Catalog::find_procedure` returns the parameters of a procedure, which `CallStmt::parameter_list`
  and `CreateProcedureStmt::arguments` hold; `Procedure`, `ProcedureSignature` and
  `CallStmt::procedure_name_path` are gone. `SystemProcedure::parameters()` replaces `signature()`,
  and `service::script::procedure_type_error` takes the parameters.
- In the resolved tree a connection is its name in place of a `Connection`, `PivotScan::for_expr` is
  a `PivotExpr`, and `GraphPathScan::cost_supertype` replaces `path_cost`.
- `ast::Expr::FunctionCall` holds a node `FunctionCall`, which is also the `function` of an
  `AnalyticFunctionCall` and an `EstimatorFunctionCall`.
- `TableValuedFunctionIdentity` names each of BigQuery's own table functions as `Builtin(name)`, but
  for `GapFill`, `RangeSessionize` and `GraphExpand`, which hold what their arguments name.
  `Prefixed` and `BuiltinTableValuedFunctionCall` are gone, and `builtin_name()` takes the place of
  the `name()` of the latter.
- An argument that a call of a table function leaves out is `TvfArgument::Omitted`:
  `TableValuedFunctionArgument` has no `default_value`, and `optional()` takes no argument.
- `Type::debug_string` takes the place of `Type::internal_type_name`.
- `Model` tells with `enable_global_explain` whether `ML.GLOBAL_EXPLAIN` can read it.
- The microseconds in a unit of time are constants of `encoding::temporal` only.
- `AnalysisKind::TableValuedFunctionNotFound` is gone: a missing table function is `NameNotFound`,
  as a missing function is. A bad escape in a literal is a `Parse` error, not one of the lexer.
- `StatementType::name()` returns a `String`, in place of `as_str()`.
- `SimpleTable::dataset` and `SimpleTableValuedFunction::project` give the names that the hooks
  `canonical_table_name`, `canonical_table_function_name` and `numbered_table_name` of `Catalog` gave.
- `Catalog::materialized_view_predicate` is gone: analysis asks `evaluate_constant` for the
  value of a filter that reads no column.
- `UserDefinedFunction` has the shape of `Table`: `definition()` returns a `SimpleFunction`, whose
  fields take the place of the other methods, and whose `group` is `None` for a function in SQL
  only. `specialize_sql_body` takes the `SimpleFunction` that a call resolves to, and
  `ResolvedFunctionBody` owns the body.
- `StatementType` has `GrantOnDataPolicy` and `RevokeOnDataPolicy`.
- `ast::Select` and `ast::CallModifiers` hold rare clauses such as `group_by` and `having` in a `Box`,
  as do `Star` its `modifiers` and the items of a list their `order`.
- The variables of a script are `AnalyzeOptions::variables`, with their types' parameters and their
  values, in place of `Catalog::find_constant`, `Constant` and `SimpleCatalog::with_constant`.
- Analysis checks the body of a procedure in strict mode, unless `Catalog::check_procedure_body`,
  which returns an `Option`, does. `ProcedureBody::steps` replaces `span`.
- `service::script::lone_statement` replaces `query_after_temporary_functions`.
- `Statement::CreateTable` is also `CREATE TABLE AS SELECT`: `CreateTableStmt::source` is what the
  rows come from. The sources of `CLONE`, `COPY` and `CREATE SNAPSHOT TABLE` are a `TableScan`.
- Every resolved statement that stores, inserts or exports a query holds it as a `QueryStmt`, and
  `Statement::query()` returns it. So does the `resolved_body` of a table function, and
  `TableValuedFunction::specialize_sql_body` has no argument for its columns.
- `CreateEntityStmt::body` is a JSON or string value, as is that of the new `AlterAction::SetAs`.
- `ast::DmlTarget` is what a `DeleteStatement` or an `UpdateStatement` changes, with its alias.
- `InsertStmt::query()` replaces the methods of `InsertSource`, whose `Rows` holds a `VALUES` list.
- `ast::SubpipelineStatement` is gone: pipe operators without a query are a statement that BigQuery
  lacks, as `EXPLAIN` is.
- `Statement::Drop` is also `DROP FUNCTION`, whose types are `DropStmt::argument_types`.
- `Privilege::column_list` holds the names of columns, in place of `unit_list`, and
  `AlterIndexStmt::table_scan` is not optional.
- The keys of a `GraphElementTable` and of a `GraphNodeTableReference` are columns, not expressions.

### Added

- `service::analyze_script` analyzes a script as BigQuery's dry run does, and the module
  `service::script` lets a program that runs scripts take part: `StepEvaluator`, `StepAnalyzer`,
  `analyze_steps`, `analyze_procedure_body`, `assign_variables`, `dynamic_statement`,
  `drops_temporary_function` and `remove_temporary_function`.
- `AnalyzeOptions::temporary_functions` and `in_procedure_body`, and
  `service::object_name::reads_session_table`.
- `SimpleTable::full_name()`.
- `BuiltinFunction` has `AddMonths`, `MonthsBetween` and `NextDay`.
- `encoding::literal::c_escaped` writes a text as BigQuery's errors quote it.

### Removed

- `statement_check`, `variable_type_error`, `analyze_variable_type` and
  `unsupported_dynamic_statement` of `service::script`, which the functions above apply.

## 0.5.0 - 2026-12-30

### Changed

- The nodes of the syntax tree are not `Clone`. `ast::Script::parameters` holds a `QueryParameter`
  for each query parameter, and `ast::TransformClause` a `TransformList`.
- Nodes of the syntax tree that differed in a keyword or a label are one type, which holds it:
  `Star`, `ExprClause`, `AliasedExpr`, `GraphEdgeHint`, `GrantOrRevokeStatement`, `JumpStatement`
  and `TableDataSource`. `Limit::count` is a `LimitCount`.
- `Analysis`, the statements and scans of the resolved tree and the objects of a catalog are not
  `PartialEq`. What a `Type` holds, `TypeParameterTree` and the collations are not `Hash`.
- `MeasureType` is not `Clone` or `PartialEq`: the `Arc` that `Type::Measure` holds is its identity.
- `ast::DropStatement` is every `DROP` of a schema object. Of the resolved statements, `Drop` is too,
  with a `SchemaObjectKind`, `DropEntity` drops a generic object, `AlterObject` is every
  `ALTER TABLE`, and `Transaction` is `BEGIN`, `COMMIT` and `ROLLBACK`.
- A resolved statement does not hold the hints ahead of it.
- `UnpivotArg::label` is the label of a group of an `UnpivotScan`, in place of `label_list`.
- `key_collations()` of the grouping and partitioning nodes and `WindowFrameExpr::offset()` are gone.
- `CatalogTablePath::is_argument` tells the argument `TABLE t` of a table function.
- `BuiltinTableValuedFunctionCall` has the `name()` of the function, in place of
  `BuiltinTableValuedFunction`.
- A system variable has one dotted name, `SystemVariable::name()`, in place of `name_path()`.
- `AnalyzeOptions` has public fields in place of methods, and `in_script_or_session` and
  `is_stored_definition` in place of `TemporaryTableHolder` and `StoredBodies`.
- `QueryParameters` holds a `QueryParameter`, a type and a value, for each parameter, or infers all
  of them, which `undeclared_parameters()` then lists.
- `TimeZone` is an enum, and `TimeZoneOffsets` returns seconds, or `None` for an unknown zone.
- `dialect::RESERVED_KEYWORDS` replaces `reservable_keyword_names()` and `reserves_keyword()`.
- `UserDefinedFunction::window` replaces `catalog_function_options`.
- `ResolvedFunctionBody::nodes()` yields the aggregates of a body before its expression.
- `Catalog::find_model` returns a `Model`, from which the columns of the table functions over it
  follow. `TvfArgument::Model` is such an argument, and `TableValuedFunctionIdentity::Prefixed` a
  table function such as `ML.PREDICT` or `AI.FORECAST`.
- `encoding::decimal::numeric_coefficient_from_double` returns `None` in place of an error, and
  `encoding::double::format_g` takes no flags.
- `parse_statements` reads the statements of a script, as `parse_script_statements` did.
- `Catalog::read_table_snapshot` only evaluates the time of `FOR SYSTEM_TIME AS OF`, and
  `find_table_at` checks that the table existed then, in place of `SnapshotChecks`.
- `TableValuedFunctionSignature::result` is the columns, or `None`, in place of
  `TableValuedFunctionResult`.
- `AlterAction::AlterColumn` with its `ColumnChange` replaces the seven actions on a column, and its
  `SetDataType` holds the `Column` of the table and the new `ColumnDefinition`.
- `DropRowAccessPolicyStmt::name` is `None` for `DROP ALL ROW ACCESS POLICIES`.
- `WITH CONNECTION DEFAULT` names `$connection_default` without asking the catalog.
- `GapFillCall` and `RangeSessionizeCall` hold the columns that the calls name, and `GraphExpandCall`
  each join with the edge and the keys that it follows.

### Added

- `LOAD DATA` takes `[OVERWRITE] PARTITIONS`, `WITH PARTITION COLUMNS` and, in a script, `TEMP TABLE`:
  `partitions` and `with_partition_columns` of `resolved::LoadDataStmt`.
- `CREATE FUNCTION` creates remote functions, and functions in Python with a connection:
  `connection` of `resolved::CreateFunctionStmt`.
- `CREATE TABLE` and `ALTER TABLE ADD COLUMN` take a column generated by `AI.EMBED`: `generated` of
  `resolved::ColumnDefinition`, and `table_scan` of `resolved::AlterObjectStmt` for its columns.
- `resolved::Expr::as_builtin_call` gives the function and the arguments of a builtin scalar call.
- `resolved::Expr::is_known_null_for_null` says whether BigQuery's planner knows a call, a cast or a
  field to be NULL for a NULL, which the bytes billed below an outer join show.
- `ExportDataStmt::connection` is the connection with which `EXPORT DATA` writes to a service.
- `Catalog::check_procedure_body`, `check_dataset_of_created` and `unusable_format`, for what BigQuery
  checks amid the analysis of a statement and only a caller knows.
- `AnalyzeOptions::follows_temporary_function` and `UserDefinedFunction::is_temporary`: no view and no
  function that stays may call a temporary function.
- `templated_body` and `specialize_sql_body` of `TableValuedFunction`, for a table function with an
  argument of type `ANY TYPE` or `ANY TABLE`, as `UserDefinedFunction` has them.
- `service::tables_named_by`, `service::index_columns`, `service::script::check_script_step`, and
  `stored_field_name_error` and `value_out_of_precision` of `service::resource`.
- `AI.PARSE_DOCUMENT`, `SECURE_CONTEXT` and `||` of graph paths, as new variants of `BuiltinFunction`.

### Removed

- `deprecation_warnings()`, `UserDefinedFunction::is_volatile`, `CreateViewBase::recursive`,
  `UndropStmt::schema_object_kind` and `dialect::supports_generic_entity_type`: BigQuery has no such
  thing.
- `analyze_statements`, `SimpleTableValuedFunction::unsupported_call_reason`,
  `SimpleCatalog::with_shared_function`, `encoding::unicode_version`,
  `encoding::interval::parse_range_from_string`, `encoding::temporal::seconds_of_day`,
  `service::script::procedure_strict_mode_is_off` and `SignatureArgument::optional`.
- `encoding::geography`, which analysis did not use. `resolved::Value::Geography` holds the bytes in
  which the caller encodes the value.
- `ast::visit::Node::as_table_path`: `catalog_paths()` finds the tables.
- `ast::CallModifiers::is_empty`: a call without modifiers has `None` in place of them.

## 0.4.0 - 2026-12-29

### Changed

- The crate needs Rust 1.101.
- `ast::Identifier::name` and the `alias` of a resolved scan are `Arc<str>`, and the `components` of a
  string or bytes literal are `LiteralComponents`.
- The `CallArgument::expr` of an `OUT` parameter is the caller's variable, not coerced to the type
  of the parameter. Whoever runs the call coerces the value when the procedure ends.
- `SystemProcedure` has more variants, and its `signature` returns `None` for a number of arguments
  that the procedure does not take.
- `prefetched_descendants()` of `ast::visit::Node` is gone; use `descendants()`.
- A query may return a column with a slash in its name, which `service::check_dry_run_names` refuses
  in a dry run.

### Added

- `with_stack_size`, for SQL that nests deeper than 128 levels.
- `Catalog::find_table_at`, for the definition that a table had at the time of `FOR SYSTEM_TIME AS OF`,
  and `Catalog::check_partition_filters`.
- `catalog_table_paths()` of `ast::visit::Node`, and `ast::Statement::unhinted`.
- `service::check_before_target_dataset`, `service::resource::name_with_slash`,
  `variable_type_error` and `procedure_type_error` of `service::script`, and `project_id_error` and
  `job_id_error` of `service::object_name`.
- `CREATE AI INDEX`, `ALTER ASSIGNMENT`, conditions of data policies, `REGEXP_EXTRACT_GROUPS`,
  `IS SOURCE OF`, `IS DESTINATION OF`, four system procedures, and the system variables
  `@@dataset_project_id` and `@@max_staleness_override`.

## 0.3.0 - 2026-12-23

What GoogleSQL has and BigQuery lacks is gone from the API: `PROTO`, `UUID` and the 32-bit and unsigned
types, 28 statements, repeated signatures, and nodes and fields that only GoogleSQL's rewriters read.

### Changed

- The objects of a catalog are structs with public fields. `Table` and `TableValuedFunction` return
  one from their only method, and `Column` and `SimpleTable` have no builders.
- A function has one signature, `resolved::FunctionSignature`. Implement `UserDefinedFunction` in
  place of `SimpleFunction`.
- `Catalog::evaluate_constant` evaluates every constant expression; analysis computes no function
  calls itself.
- `AnalysisKind` names only what a program can act on. Every other broken rule is `Invalid`.
- A list in `ast` is a node with `items`, and `StatementKind` boxes its statements. An enum that both
  trees share is in `ast` alone. The nodes of `ast` are not `PartialEq` or `Hash`.
- `resolved::Spine` replaces `ScanSpine`, `resolved::validate` returns texts, and `Expr::Cast` has the
  `type_parameters` of its type.
- A table function's argument may read a column of an enclosing query block. An engine that expands
  the body gives it column ids of its own by `map_column_ids`.
- `types::EnumType` is one of a few builtin enums, and `types::TypeParameters` holds `i64`.
- Times count microseconds, and `encoding` has only what analysis and an engine share.
- `service` is smaller: `resource` replaces `location`, `session` and `message`, the walks of
  `prefetch` are methods of `ast::visit::Node`, and checks that a program can derive are gone.
- Names have one form: `path` for `written_path`, `is_temp` for `create_scope`, `Unspecified` for
  `Unwritten`, and `parse_*` and `*_to_string` for the `image` functions of `encoding::decimal`.

### Added

- `service::object_name` checks the names of tables, datasets, projects and routines.
- Python functions, custom masking routines, `ALTER SCHEMA ... ADD REPLICA`, identity columns, and
  the options of property graphs.
- The options of `LOAD DATA`, `EXPORT DATA`, external tables and indexes are checked, as are the keys
  of tables.
- `resolved::Expr::literal`, `typed_literal`, `call` and `as_literal`,
  `SimpleCatalog::with_table_alias`, and `encoding::json::check_nesting`.

## 0.2.0 - 2026-12-09

### Changed

- `Error` is a struct: match on its `kind()`. `message()`, `Display` and `caret_string()` have
  BigQuery's words and position.
- `analyze_parsed` and its neighbours take a node and its SQL in place of a `ParsedIn`.
- `SimpleCatalog` adds objects by `with_*` methods.
- `service::stored_body` and `service::prefetch` hold what `Error`, `ast` and `service` had for
  stored bodies and for the tables looked up before analysis.
- `refusal` in a name is `error`, `refuse` is `reject`, `frontend` is `type`, and the property graph
  types of `catalog` lose their prefix `Installed`.

### Added

- `Analysis::output_columns()` and `table_scans()`.
- The `ZSTD` functions and the graph functions `SAME`, `ALL_DIFFERENT` and `PATH`.

## 0.1.0 - 2026-12-08

The first release.
