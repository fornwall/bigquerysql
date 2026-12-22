# Changelog

All notable changes to this crate are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate is
experimental: any release may change its API.

## Unreleased

### Added

- `catalog::SimpleCatalog::with_table_alias` gives a table a second path.
- `resolved::Statement::node_name()` returns GoogleSQL's name of the statement,
  and `Type::is_simple_type()` whether GoogleSQL calls the type simple.
- `ast::InsertColumnItem` has the field `using` for `USING` in an `INSERT` column
  list, which BigQuery rejects.
- `ast::PathExpression::name_strs()` returns the names of a path.
- `resolved::ColumnDefinition::type_parameter_tree()` returns the type parameters
  of a declared column and of the types nested in it.
- `types::TypeParameters` has `validate()`, which says why parameters do not fit
  a type, and `to_sql()`; `types::TypeParameterTree` has `child()` and
  `is_unparameterized()`.
- `GENERATED ... AS IDENTITY` in `CREATE TABLE` and `ALTER COLUMN ... SET GENERATED`:
  `resolved::ColumnDefinition::identity` holds an `IdentityColumn`, and
  `AlterAction` has the variant `AlterColumnSetGenerated`.
- A foreign key to a table without a primary key, or to a column of another
  type, is an error, as in BigQuery.
- `LOAD DATA` rejects the `FROM FILES` options that BigQuery does: a value an
  option does not have, options that exclude each other or that the file format
  does not take, and a missing `format`.

### Changed

- `analyze_type` and `service::script::analyze_variable_type` take no catalog.
- `Scan::is_ordered()` is true only while something reads the scan's order, as
  in GoogleSQL 2026.12.3. In `SELECT * FROM (SELECT x FROM t ORDER BY x LIMIT 1)`
  the sort is still ordered, since the limit reads it, but the limit is not.
- In `encoding::decimal`, `numeric_coefficient_image` and
  `bignumeric_coefficient_image` are now `numeric_coefficient_to_string` and
  `bignumeric_coefficient_to_string`; `image_to_numeric_coefficient` and
  `image_to_bignumeric_coefficient` are `parse_numeric_coefficient` and
  `parse_bignumeric_coefficient`; `bignumeric_image_to_numeric` is
  `bignumeric_to_numeric`; and `image_to_int64` is `to_int64`.
- In `types`, `CollationName::Unwritten` and `TypeParameters::Unwritten` are now
  `Unspecified`, their `is_written()` is `is_specified()`, and
  `CollationName::written()` is `CollationName::new()`.
- `BuiltinFunction::lookup` leaves out internal functions such as `$add`, and
  replaces `lookup_by_name_or_alias(name)` as `lookup(&[name])`.
- In `BuiltinFunction`, `bigquery_allows_safe_prefix()` is now
  `supports_safe_prefix()` and `allows_distinct()` is `supports_distinct()`.
- A resolved call has the field `alias: Option<u8>` in place of `written_alias`:
  an index into the new `BuiltinFunction::aliases()`, or `None` for a call that
  uses the function's own name. `resolved::WrittenAlias` is removed.
- The time to analyze `ORDER BY` grows with the number of its expressions, no
  longer with its square: 3200 expressions take about 5% of the instructions
  they took.
- In `ast`, a node that is only a list has the field `items` in place of a name
  of its own, such as `StatementList::statements` or `OptionsList::entries`. It
  dereferences to a slice, and `&list` can be iterated.
- Lists that were a `Vec` beside a span are such nodes too, and their `*_span`
  fields are gone: `Select::select_list` is a `SelectList`, `PredicateRhs::List`
  holds an `InList`, `SetOperation::metadata` is a `SetOperationMetadataList`,
  and `PivotClause`, `UnpivotClause` and `GqlLet` hold their own list nodes.
- Every line of `debug_string` now has a node: `Location` for fields such as
  `Join::op_loc`, `Star`, `DotStar` and their `WithModifiers` forms,
  `AnySomeAllOp`, `SetOperationType`, `SetOperationAllOrDistinct`,
  `GraphLhsHint`, `GraphRhsHint` and `IndexItem`. `IdentityColumnBound` is now
  one type per bound, from `IdentityColumnStartWith` to `IdentityColumnMaxValue`.
- `ast::ColumnMatchList` and `PipeDropList` are now `IdentifierOrUnpackList`,
  `ReturningClause::columns` is `select_list`, `AuxLoadDataStatement`'s
  `is_temp_table` is `is_temp`, and the `shape` of `GraphTableBody::Match` is
  `columns`.
- `ast::StatementKind` boxes every statement, and `QueryBody`, `QueryPrimary`,
  `PipeSetInput` and `TvfArgumentValue` box their `TableClause`.
- `ast::Expr` and `ast::TableExpr` no longer implement `Drop`, so a `match` can
  move their fields out.
- An enum that the parse tree and the resolved tree both use is in `ast` alone:
  `DropMode`, `SqlSecurity`, `DeterminismLevel`, `LoadInsertionMode`,
  `MergeMatchType`, `SampleUnit`, `FrameUnit`, `BoundaryType`, `AssignmentOp`,
  and the types that replace these of `resolved`: `ForeignKeyMatchMode`
  (`ast::ForeignKeyMatch`), `ForeignKeyActionOperation` (`ForeignKeyAction`),
  `ProcedureArgumentMode` (`ProcedureParameterMode`),
  `AggregateHavingModifierKind` (`HavingModifierKind`), `GraphLabelLogicalOp`
  (`GraphLabelOp`), `GraphEdgeOrientation` (`EdgeOrientation`), `GraphPathMode`
  (`GraphPathModeKind`), `MatchRecognizePatternAnchor` (`RowPatternAnchor`),
  `MatchRecognizePatternOperationType` (`RowPatternOp`) and
  `SetOperationColumnPropagationMode` (`ColumnPropagationMode`).
- In `resolved`, `create_scope` is `is_temp`, `GrantStmt` and `RevokeStmt` are
  `GrantOrRevokeStmt`, `written_path` is `path`, and `referenced_written_path`
  is `referenced_path`.
- `catalog::StoredBodyRead::NamedView` names its path `path`.
- `resolved::SignatureArgument::named()` takes any `Option<&str>` and replaces
  `named_owned()`, and `OperationCollation::new()` takes both collations and
  replaces `one()` and `with_result()`.
- A user-defined function and a table function have one signature, as in
  BigQuery: `UserDefinedFunction::signature()` and
  `TableValuedFunction::signature()` replace `signatures()`,
  `SimpleTableValuedFunction::new` takes a signature instead of a list, and
  `TableValuedFunction::resolve` no longer receives the matched one.
- `catalog::UserDefinedArgument::ty` is a `Type`.
- `resolved::SignatureType` replaces `ScalarFunctionSignatureType` and
  `ProcedureArgumentKind`, and a `ProcedureSignatureArgument` has `ty` in place
  of `kind`: a procedure in BigQuery takes no table.
- `resolved::GraphExpandCall` and `GraphExpandJoin` have public fields instead
  of accessors, `entered_keys` is `from_keys`, and `left_keys` is `to_keys`.
- `AnalysisKind::ProductRestriction` is now `BigQueryRestriction`.
- `StoredBodies::AsRead` also covers a `CREATE PROPERTY GRAPH`: an edge may have
  keys of other types than its nodes' keys, which `analyze_with` then accepts.
- In `service`, `RequestShape` and `request_shape` are now `RequestKind` and
  `request_kind`. In `service::script`, `query_behind_temporary_functions` is
  `query_after_temporary_functions`, `reject_unsupplied_placeholders` is
  `reject_missing_parameters`, and `statement_kind_rejected_by_dynamic_sql` is
  `unsupported_dynamic_statement`.
- `service::session::session_reading` is now `session_path` and returns an
  `Option<SessionPath>`, which is `None` where `SessionReading` was
  `NotTheSessionDataset`.
- `catalog::written_path_segments` is now `path_segments`, and
  `service::message::SESSION_IS_NOT_ALLOWED_HERE` is `SESSION_NOT_ALLOWED`.
- `service::message::invalid_option_value` and `option_evaluation_failed` take the
  name of the option list as text, such as `table OPTIONS`. For the options of a
  field, the new `options_for_field` gives that text.
- In `resolved`, `AlterObject::written()` and `AlterAction::written()` are now
  `sql()`, and `AlterObject::admits()` is `supports()`.
- `types::TypeParameters` holds lengths and precisions as `i64`: replace
  `StringLength(ParameterBound::Written(5))` with `StringLength(5)`. The `MAX`
  keyword has the variants `MaxStringLength` and `MaxNumericDigits`.
- `column_schema::StoredColumn::type_params` is a `types::TypeParameterTree`.
- `encoding::interval::Interval` is always within BigQuery's limits: build one
  with `Interval::new`, read it with `months()`, `days()` and `nanos()`, and
  print it with `Display`.
- `Catalog::read_table_snapshot` returns `Result<(), CatalogError>`, and
  analysis itself rejects a `NULL` snapshot time.
- `UndeclaredParameters` takes the representation of a type as a parameter,
  `Type` by default, and converts it with `try_map()`.
- `service::system_variable` checks an assignment with
  `SystemVariable::check_writable()` and `SystemVariable::assigned_text()`.
- `AnalysisKind::InvalidValue` replaces `InvalidOptionValue`,
  `InvalidColumnDefault` and `ExternalQueryConnection`, and is also the kind of
  the errors in field names, clustering and keys that BigQuery reports as an
  invalid value.
- In `service::script`, `procedure_statement_analysis` is `statement_check` and
  `ProcedureStatementAnalysis` is `StatementCheck`: BigQuery's dry run of a
  script ends its check at the same statements.
- `service::resource::validate_foreign_key_target` takes the name and the
  primary key of the referenced table, and is for tables of the REST API alone.
- `types::EnumType` is one of a few builtin types, such as `ROUNDING_MODE`:
  `Type::Enum` holds a `&'static EnumType`, `descriptor_name()` is `name()`, and
  `values()` lists names with their numbers in place of `EnumValue`.

### Removed

- The PROTO type, which BigQuery does not have: `Type::Proto`,
  `types::ProtoType`, `ProtoField` and `ProtoFieldCardinality`,
  `EnumType::from_proto` and `opaque`, and `MakeProto`, `MakeProtoField` and
  `GetProtoField` in `resolved`. The syntax for it still parses, and is an error
  in analysis as in BigQuery.
- `catalog::Table::graph_key`; `primary_key` must give the table's real key.
- `service::resource::ConstraintOrigin` and `ForeignKeyTarget`.
- `Type::Uuid`. BigQuery has no UUID type, and analysis never accepted its name.
- `Catalog::find_type` and `SimpleCatalog::with_type`. A BigQuery catalog has no
  types, so the name of a type is one of BigQuery's own.
- `BuiltinFunction::InternalProtoMapAtKey` and `InternalSafeProtoMapAtKey`.
- `service::message::OptionList`; pass the text of the option list.
- `service::stored_body::analyze_property_graph`; use `analyze_with` with
  `StoredBodies::AsRead`.
- `catalog::SimpleFunction`; implement `UserDefinedFunction` instead.
- `BuiltinFunction::bare_name` and `name_group`; split `name()` at its last `.`
  instead.
- `dialect::is_report_format_error` and
  `dialect::is_unregistered_differential_privacy_function`.
- `Analyses`; `analyze_statements` returns an unnamed iterator.
- `Statements::resume_offset()` and `at_end_of_input()`, and
  `ast::visit::Descendants::depth()`.
- `ast::visit::Node::as_expr_raw`, `as_identifier` and `as_path`, and
  `kind_name()` of the syntax tree's enums; match on the variant instead.
- `ast::PathExpression::written_path()`; use `to_string()`.
- `catalog::TableSnapshot::written_path`; join `table_path` with dots.
- The parts of the resolved tree that the analyzer never filled:
  `CreateScope`, `InsertMode`, `AssertRowsModified`, `is_value_table` of a
  created table, the hints of a relation argument, the `PARTITION BY` of a
  sample and the count of a graph path search prefix.
- `catalog::UserDefinedArgumentType` and `UserDefinedArgument::cardinality`: an
  argument of a BigQuery function has a type and is required. A SQL function
  with an `ANY TYPE` argument has a `TemplatedFunctionBody`.
- The parts of a key in the resolved tree whose only allowed value is the
  default: `enforced`, `match_mode`, `update_action`, `delete_action` and
  `option_list` of a `ForeignKey`, and `unenforced`, `option_list` and
  `constraint_name` of a `PrimaryKey`. A key that says otherwise is an error, as
  before.
- `resolved::GraphEdgeDirection`; a `GraphExpandJoin` names the node table that
  the edge leads to.
- `as_any()` of the catalog object traits; call `downcast_ref()` on the object.
- `types::ParameterBound`, and `column_schema::TypeParams` and
  `StoredTypeParameters`, which `types::TypeParameters` and
  `TypeParameterTree` replace.
- `encoding::interval::render`, `validate` and the `MAX_*` limits, which
  `Interval` replaces.
- `catalog::SnapshotEvaluation`.
- `SystemVariableSupport`, and the functions of `service` that check one kind of
  system variable value.

### Fixed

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
- A generated column gives BigQuery's error, such as the unknown name in its
  expression or `Unsupported generated column expression.`, where analysis
  answered `Unsupported`. Identity columns are still unsupported.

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
