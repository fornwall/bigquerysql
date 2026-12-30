# Next steps

Work that is agreed on but not started, written on 2026-12-31 at `a6783bdf`. BigQuery's answers below are dry runs
of 2026-12-21 to 2026-12-31. Check each claim against the current main first, remove an item when it lands, and
delete this file with the last one. The items do not depend on each other, but
item 5 touches nearly every file of `src/analyzer`: do it first or last. smallquery changes with the API.

## 1. Spark procedures: Python, Java and Scala

`reject_procedure_options` in `src/analyzer/ddl/procedure.rs` ends every procedure that has a `LANGUAGE` with
`Unsupported`, so no valid Spark procedure is accepted. The checks are few, and the three languages share them:

```sql
CREATE PROCEDURE d.p(IN day DATE) WITH CONNECTION `p.us.c`
OPTIONS (engine='SPARK', runtime_version='2.2', main_class='com.example.Main', jar_uris=['gs://bucket/job.jar'])
LANGUAGE SCALA
```

BigQuery's order, each error as `Invalid value: ... at [1:1]` unless it says otherwise:

1. A connection that is named but does not exist: `Not found: Connection c at [1:1]`, before all of the below.
2. The rules that `spark_procedure_error` in `src/bigquery/routine_language.rs` has already: body, main class or main
   file. Two are missing there:
   - Java and Scala with `py_file_uris`: `Py file URIs are not supported for language JAVA.` It comes before the rule
     about the main class.
   - `main_class` with `jar_uris` unset or `[]`: `Jar URIs must be set when main class is set for language JAVA.`
3. `runtime_version`: `Invalid runtime version: nope. Expected version format is '[major].[minor].<subminor>'.` for
   `''`, `2`, `2.2.x` and `2.2-debian12`; `Unsupported runtime version: 3.0.` for one in the format from 3.0 on.
   Every lower one that was asked is accepted, real or not (`0.1`, `1.99`, `2.2.999`).
4. The URIs, in this order: `main_file_uri`, `py_file_uris`, `jar_uris`, `file_uris`, `archive_uris`. The first wrong one
   gives `Invalid jar_uris: w. Expected format is 'gs://<bucket_name>/<object_name>' with pattern
   ^gs://([a-z\d][a-z\d._-]{1,222}[a-z\d])/(.+)$.` (one line, with a space where it is broken here). A bucket of one
   letter is wrong. The order in which the statement names the options does not matter.
5. No connection: `Connection is required to create a spark procedure`.

`container_image` and `properties` are not checked by a dry run without a connection.

What it takes:

- `CreateProcedureStmt` in `src/resolved/ddl.rs` has only `procedure_body`: it needs the language, the code, the
  connection and `EXTERNAL SECURITY`.
- `tests/analyze/function_declaration.txt` pins seven such statements as `unsupported` (look for "A spark procedure
  runs one body"). They get BigQuery's errors above.
- smallquery has no Spark. It has to go on refusing these, now by itself: see `r::Statement::CreateProcedure` in
  `db/run.rs` and `db/dry_run.rs` of its engine.

**Not known:** what BigQuery checks once the connection exists. No connection of the test projects was looked for.

## 2. `AI.EVALUATE` with `label_col`

`src/analyzer/tvf/builtins/table.rs` answers `Unsupported` ("AI.EVALUATE of a predicted label").

```sql
SELECT * FROM AI.EVALUATE((SELECT 1 AS f, 2 AS v), (SELECT 1 AS f, 2 AS v), label_col => 'v')
```

- Columns, all FLOAT64. Label of INT64, FLOAT64 or NUMERIC: `mean_absolute_error`, `mean_squared_error`,
  `mean_squared_log_error`, `median_absolute_error`, `r2_score`, `explained_variance`. Label of STRING or BOOL:
  `precision`, `recall`, `accuracy`, `f1_score`.
- The label is looked up without case.
- Errors start with `Invalid table-valued function AI.EVALUATE\n`. Then `Incompatible table schemas for AI.EVALUATE: `,
  these parts joined by `; `, and a `.`:
  - `Column(s) with unsupported types: t, d` (all but numbers, STRING and BOOL)
  - `Column(s) in training table not found in inference table: dev`
  - `Column(s) with type mismatches: v (DOUBLE vs STRING)`
  - `Label column "zz" not found in training table`, and the same with `inference table`
- After the same first line: `AI.EVALUATE doesn't support id_cols as an argument for TabularFM.`, and the same for `horizon`;
  `model of AI.EVALUATE is expected to be a STRING literal with value 'TabFM 1.0' or 'TabFM 1.1', but value 'zz' was
  passed.`; `n_ensembles for AI.EVALUATE must be greater than or equal to 1, but got 0.`
- All of these are positioned at the function's name. `Training table must contain at least one feature column.` has neither
  that first line nor a position.

`AI.PREDICT(TABLE, TABLE, label_col => 'v')` is `Unsupported` too and shares the checks: it gives the columns of the second
table, then `predicted_v` with the type of the label.

## 3. Statements that BigQuery refuses and we accept

**`AI.SCORE` of a STRING prompt that a call computes** from something that is no constant. Over `UNNEST(['a']) x`:

| Prompt | BigQuery |
|---|---|
| `UPPER('a')`, or any other constant | accepted |
| `CONCAT('Rate ', x)`, `'Rate ' \|\| x`, `FORMAT('Rate %s', x)`, `CONCAT('Rate ', UPPER(x))` | accepted |
| `('Rate ', UPPER(x))`, `(UPPER('a'), x)` | accepted |
| `UPPER(x)` | `Input prompt of ai.score, if provided as a string, does not support upper. Also consider providing the prompt as a struct instead.` |
| `CAST(LENGTH(x) AS STRING)` | the same with `$cast_to_STRING` |
| `CONCAT(x, x)` | `Input prompt of ai.score must contain at least one string-literal instruction field.` |

The rule is in `src/bigquery/post_resolver/simplified.rs`, whose `Simplified::Call` would have to say which function is left.

**`_SESSION` as the dataset** of a created model or procedure:

- `CREATE MODEL _SESSION.m ...`: `Use of _SESSION is not allowed here at [1:14]`
- ``CREATE PROCEDURE `_SESSION.p`() BEGIN END``: `Use of _SESSION is not allowed here`, without a position
- The text is `SESSION_NOT_ALLOWED` in `src/bigquery/path.rs`.

**Options of `CREATE MODEL`**, all without a position:

- `automl_regressor` with `optimization_objective='zz'`: `Invalid OPTIMIZATION_OBJECTIVE ZZ. For AUTOML_REGRESSOR, valid
  options are: MINIMIZE_RMSE (default), MINIMIZE_MAE, and MINIMIZE_RMSLE.`
- `automl_classifier` with the same: `Invalid OPTIMIZATION_OBJECTIVE ZZ. For binary AUTOML_CLASSIFIER, valid options are:
  MAXIMIZE_AU_ROC (default), MINIMIZE_LOG_LOSS, MAXIMIZE_AU_PRC, MAXIMIZE_PRECISION_AT_RECALL and
  MAXIMIZE_RECALL_AT_PRECISION. For multiclass AUTOML_CLASSIFIER, only MINIMIZE_LOG_LOSS is supported.`
- `ARIMA_PLUS` with `auto_arima=FALSE`, `non_seasonal_order` and `time_series_id_col`: `Training option
  'TIME_SERIES_ID_COL' presents in the query, which indicates you want to forecast multiple time series. In this case, the
  auto-ARIMA algorithm must be performed for each time series, hence the non_seasonal_order option is disabled.`
- `boosted_tree_classifier` with `xgboost_version='1.1'`: `XGBoost version 1.1 is not supported. Here is the supported XGBoost
  version list: 0.9, 2.1.`

## 4. Two small fixes of the code

- **`StatementType::of`** in `src/bigquery/statement_type.rs` builds the name in two Strings to look it up, and most `DROP`
  and `ALTER` statements ask it. That costs 2,000 instructions a statement, about 25% of a `DROP` (since `a66052fc`).
  Compare the words without building them.
- **`MergeWhen`** in `src/resolved/statements.rs` has `action_type` beside `insert_column_list`, `insert_row` and
  `update_item_list`, of which an action fills only its own. Make it `action: MergeAction { Insert { column_list, row },
  Update(items), Delete }`. That removes three assignments to a half-built value in `analyzer/dml.rs`, a check of the
  validator and two `Error::Malformed` of smallquery. Callers: `compliance/src/reference/dump.rs`, and in smallquery's
  engine `plan/dml.rs`, `db/identity_column.rs`, `bytes_processed.rs` and `db/dml/`. In the replay of the recorded dry
  runs only the trees of `MERGE` statements may change.

## 5. One set of imports for `src/analyzer`

`src/analyzer` has 1,477 lines of `use` in 142 files, and most files open with the same ones. `src/parser` (143 lines in 65
files) and `src/ast` had the same and were cleaned up in `f2bfbf14` and `ba52dde4`, the rules of `src/bigquery/post_resolver`
in `e1595d4c`: the parent module imports what all of its parts use, and each part opens with `use super::*;`. At the parser's
2.2 lines a file, about 1,150 lines go.

- Files that import each name now: `error::Result` 118, `resolved as r` 114, `types::Type` 91, `ast` 85, `error::Error` 83,
  `Analyzer` 72, `error::Span` 59, `ascii::AsciiCase as _` 59, `Arc` 47, `Scope` 46, `BuiltinFunction` 31.
- Keep `ast` and `r` as the names of modules. The parser takes `crate::ast::*`, but here both trees have an `Expr`.
- The parts of a part (`functions/`, `ddl/`, `tvf/`, `types/`, `select/`) need `use super::*;` in their `mod.rs` as well. Give
  a name that only one such directory uses to its `mod.rs`, not to `analyzer/mod.rs`.
- Change nothing but imports, in one commit, when no other worktree has changes in `src/analyzer` (`git worktree list`): it
  conflicts with everything. The replay and the trees in `tests/` must show no difference.

## Where the evidence is

On the owner's machine, in `~/.cache/sq-evidence/`: `bigquerysql-0.6.0-2026-12-30/README.md` lists everything else that is
open, `bigquerysql-replay/README.md` describes the replay. The replies are in the cache of `scripts/bq_oracle.py`, so asking
again costs nothing.
