# Changelog

All notable changes to this crate are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The crate is
experimental: any release may change its API.

## Unreleased

### Added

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
  `service::alter_view_clause_rejection(alter, sql)` is
  `service::alter_view_action_error(statement, sql)`, which takes the whole
  statement. Both return the error positioned in `sql`.
- In `service::resource`, `reserved_field_name_rejection` and
  `reserved_column_name_rejection` are `reserved_field_name_error` and
  `reserved_column_name_error`, and `QueryClusteringRejection` is
  `QueryClusteringError`. `dialect::is_report_format_refusal` is
  `dialect::is_report_format_error`.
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

## 0.2.0 - 2026-12-09

### Fixed

- More SQL that BigQuery rejects is rejected with BigQuery's error, among
  others `OVER` on a differential privacy aggregate, an aggregate over a
  `SELECT` alias that computes a window function, a temporary model's name,
  and a `NULL` or quoted `group_selection_strategy`.

## 0.1.0 - 2026-12-08

The first release.
