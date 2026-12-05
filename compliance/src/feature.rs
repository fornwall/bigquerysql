#[derive(Debug)]
pub struct FeatureInfo {
    pub feature: LanguageFeature,
    pub name: &'static str,
    pub in_maximum: bool,
    pub note: &'static str,
    pub gate_errors: &'static [&'static str],
    pub analyzer_gate_errors: &'static [&'static str],
    pub analyzer_errors_it_raises: &'static [&'static str],
    /// Builtin names whose registration upstream ties to this feature and that BigQuery's
    /// setting of it leaves out of its catalog, each spelled as BigQuery's measured refusal.
    pub names_bigquery_lacks: &'static [&'static str],
}

const NAME_HOLE: &str = "{name}";

/// Whether `sentence` is the gate sentence `gate`, where `{name}` in `gate` stands for the one
/// column name or ordinal upstream interpolates there.
pub fn is_gate_sentence(gate: &str, sentence: &str) -> bool {
    match gate.split_once(NAME_HOLE) {
        None => gate == sentence,
        Some((before, after)) => sentence
            .strip_prefix(before)
            .and_then(|rest| rest.strip_suffix(after))
            .is_some_and(|name| !name.is_empty() && !name.contains(char::is_whitespace)),
    }
}

impl FeatureInfo {
    pub fn is_analyzer_gate_error(&self, sentence: &str) -> bool {
        self.analyzer_gate_errors
            .iter()
            .any(|gate| is_gate_sentence(gate, sentence))
    }
}

macro_rules! language_features {
    (@errors) => {
        &[]
    };
    (@errors $errors:expr) => {
        $errors
    };
    ($($variant:ident => $name:literal {
        in_maximum: $in_maximum:literal,
        note: $note:literal,
        $(gate_errors: $gate_errors:expr,)?
        $(analyzer_gate_errors: $analyzer_gate_errors:expr,)?
        $(analyzer_errors_it_raises: $analyzer_errors_it_raises:expr,)?
        $(names_bigquery_lacks: $names_bigquery_lacks:expr,)?
    }),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum LanguageFeature {
            $($variant),+
        }

        pub const FEATURES: &[FeatureInfo] = &[
            $(FeatureInfo {
                feature: LanguageFeature::$variant,
                name: $name,
                in_maximum: $in_maximum,
                note: $note,
                gate_errors: language_features!(@errors $($gate_errors)?),
                analyzer_gate_errors: language_features!(@errors $($analyzer_gate_errors)?),
                analyzer_errors_it_raises: language_features!(@errors $($analyzer_errors_it_raises)?),
                names_bigquery_lacks: language_features!(@errors $($names_bigquery_lacks)?),
            }),+
        ];
    };
}

language_features! {
    AdditionalStringFunctions => "ADDITIONAL_STRING_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT INSTR('abc','b')` dry-runs clean, and INSTR is registered \
               only behind this feature (builtin_function_internal_3.cc:405, which also adds the \
               SUBSTRING alias at :224); options.proto:1265-1266 is a plain VERSION_1_3 feature, so the \
               annotations are silent",
    },
    AggregateFiltering => "AGGREGATE_FILTERING" {
        in_maximum: true,
        note: "BigQuery-verified open gate, measured 2026-09-16 through scripts/bq_oracle.py. \
               `SELECT SUM(x WHERE x > 1) AS filtered_sum, COUNT(* WHERE x > 1) AS filtered_count \
               FROM UNNEST([1, 2, 3]) AS x` executes with values 5 and 2. Standalone SUM and \
               COUNT(*) WHERE TRUE calls also dry-run clean. The analytic variant \
               `SELECT SUM(x WHERE TRUE) OVER () FROM UNNEST([1]) AS x` fails both dry run and \
               execution with the unpositioned `WHERE clause is not supported inside Window \
               function call`. Invalid filter expressions receive positioned type/name/context \
               diagnostics before that refusal. Offline cases live in smallquery's spectests \
               functions/aggregate/where-modifier.yml. The other half of the feature still \
               does not reach the resolver: `SELECT COUNT(c_int64 HAVING c_int64 > 0)` was \
               measured as the syntax error `Expected keyword MAX or keyword MIN but got \
               identifier \"c_int64\" at [1:29]`, so this is not aggregate-filtering HAVING \
               support. options.proto:1872 is a plain VERSION_1_4 feature",
        analyzer_gate_errors: &[
            "WHERE modifier is not supported in function calls",
            "HAVING modifier is not supported in function calls",
        ],
    },
    AggregationThreshold => "AGGREGATION_THRESHOLD" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT WITH AGGREGATION_THRESHOLD \
               OPTIONS(threshold=1, privacy_unit_column=uid) COUNT(*) \
               FROM (SELECT 1 AS uid)` dry-runs clean; options.proto:388-390 declares the \
               ideally-enabled feature and resolver_query.cc:3915-3966 builds the dedicated \
               aggregate scan",
    },
    AlterColumnDropGenerated => "ALTER_COLUMN_DROP_GENERATED" {
        in_maximum: true,
        note: "BigQuery-verified as open, measured 2026-08-26. `ALTER TABLE <real table> ALTER \
               COLUMN c_int64 DROP GENERATED` dry-runs as `Cannot DROP GENERATED value from \
               column c_int64 which does not have a GENERATED IDENTITY value`, carrying no `at \
               [L:C]`: the gate is open and BigQuery's own post-resolver rule refuses what it \
               resolved. It resolves the column first — a missing one answers the positioned \
               `Column not found: nosuch`, and `ALTER COLUMN IF EXISTS <missing>` dry-runs \
               clean. `analyzer_gate_errors` identifies the upstream feature-off refusal \
               in resolver_alter_stmt.cc:490-498",
        analyzer_gate_errors: &["ALTER TABLE does not support ALTER COLUMN DROP GENERATED"],
    },
    AlterColumnSetDataType => "ALTER_COLUMN_SET_DATA_TYPE" {
        in_maximum: false,
        note: "BigQuery-verified: `ALTER TABLE <real table> ALTER COLUMN c_int64 SET DATA TYPE \
               NUMERIC` dry-runs clean, and asking for an unassignable type answers upstream's \
               own `ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column type \
               (INT64) is assignable to the new type (STRING) at [1:30]` \
               (resolver_alter_stmt.cc:1160-1169), so the gate at :344-354 is open. \
               options.proto:596-599 still marks it in_development, so MAXIMUM excludes it even \
               though the BigQuery service ships it",
        analyzer_gate_errors: &["ALTER TABLE does not support ALTER COLUMN SET DATA TYPE"],
    },
    AlterColumnSetGeneratedAsIdentity => "ALTER_COLUMN_SET_GENERATED_AS_IDENTITY" {
        in_maximum: true,
        note: "BigQuery-verified: `ALTER TABLE <real table> ALTER COLUMN c SET GENERATED ALWAYS \
               AS IDENTITY ()` dry-runs as `ALTER TABLE does not support ALTER COLUMN SET \
               GENERATED at [1:30]`, which is word for word the refusal \
               resolver_alter_stmt.cc:510-518 raises with the feature off",
        analyzer_gate_errors: &["ALTER TABLE does not support ALTER COLUMN SET GENERATED"],
    },
    AlterMaterializedViewAlterColumnSetOptions => "ALTER_MATERIALIZED_VIEW_ALTER_COLUMN_SET_OPTIONS" {
        in_maximum: false,
        note: "BigQuery-verified: `ALTER MATERIALIZED VIEW IF EXISTS <absent mv> ALTER COLUMN c \
               SET OPTIONS(description = \'x\')` dry-runs as `ALTER MATERIALIZED VIEW does not \
               support ALTER COLUMN SET OPTIONS at [1:57]`, word for word the refusal \
               resolver_alter_stmt.cc:427-432 raises through IsAlterColumnOptionsAllowed at \
               :95-98 with the feature off. IF EXISTS is what makes the question askable: \
               without it the service answers `Not found: Table …` from a layer above the \
               analyzer and never reaches the gate. options.proto:583-584 marks it \
               in_development, so MAXIMUM leaves it out too",
        analyzer_gate_errors: &[
            "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS",
        ],
    },
    AlterTableRenameColumn => "ALTER_TABLE_RENAME_COLUMN" {
        in_maximum: true,
        note: "BigQuery-verified: `ALTER TABLE <real table> RENAME COLUMN c_int64 TO \
               c_int64_renamed` dry-runs clean, so the gate at resolver_alter_stmt.cc:388-400 is \
               open. A missing table cannot answer this one: the service reports `Not found: \
               Table …` from a layer above the analyzer and never reaches the gate, so the probe \
               names a real table. The feature-off refusal is assembled at :396-398 from \
               `alter_statement_kind` and ASTRenameColumnAction::GetSQLForAlterAction \
               (parse_tree.cc:1620-1622), which spells `ALTER TABLE does not support RENAME \
               COLUMN`. The parser has no say: the RENAME COLUMN production \
               (googlesql.tm:1692-1696) carries no feature test, so the whole gate is the \
               resolver\'s. options.proto:627 is a bare declaration, so MAXIMUM includes it",
        analyzer_gate_errors: &["ALTER TABLE does not support RENAME COLUMN"],
    },
    AlterViewsAlterColumnSetOptions => "ALTER_VIEWS_ALTER_COLUMN_SET_OPTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `ALTER VIEW IF EXISTS <absent view> ALTER COLUMN c SET \
               OPTIONS(description = \'x\')` dry-runs clean where the same statement against a \
               MATERIALIZED VIEW raises the feature-off refusal, so IsAlterColumnOptionsAllowed \
               (resolver_alter_stmt.cc:92-94) answers yes for a view and no for a materialized \
               view — one dry run separating two features the corpus always enables together",
        analyzer_gate_errors: &["ALTER VIEW does not support ALTER COLUMN SET OPTIONS"],
    },
    AlignOperator => "ALIGN_OPERATOR" {
        in_maximum: false,
        note: "BigQuery-verified as absent, and at the parser rather than at the gate: `FROM \
               <real table> |> ALIGN c_timestamp PERIOD INTERVAL 1 DAY` dry-runs to `Syntax \
               error: Expected keyword JOIN but got keyword ALIGN at [1:26]`, so the pipe \
               operator is not in BigQuery's grammar and resolver_query.cc:14165 (`ALIGN \
               operator is not supported`) is unreachable. options.proto:956-957 marks it \
               in_development (2026-08-10)",
    },
    AllowConsecutiveOn => "ALLOW_CONSECUTIVE_ON" {
        in_maximum: true,
        note: "BigQuery-verified: `select 1 from t1 join t2 join t3 on c1 on c2` dry-runs to a \
               catalog error, and to `Unexpected \"@@\"` with the sentinel appended, so the \
               consecutive-ON gate is open (options.proto:1235 is silent, being VERSION_1_3 with \
               no product qualifier)",
    },
    AllowDashesInTableName => "ALLOW_DASHES_IN_TABLE_NAME" {
        in_maximum: true,
        note: "BigQuery-motivated: options.proto:1194-1200 cites GCP project names \
               ('crafty-tractor-287'), and BigQuery documents dashed table names in FROM",
        gate_errors: &["Table name contains '-' character."],
    },
    AllowLegacyRowAccessPolicySyntax => "ALLOW_LEGACY_ROW_ACCESS_POLICY_SYNTAX" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE ROW POLICY p1 ON sq_scratch.rap_kv GRANT TO \
               ('user:a@b.com') FILTER USING (key = 321)` and `DROP ALL ROW POLICIES ON \
               sq_scratch.rap_kv` both dry-run as `Expected keyword ACCESS between ROW and POLICY \
               at [1:1]`, which is resolver_stmt.cc:6949/7938 verbatim — the branch taken only \
               with the feature off. The same statements spelled with ACCESS are accepted \
               outright, so the parser reached the gate. options.proto:430-444 is a bare \
               declaration with no in_development or ideally_enabled=false, so the annotations \
               are silent",
        analyzer_gate_errors: &[
            "Expected keyword ACCESS between ROW and POLICY",
            "Expected keyword GRANT before TO",
            "Expected keyword FILTER before USING",
            "Omitting the GRANT TO clause is not supported for unnamed row access policies",
        ],
    },
    AllowMissingPathExpressionInAlterDdl => "ALLOW_MISSING_PATH_EXPRESSION_IN_ALTER_DDL" {
        in_maximum: true,
        note: "BigQuery-verified: `ALTER DATA_POLICY SET OPTIONS(a=1)` dry-runs as `ALTER \
               DATA_POLICY statements require a path expression. at [1:19]`, and `ALTER PROJECT \
               SET OPTIONS(`region-us.default_time_zone`=\'America/Chicago\')` dry-runs clean \
               with no path expression at all (2026-09-16); the feature-off branch at \
               resolver_alter_stmt.cc:127-132 would instead report `Missing path expression in \
               ALTER statement`",
        analyzer_gate_errors: &["Missing path expression in ALTER statement"],
    },
    AllowRegexpExtractOptionals => "ALLOW_REGEXP_EXTRACT_OPTIONALS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT REGEXP_EXTRACT(\'abc\', \'b\', 1, 1)` dry-runs clean, so \
               the position and occurrence arguments are registered. Only this feature adds \
               them: builtin_function_internal_3.cc:596-605 appends `{int64_type, OPTIONAL}` \
               twice to both the STRING and the BYTES argument list and sets the `regexp_substr` \
               alias, and the InsertFunction at :606-611 reads those lists — so with the feature \
               off the same call is a signature mismatch rather than a fixed gate sentence. \
               options.proto:1251-1252 is a plain VERSION_1_3 feature with neither \
               in_development nor ideally_enabled=false, so the annotations are silent",
    },
    AllowSlashPaths => "ALLOW_SLASH_PATHS" {
        in_maximum: true,
        note: "internal path form: options.proto:1364-1367 describes '/span/test/my-grp:db.Table', \
               a Dremel/Spanner path; BigQuery table paths are project.dataset.table",
        gate_errors: &["Table name contains '/' character."],
    },
    AnalyticFunctions => "ANALYTIC_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT ROW_NUMBER() OVER () FROM UNNEST([1]) x` dry-runs clean, \
               so the gate at resolver_expr.cc:1343 ('Analytic functions not supported') is open; \
               BigQuery documents window function calls, numbering and navigation functions in \
               full. options.proto:144 is a bare declaration, so the annotations are silent",
        analyzer_gate_errors: &["Analytic functions not supported"],
    },
    AnnotationFramework => "ANNOTATION_FRAMEWORK" {
        in_maximum: true,
        note: "BigQuery-verified, though nothing spells the feature itself: it registers no \
               syntax and no name, and its only effect is that annotation propagation runs at \
               all (annotation_propagator.cc:51-56 registers no spec without it, and \
               CheckAndPropagateAnnotations returns OK at 199-204). So the measurement is a \
               sentence only that propagation can raise. `SELECT CONCAT(COLLATE('a','en:ci'), \
               COLLATE('b','fr:ci'))` dry-runs as `Collation conflict: \"fr:ci\" vs. \"en:ci\". \
               Collation on argument 2 (\"fr:ci\") in function CONCAT is not compatible with \
               other arguments at [1:8]`, `SELECT COLLATE('a','en:ci') AS k UNION ALL SELECT \
               COLLATE('b','fr:ci')` as `Collation conflict: \"fr:ci\" vs. \"en:ci\"; in column \
               1, item 2 of set operation scan at [1:1]`, and `SELECT COLLATE('a','und:ci') IN \
               (SELECT COLLATE('b','en:ci'))` as `Collation conflict: \"und:ci\" vs. \"en:ci\". \
               Collation for IN operator is different on input expr (\"und:ci\") and subquery \
               column (\"en:ci\") at [1:34]` (2026-08-03). Those three sentences exist nowhere \
               but the annotation merge, so the service runs it. Each collation name is one \
               `COLLATE` alone rejects — `SELECT COLLATE('a', 'en:ci')` answers `Collation \
               'en:ci' in collate function is not supported.` — so the conflict outranks the \
               name check, which is the resolver speaking before the post-resolver validator. \
               The pairing is not optional: upstream refuses to *construct* AnalyzerOptions \
               carrying COLLATION_SUPPORT without this (analyzer_options.cc:850-856), so no \
               configuration exists in which BigQuery could have the one and not the other, and \
               `tests/feature_dependencies.rs` derives that constraint from the pin. \
               options.proto:1285 is a plain VERSION_1_3 feature with neither in_development nor \
               ideally_enabled=false, so MAXIMUM has it",
    },
    Anonymization => "ANONYMIZATION" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT WITH ANONYMIZATION \
               OPTIONS(epsilon=1.0) ANON_COUNT(*) FROM UNNEST([1])` reaches the resolver and \
               answers `Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, \
               AGGREGATION_THRESHOLD but got: ANONYMIZATION`; options.proto:295 marks the legacy \
               feature in-development. builtin_function_differential_privacy.cc:87-95 requires \
               the feature of every ANON_ aggregate, and BigQuery's catalog lacks them all, \
               measured on bigquerytest-503519 on 2026-11-07: `SELECT ANON_COUNT(*) FROM (SELECT \
               1 AS x)` answers `Function not found: ANON_COUNT at [1:8]`, as ANON_SUM, ANON_AVG, \
               ANON_VAR_POP, ANON_STDDEV_POP and ANON_QUANTILES do with their names, and \
               `ANON_PERCENTILE_CONT(x, 0.5)` answers `Function not found: ANON_PERCENTILE_CONT; \
               Did you mean percentile_cont? at [1:8]`. The lookup precedes the arguments and \
               their modifiers: `SELECT ANON_COUNT(* clamped between int64 and 1) FROM (SELECT 1 \
               AS int64)` answers `Function not found: ANON_COUNT at [1:8]`",
        names_bigquery_lacks: &[
            "Function not found: ANON_COUNT",
            "Function not found: ANON_SUM",
            "Function not found: ANON_AVG",
            "Function not found: ANON_VAR_POP",
            "Function not found: ANON_STDDEV_POP",
            "Function not found: ANON_PERCENTILE_CONT; Did you mean percentile_cont?",
            "Function not found: ANON_QUANTILES",
        ],
    },
    ArrayAggregationFunctions => "ARRAY_AGGREGATION_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified as absent, both names in the family asked: `SELECT \
               ARRAY_SUM([1,2,3])` dry-runs to `Function not found: ARRAY_SUM at [1:8]` and \
               `ARRAY_AVG` to `Function not found: ARRAY_AVG; Did you mean array_agg? at [1:8]`. \
               Those two are exactly what builtin_function_array.cc:388-427 registers inside the \
               feature test; ARRAY_MIN and ARRAY_MAX belong to DISABLE_ARRAY_MIN_AND_MAX \
               (:429-490). `Function not found:` is the language rather than a product snapshot. \
               The neighbouring `SELECT ARRAY_SLICE([1,2,3], 0, 1)` is accepted outright, which \
               is the control: array_slice is registered by GetArraySliceFunctions (:495-543) \
               outside this feature, so the family is missing rather than the whole file. \
               options.proto:1424 is a plain VERSION_1_4 feature (2026-08-10). Re-measured \
               2026-11-07: `SELECT array_sum([1])` answers `Function not found: array_sum at \
               [1:8]`, echoing the name as written; `SELECT ARRAY_SUM([[1]])` answers `Function \
               not found` rather than the nested-array refusal, so the lookup fails before the \
               call's own arguments resolve, though a chained call's receiver resolves first: \
               `SELECT ([[1]]).ARRAY_SUM()` answers the nested-array refusal at [1:10] and \
               `SELECT ([1]).ARRAY_SUM(nosuch)` `Function not found: ARRAY_SUM at [1:14]`. A SAFE \
               call prefixes the suggestion: `SELECT SAFE.ARRAY_AVG([1.0])` answers `Function not \
               found: ARRAY_AVG; Did you mean SAFE.array_agg? at [1:8]`",
        names_bigquery_lacks: &[
            "Function not found: ARRAY_SUM",
            "Function not found: ARRAY_AVG; Did you mean array_agg?",
            "Function not found: ARRAY_AVG; Did you mean SAFE.array_agg?",
        ],
    },
    ArrayElementsWithSet => "ARRAY_ELEMENTS_WITH_SET" {
        in_maximum: true,
        note: "BigQuery-verified: over `va_n (a INT64, s STRUCT<x INT64>, arr ARRAY<STRUCT<x \
               INT64>>)`, `UPDATE va_n SET arr[OFFSET(0)].x = 1 WHERE true` dry-runs to `UPDATE \
               ... SET does not support array modification with [] at [1:50]` — the gate's own \
               words, located on the subscript position (resolver_dml.cc:1391-1415) — while \
               `UPDATE va_n SET s.x = 1 WHERE true` and the baseline `UPDATE va_n SET a = 1 \
               WHERE true` both validate. BigQuery's DML reference agrees: it enumerates the \
               assignment target as `update_item ::= column_name = expression`, elaborated only \
               by `If the column is a STRUCT type, column_name can reference a field in the \
               STRUCT using dot notation`, and its `UPDATE repeated records` section documents \
               whole-array replacement (`SET comments = ARRAY(SELECT comment FROM \
               UNNEST(comments) …)`) as the way to do this job. options.proto:1103-1106 is a \
               plain VERSION_1_2 feature with neither in_development nor ideally_enabled=false, \
               so the annotations are silent",
        analyzer_gate_errors: &["UPDATE ... SET does not support array modification with []"],
    },
    ArrayEquality => "ARRAY_EQUALITY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT [1] = [1]` dry-runs to `Equality is not defined for \
               arguments of type ARRAY<INT64>` and `SELECT [1] != [2]` to the `Inequality` \
               spelling of the same sentence, which is Type::SupportsEquality's \
               FEATURE_ARRAY_EQUALITY branch (type.cc:756-763) answering no; \
               `SELECT STRUCT([1] AS a) = NULL` answers it for `STRUCT<a ARRAY<INT64>>` while \
               `SELECT STRUCT(1 AS a) = STRUCT(2 AS a)` validates. options.proto:1034-1036 is a \
               plain VERSION_1_1 feature with neither in_development nor ideally_enabled=false, \
               so the annotations are silent",
    },
    ArrayFindFunctions => "ARRAY_FIND_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified as absent, every name in the family asked: `ARRAY_OFFSET`, \
               `ARRAY_OFFSETS`, `ARRAY_FIND_ALL` dry-run to `Function not found: <name> at \
               [1:8]` and `ARRAY_FIND` to `Function not found: ARRAY_FIND; Did you mean \
               array_first? at [1:8]`. Those four are what builtin_function_array.cc:744, :782, \
               :854 and :892 register behind this feature. The `Did you mean array_first?` is \
               the control that the catalog is otherwise populated — ARRAY_FIRST is present, so \
               this is a missing family and not a missing file. options.proto:1430 is a plain \
               VERSION_1_4 feature (2026-08-10). Re-measured 2026-11-07: `SELECT \
               array_find([1], 1)` answers `Function not found: array_find; Did you mean \
               array_first? at [1:8]`, the name echoed as written and the suggestion unchanged, \
               and `ARRAY_FIND(nosuchcolumn, 1)`, `ARRAY_OFFSET([[1]], 1)` and \
               `ARRAY_FIND_ALL(nosuchcolumn, 1)` answer `Function not found` before the call's \
               own arguments resolve, though a chained call's receiver resolves first: `SELECT \
               ([1]).ARRAY_FIND(nosuch)` answers `Function not found: ARRAY_FIND; Did you mean \
               array_first? at [1:14]` and `SELECT ([[1]]).ARRAY_SUM()` the nested-array refusal \
               at [1:10]. A SAFE call prefixes the suggestion: `SELECT SAFE.ARRAY_FIND([], \
               'hello')` answers `Function not found: ARRAY_FIND; Did you mean \
               SAFE.array_first? at [1:8]`",
        names_bigquery_lacks: &[
            "Function not found: ARRAY_OFFSET",
            "Function not found: ARRAY_OFFSETS",
            "Function not found: ARRAY_FIND; Did you mean array_first?",
            "Function not found: ARRAY_FIND; Did you mean SAFE.array_first?",
            "Function not found: ARRAY_FIND_ALL",
        ],
    },
    ArrayOfArray => "ARRAY_OF_ARRAY" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT CAST(NULL AS ARRAY<ARRAY<INT64>>)` dry-runs \
               to `Arrays of arrays are not supported at [1:21]`, word for word the refusal \
               resolver.cc:1622 raises in the branch guarded by this feature being off \
               (:1620-1622). `SELECT FLATTEN([[1,2],[3]])` reaches the same wall one layer up, \
               `Cannot construct array with element type ARRAY<INT64> because nested arrays are \
               not supported at [1:17]`. options.proto:2174-2177 marks it in_development \
               (2026-08-10)",
        analyzer_gate_errors: &["Arrays of arrays are not supported"],
    },
    ArrayOrdering => "ARRAY_ORDERING" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT * FROM (SELECT [1,2] AS a) ORDER BY a` dry-runs to \
               `ORDER BY does not support expressions of type ARRAY<INT64>` and \
               `SELECT MIN(a) FROM (SELECT [1,2] AS a)` to `MIN is not defined for arguments of \
               type ARRAY<INT64>`, both of which are ArrayType::SupportsOrdering \
               (array_type.cc:186-211) answering no, while `GROUP BY a` over the same array \
               validates. options.proto:1147 is a plain VERSION_1_3 feature, so the annotations \
               are silent",
    },
    ArrayZip => "ARRAY_ZIP" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT ARRAY_ZIP([1,2], [\'a\',\'b\'])` dry-runs to \
               `Function not found: ARRAY_ZIP at [1:8]`, and builtin_function_array.cc:1768 \
               registers that one name behind this feature. `Function not found:` is the \
               language rather than a product snapshot, so the verdict does not date. \
               options.proto:1711 is a plain VERSION_1_4 feature (2026-08-10)",
        names_bigquery_lacks: &["Function not found: ARRAY_ZIP"],
    },
    BareArrayAccess => "BARE_ARRAY_ACCESS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT [1,2,3][0]` dry-runs clean, and `SELECT [1,2][offset()]` \
               answers `OFFSET is not a function. It can only be used for array element access \
               using array[OFFSET(position)] at [1:14]` rather than `Array element access with \
               array[position] is not supported` — the second is what the feature's own gate \
               raises (resolver_expr.cc:8043-8049), and reaching the OFFSET-is-not-a-function \
               guard instead means the gate was open. BigQuery's documentation writes bare \
               `array_expression[position]` in its array-subscript reference. options.proto:1419 \
               is a plain VERSION_1_4 feature with neither in_development nor \
               ideally_enabled=false, so the annotations are silent",
        analyzer_gate_errors: &[
            "Array element access with array[position] is not supported. Use \
             array[OFFSET(zero_based_offset)] or array[ORDINAL(one_based_ordinal)]",
        ],
    },
    BigNumericType => "BIGNUMERIC_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(1 AS BIGNUMERIC)`, `SELECT BIGNUMERIC '1.5'` and \
               `SELECT CAST(1 AS BIGDECIMAL)` all dry-run clean, so the type name, its alias and \
               the literal spelling are all live (simple_type.cc:215-216 registers TYPE_BIGNUMERIC \
               behind this feature). options.proto:463 is a bare declaration. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `select cast(1 AS \
               BIGNUMERIC)`, `SELECT BIGDECIMAL '1'` and, over a NUMERIC column standing in for \
               the corpus NumericTypeTable, `select cast(numeric_col as \
               BIGNUMERIC)\\nfrom sq_scratch.numeric_type_table\\n`, and refused `SELECT \
               BIGNUMERIC 'abc'` with `Invalid BIGNUMERIC literal: \"abc\" at [1:8]`",
        analyzer_gate_errors: &[
            "BIGNUMERIC literals are not supported",
            "BIGDECIMAL literals are not supported",
            "Type not found: BIGNUMERIC",
            "Type not found: BIGDECIMAL",
        ],
    },
    BracedProtoConstructors => "BRACED_PROTO_CONSTRUCTORS" {
        in_maximum: true,
        note: "BigQuery has no proto types, but the syntax parses unconditionally upstream, \
               so this cannot change a recorded tree; the gate is resolver_expr.cc:8657",
    },
    ByName => "BY_NAME" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 AS a UNION ALL BY NAME SELECT 2 AS a` dry-runs clean, \
               so the gate at resolver_query.cc:11610/11625 is open — and it is an analyzer gate, \
               the BY NAME syntax being in the grammar unconditionally despite options.proto:1658 \
               calling it 'just … the alternate syntax'",
        analyzer_gate_errors: &[
            "BY NAME for set operations is not supported",
            "BY NAME ON for set operations is not supported",
        ],
    },
    CaseStmt => "CASE_STMT" {
        in_maximum: true,
        note: "BigQuery-verified: both forms dry-run clean — the searched `CASE WHEN TRUE THEN \
               SELECT 1; END CASE;` and the value `CASE 1 WHEN 1 THEN SELECT 1; ELSE SELECT 2; \
               END CASE;`",
        gate_errors: &["Statement CASE...WHEN is not supported"],
    },
    CastDifferentArrayTypes => "CAST_DIFFERENT_ARRAY_TYPES" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST([1,2] AS ARRAY<FLOAT64>)` dry-runs to `Casting \
               between arrays with incompatible element types is not supported: Invalid cast from \
               ARRAY<INT64> to ARRAY<FLOAT64>`, which is CastResolutionError \
               (resolver_expr.cc:7136-7148) reporting that Coercer::ArrayCoercesTo said no, while \
               `SELECT CAST([1,2] AS ARRAY<INT64>)` validates on the Equivalent path that needs no \
               feature. options.proto:1030-1032 is a plain VERSION_1_1 feature, so the annotations \
               are silent",
    },
    CbrtFunctions => "CBRT_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CBRT(8.0)` dry-runs clean, and `cbrt` is registered \
               only behind this feature (builtin_function_internal_3.cc:2795, its sole call \
               site); options.proto:661 is a bare declaration",
    },
    ChainedFunctionCalls => "CHAINED_FUNCTION_CALLS" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-02: `SELECT (1).ABS()` and `SELECT ('abc').LENGTH()` \
               dry-run clean, and the syntax really resolves rather than being waved through — \
               `SELECT 'abc'.SUBSTR()` answers upstream's own ``No matching signature for \
               function SUBSTR / Argument types: STRING (from chained function call input) / … \
               Signature requires at least 2 arguments, found 1 argument (including chained \
               function call input)``, sentences that exist nowhere but the chained-call path \
               (input_argument_type.cc:325, function_signature_matcher.cc:752). The gate at \
               resolver_expr.cc:5893-5897 is therefore open; its feature-off branch reports the \
               positioned `Chained function calls are not supported`. options.proto:1979 is a \
               plain VERSION_1_4 feature, so the annotations are silent",
        analyzer_gate_errors: &["Chained function calls are not supported"],
    },
    CheckConstraint => "CHECK_CONSTRAINT" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE test.t (x INT64, CHECK (x > 0))` dry-runs to \
               `CHECK constraints are not supported at [1:31]` against project \
               bigquerytest-503519 — resolver_stmt.cc:2718 verbatim, so the statement parsed and \
               the gate is shut. options.proto:406 is a bare declaration with no in_development \
               or ideally_enabled=false, so the annotations are silent and the service is the \
               whole of the evidence",
        analyzer_gate_errors: &[
            "CHECK constraints are not supported",
            "CHECK CONSTRAINT is not supported",
        ],
    },
    CivilTime => "CIVIL_TIME" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT DATETIME '2020-01-01 00:00:00', TIME '00:00:00'` \
               dry-runs clean, and this one feature registers *both* TYPE_TIME and TYPE_DATETIME \
               (simple_type.cc:205-208); BigQuery documents both as first-class types with \
               microsecond precision. options.proto:1064 is a plain VERSION_1_2 feature. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `select cast('abc' as \
               time)` and `select cast(null as datetime)`, and refused `select cast(123 as time)` \
               with `Invalid cast from INT64 to TIME at [1:13]`",
        analyzer_gate_errors: &[
            "Type not found: TIME",
            "Type not found: time",
            "Type not found: DATETIME",
            "Type not found: datetime",
        ],
    },
    CollationInExplicitCast => "COLLATION_IN_EXPLICIT_CAST" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT CAST(\'a\' AS STRING COLLATE \'und:ci\')` \
               dry-runs to `Type with collation name is not supported in cast at [1:27]`, and \
               `SELECT CAST(c_string AS STRING COLLATE \'und:ci\') FROM <real table>` to the \
               same sentence at [1:32]. That is resolver.cc:1586-1589 with the context string \
               `cast`, which resolver_expr.cc:7314-7317 sets *only* in the branch taken when \
               this feature is off. The control `SELECT CAST(\'a\' AS STRING)` is accepted \
               outright, so the CAST itself is fine and the collation modifier is the refusal. \
               options.proto:1606-1609 marks it in_development, so MAXIMUM leaves it out too \
               (2026-08-10)",
        analyzer_gate_errors: &["Type with collation name is not supported in cast"],
    },
    CollationSupport => "COLLATION_SUPPORT" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT COLLATE('a', 'und:ci') = COLLATE('A', 'und:ci')`, \
               `CREATE TABLE sq_scratch.t_probe_coll (x STRING) DEFAULT COLLATE 'und:ci'`, and \
               nested ARRAY/STRUCT column collations all dry-run clean. The feature registers \
               COLLATE and enables annotation propagation and DDL collation resolution \
               (builtin_function_internal_3.cc:437-458; resolver_stmt.cc:2284,2860,3810). \
               options.proto:1293-1298 still marks it in_development, so MAXIMUM excludes it \
               even though the BigQuery service ships it. It is never enabled alone: upstream \
               refuses to construct AnalyzerOptions carrying it without ANNOTATION_FRAMEWORK \
               (analyzer_options.cc:850-856), so that row is a consequence of this one and \
               `tests/feature_dependencies.rs` holds the two together. Each create statement \
               writes the same refusal under its own name (resolver_stmt.cc:2861,4032,4961), so \
               a statement kind this port resolves owes its spelling a row here",
        analyzer_gate_errors: &[
            "COLLATE is not supported",
            "CREATE SCHEMA with DEFAULT COLLATE is not supported",
            "CREATE TABLE with DEFAULT COLLATE is not supported",
            "CREATE EXTERNAL TABLE with DEFAULT COLLATE is not supported",
        ],
    },
    ColumnDefaultValue => "COLUMN_DEFAULT_VALUE" {
        in_maximum: true,
        note: "BigQuery documents DEFAULT column values in CREATE TABLE, and BigQuery-verified: \
               `ALTER TABLE <real table> ALTER COLUMN c_int64 SET DEFAULT 5` dry-runs clean where \
               resolver_alter_stmt.cc:462-465 refuses it with the feature off",
        gate_errors: &["Column DEFAULT value is not supported."],
        analyzer_gate_errors: &["Column default value is not supported"],
    },
    ColumnListSpec => "COLUMN_LIST_SPEC" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT CAST(NULL AS COLUMN_LIST_SPEC)` dry-runs as `Type not \
               found: COLUMN_LIST_SPEC at [1:21]`, which is TYPE_COLUMN_LIST_SPEC's \
               type_feature closed (simple_type.cc:136-137, :223-225). The feature's upstream \
               value is 176 and options.proto:984-987 marks it in_development, so it is excluded \
               from MAXIMUM too. The `**` unpack gate is BigQuery's too, measured on \
               bigquerytest-503519 on 2026-11-07: `SELECT **COLUMNS(['a', nosuch]) FROM (SELECT 1 \
               AS a)` answers `COLUMN_LIST_SPEC feature is not enabled at [1:8]` before the \
               operand resolves, as do pipe SELECT, EXTEND, AGGREGATE and WINDOW items, though \
               pipe AGGREGATE and WINDOW first refuse an earlier item without the call they \
               require (2026-11-08: `FROM (SELECT 1 AS a) |> AGGREGATE a, **COLUMNS(['a']) GROUP \
               BY a` answers `Pipe AGGREGATE cannot include non-aggregate expressions at \
               [1:35]`); `SELECT * EXCEPT (a, a, **COLUMNS(['b'])) FROM (SELECT 1 AS a, 2 AS b, 3 \
               AS c)` answers `Unpack expression is not supported at [1:24]` before the \
               duplicate, and `FROM (SELECT 1 AS a, 2 AS b) |> DROP **COLUMNS(['a']), a, a` the \
               same sentence at [1:38]. GROUP BY refuses in item order (2026-11-08: `SELECT a \
               FROM (SELECT 1 AS a) GROUP BY **COLUMNS(['a']), nosuch` answers `Unpack expression \
               is not supported at [1:40]`), and a grouping set with its own sentence (`GROUP BY \
               ROLLUP(**COLUMNS(['a']), nosuch)` answers `Unpack expression is not supported in \
               GROUPING SETS, ROLLUP, or CUBE at [1:47]`)",
        analyzer_gate_errors: &[
            "COLUMN_LIST_SPEC feature is not enabled",
            "Unpack expression is not supported",
            "Unpack expression is not supported in GROUPING SETS, ROLLUP, or CUBE",
        ],
    },
    ConcatMixedTypes => "CONCAT_MIXED_TYPES" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CONCAT('a', 1)` dry-runs clean. The feature adds a \
               coercion callback to CONCAT's and `||`'s argument options rather than a signature \
               (builtin_function_internal_3.cc:147-157, :1113-1117), so with it off the call is \
               a signature mismatch. options.proto:1204 is a plain VERSION_1_3 feature. \
               concat.test's feature-off `SELECT 'abc' || 2` dry-runs clean (2026-11-08)",
        analyzer_gate_errors: &["No matching signature for operator ||\n  \
             Argument types: STRING, INT64\n  \
             Signature: STRING || ([STRING, ...])\n    \
             Argument 2: Unable to coerce type INT64 to expected type STRING\n  \
             Signature: BYTES || ([BYTES, ...])\n    \
             Argument 1: Unable to coerce type STRING to expected type BYTES\n  \
             Signature: (ARRAY<T1>) || ([ARRAY<T1>, ...])\n    \
             Argument 1: expected array type but found STRING"],
    },
    CorrelatedWithOnSubquery => "CORRELATED_WITH_ON_SUBQUERY" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT (WITH q AS (SELECT t.c_int64 AS x) SELECT \
               SUM(x) FROM q) FROM <real table> t` dry-runs to `Unrecognized name: t at [1:27]`, \
               while the same shape with an uncorrelated body — `(WITH q AS (SELECT 1 AS x) \
               SELECT SUM(x) FROM q)` — is accepted outright, so it is the correlated reference \
               and not the WITH-in-a-subquery that is refused. options.proto:2189-2195 declares \
               the feature in_development with the comment `TODO: Implement feature under this \
               flag`, and `FEATURE_CORRELATED_WITH_ON_SUBQUERY` appears nowhere else in the \
               checkout — so upstream has not implemented it either and the flip could not move \
               a recording in any case (2026-08-10)",
    },
    Corresponding => "CORRESPONDING" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 AS a UNION ALL CORRESPONDING SELECT 2 AS a` dry-runs \
               clean, so `IsBasicCorrespondingEnabled` (resolver_query.cc:10725) is satisfied and \
               the gate at :11607 is open; BigQuery documents CORRESPONDING on its set operators. \
               options.proto:1627 is a plain VERSION_1_4 feature",
        analyzer_gate_errors: &["CORRESPONDING for set operations is not supported"],
    },
    CorrespondingFull => "CORRESPONDING_FULL" {
        in_maximum: true,
        note: "BigQuery-verified (2026-07-30): `SELECT 1 AS a UNION ALL CORRESPONDING BY (a) \
               SELECT 2 AS a` and `… UNION ALL STRICT CORRESPONDING …` both dry-run clean, which \
               is the resolver_query.cc:11608 gate open; so do `… LEFT UNION ALL CORRESPONDING …`, \
               `FULL`, `OUTER`, `FULL OUTER`, `LEFT OUTER` and `INNER`, which is the :11640 \
               propagation-mode gate open. options.proto:1655 is a plain VERSION_1_4 feature",
        analyzer_gate_errors: &[
            "CORRESPONDING BY for set operations is not supported",
            "BY NAME for set operations is not supported",
            "BY NAME ON for set operations is not supported",
            "Column propagation mode (INNER) for set operations is not supported",
            "Column propagation mode (FULL) for set operations is not supported",
            "Column propagation mode (LEFT) for set operations is not supported",
            "Column propagation mode (STRICT) for set operations is not supported",
        ],
    },
    CreateFunctionLanguageWithConnection => "CREATE_FUNCTION_LANGUAGE_WITH_CONNECTION" {
        in_maximum: true,
        note: "BigQuery-verified: CREATE FUNCTION sq_scratch.f() RETURNS INT64 \
               LANGUAGE js WITH CONNECTION `us.myconn` AS 'return 1;' dry-runs \
               past the parser to 'Not found: Connection myconn', so the second \
               arm's gate in `remote_with_connection_clause` \
               (`googlesql.tm:2429`) is open; BigQuery also documents it",
        gate_errors: &["WITH CONNECTION clause is not supported"],
    },
    CreateAggregateFunction => "CREATE_AGGREGATE_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE AGGREGATE FUNCTION sq_scratch.sweep_aggf(x INT64) AS \
               (SUM(x))` dry-runs clean, as does the temp JavaScript form `CREATE TEMP \
               AGGREGATE FUNCTION aggf(x INT64, y INT64 NOT AGGREGATE) RETURNS INT64 LANGUAGE \
               js AS \"return 1;\"; SELECT aggf(1, 2)` (whose only complaint is about the \
               *call* site, `Aggregate function aggf not allowed in SELECT without FROM clause \
               at [1:118]` — a bare CREATE TEMP FUNCTION short-circuits with `CREATE TEMPORARY \
               FUNCTION statements must be followed by an actual query.` and measures nothing), \
               so the gate at resolver_stmt.cc:5123 (`Aggregate functions are not supported`) \
               is open. The same feature is what makes NOT AGGREGATE legal: on a plain CREATE \
               FUNCTION the service answers `Parameters can only be marked NOT AGGREGATE in \
               functions created with CREATE AGGREGATE FUNCTION`. options.proto:197 is a bare \
               declaration, so MAXIMUM includes it (dry runs 2026-08-01)",
        analyzer_gate_errors: &["Aggregate functions are not supported"],
    },
    CreateExternalTableWithConnection => "CREATE_EXTERNAL_TABLE_WITH_CONNECTION" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE OR REPLACE EXTERNAL TABLE sq_scratch.et WITH \
               CONNECTION sq_scratch.c OPTIONS(format='CSV', uris=['gs://bucket/y.csv'])` \
               dry-runs past the resolver to the catalog's own `Not found: Connection c`, so \
               the gate at resolver_stmt.cc:3937 (`WITH CONNECTION clause is unsupported for \
               CREATE EXTERNAL TABLE`) is open. options.proto:618 is a bare declaration \
               (dry run 2026-08-02)",
        analyzer_gate_errors: &["WITH CONNECTION clause is unsupported for CREATE EXTERNAL TABLE"],
    },
    CreateExternalTableWithPartitionColumns => "CREATE_EXTERNAL_TABLE_WITH_PARTITION_COLUMNS" {
        in_maximum: false,
        note: "BigQuery-verified: `CREATE OR REPLACE EXTERNAL TABLE sq_scratch.et WITH \
               PARTITION COLUMNS (y INT64) OPTIONS(format='CSV', uris=['gs://bucket/y.csv'], \
               hive_partition_uri_prefix='gs://bucket/')` is accepted outright, and the \
               bare-clause form is too, so the gate at resolver_stmt.cc:3921 (`WITH PARTITION \
               COLUMNS clause is unsupported for CREATE EXTERNAL TABLE`) is open — the \
               partition columns are resolved rather than skipped, since `(y INT64 NOT NULL)` \
               answers the resolver's `column attributes are unsupported for columns in WITH \
               PARTITION COLUMNS clause at [1:82]`. options.proto:541-542 marks it \
               in_development, so MAXIMUM excludes it even though the service ships it \
               (dry runs 2026-08-02)",
        analyzer_gate_errors: &[
            "WITH PARTITION COLUMNS clause is unsupported for CREATE EXTERNAL TABLE",
        ],
    },
    CreateExternalTableWithTableElementList => "CREATE_EXTERNAL_TABLE_WITH_TABLE_ELEMENT_LIST" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE OR REPLACE EXTERNAL TABLE sq_scratch.et (x INT64) \
               OPTIONS(format='CSV', uris=['gs://bucket/y.csv'])` is accepted outright, so the \
               gate at resolver_stmt.cc:3752 (`CREATE EXTERNAL TABLE with column definition \
               list is unsupported`) is open; the columns are resolved rather than skipped, \
               since `(x INT64, x STRING)` answers `Duplicate column name x in CREATE EXTERNAL \
               TABLE at [1:58]`. options.proto:456 is a bare declaration (dry runs 2026-08-02)",
        analyzer_gate_errors: &["CREATE EXTERNAL TABLE with column definition list is unsupported"],
    },
    CreateIndexPartitionBy => "CREATE_INDEX_PARTITION_BY" {
        in_maximum: false,
        note: "BigQuery-verified: `CREATE SEARCH INDEX i ON <real table>(c_string) PARTITION BY \
               c_date` dry-runs to `PARTITION BY is not supported for CREATE SEARCH INDEX. at \
               [1:58]`, which is resolver_stmt.cc:3207-3209 — the *non-vector-index* check, \
               reached only once the feature gate three lines above it (:3202, `CREATE INDEX \
               with PARTITION BY is not supported.`) has passed. The vector spelling confirms \
               it from the other side: `CREATE VECTOR INDEX ... PARTITION BY c_date \
               OPTIONS(index_type = \'IVF\', ...)` answers BigQuery's own unpositioned \
               `Partition by clause is not supported for IVF index type.`, past both. \
               options.proto:859-860 marks it in_development, so MAXIMUM excludes it \
               (2026-08-10)",
        analyzer_gate_errors: &["CREATE INDEX with PARTITION BY is not supported."],
    },
    CreateLiveTable => "CREATE_LIVE_TABLE" {
        in_maximum: false,
        note: "in_development (options.proto:2130), so excluded from MAXIMUM; the grammar \
               is ungated, so CREATE LIVE TABLE parses and the analyzer rejects it \
               (resolver_stmt.cc:4746)",
        analyzer_gate_errors: &["CREATE LIVE TABLE is not supported"],
    },
    CreateLocalityGroup => "CREATE_LOCALITY_GROUP" {
        in_maximum: false,
        note: "in_development (options.proto:743), so excluded from MAXIMUM; \
               locality groups are a Spanner concept",
        gate_errors: &["CREATE LOCALITY GROUP is not supported"],
    },
    CreateMaterializedViewAsReplicaOf => "CREATE_MATERIALIZED_VIEW_AS_REPLICA_OF" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE MATERIALIZED VIEW sq_scratch.mv AS REPLICA OF \
               sq_scratch.no_such_table_xyz` answers `Not found: Table \
               bigquerytest-503519:sq_scratch.no_such_table_xyz was not found in location US`, so \
               the replica source is resolved as a table scan and the gate at \
               resolver_stmt.cc:531 (`CREATE MATERIALIZED VIEW AS REPLICA OF is not supported`) \
               is open. Over an existing table the service answers an internal error \
               (`Error: 4915661`), which is evidence of nothing (dry runs 2026-08-02)",
        analyzer_gate_errors: &["CREATE MATERIALIZED VIEW AS REPLICA OF is not supported"],
    },
    CreateMaterializedViewClusterBy => "CREATE_MATERIALIZED_VIEW_CLUSTER_BY" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE MATERIALIZED VIEW sq_scratch.mv CLUSTER BY c_int64 AS \
               SELECT c_date, c_int64 FROM sq_scratch.sweep` dry-runs clean, and clustering \
               shapes the service refuses answer its own sentences (`CLUSTER BY columns may only \
               have simple types, but column c_arr_int64 has type ARRAY<INT64>`) rather than the \
               gate at resolver_stmt.cc:4861 (`CREATE MATERIALIZED VIEW with CLUSTER BY is \
               unsupported`), so the gate is open (dry runs 2026-08-02)",
        analyzer_gate_errors: &["CREATE MATERIALIZED VIEW with CLUSTER BY is unsupported"],
    },
    CreateMaterializedViewPartitionBy => "CREATE_MATERIALIZED_VIEW_PARTITION_BY" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE MATERIALIZED VIEW sq_scratch.mv PARTITION BY c_date AS \
               SELECT c_date, c_int64 FROM sq_scratch.sweep` reaches the service's own \
               `Partitioned incremental materialized view must be created on top of partitioned \
               managed storage base table.`, and `PARTITION BY c_float64` answers the resolver's \
               positioned `PARTITION BY expression may not be a floating point type at [1:53]`, \
               so the expression is resolved and the gate at resolver_stmt.cc:4848 (`CREATE \
               MATERIALIZED VIEW with PARTITION BY is unsupported`) is open (dry runs 2026-08-02)",
        analyzer_gate_errors: &["CREATE MATERIALIZED VIEW with PARTITION BY is unsupported"],
    },
    CreateModelWithAliasedQueryList => "CREATE_MODEL_WITH_ALIASED_QUERY_LIST" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE OR REPLACE MODEL sq_scratch.m \
               OPTIONS(model_type='ARIMA_PLUS') AS (training_data AS (SELECT 1 AS x), \
               custom_holiday AS (SELECT 2 AS y))` dry-runs past the resolver to BQML's own \
               `Model option TIME_SERIES_DATA_COL must be specified for ARIMA_PLUS models.`, \
               so the gate at resolver_stmt.cc:3421 (`Aliased query list is not supported yet`) \
               is open; each alias is resolved, since a name BQML does not know answers \
               `Invalid query alias: d.`. options.proto:1618-1619 is a VERSION_1_4 declaration \
               (dry runs 2026-08-02)",
        analyzer_gate_errors: &["Aliased query list is not supported yet"],
    },
    CreateSnapshotTable => "CREATE_SNAPSHOT_TABLE" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE SNAPSHOT TABLE <real dataset>.zz_snap CLONE <real \
               table>` dry-runs clean, so the statement kind resolves; BigQuery documents \
               CREATE SNAPSHOT TABLE. options.proto:603 is a bare declaration with neither \
               in_development nor ideally_enabled=false (2026-08-10)",
    },
    CreateTableAsSelectColumnList => "CREATE_TABLE_AS_SELECT_COLUMN_LIST" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x FLOAT64) AS SELECT 1.0 AS y` \
               dry-runs clean, so the gate at resolver_stmt.cc:4027/3745 ('… with column \
               definition list is unsupported') is open; BigQuery's CREATE TABLE grammar shows \
               the column list beside AS query_statement. options.proto:252 is a bare declaration",
    },
    CreateTableClone => "CREATE_TABLE_CLONE" {
        in_maximum: false,
        note: "BigQuery-verified: `CREATE TABLE sq_scratch.lcc_t2 CLONE sq_scratch.lcc_src` \
               dry-runs clean, so the gate at resolver_stmt.cc:4044 ('CREATE TABLE CLONE is not \
               supported') is open, and the resolver's own combination gates answer beyond it — \
               `(x INT64) CLONE …` gives `CREATE TABLE CLONE cannot define column list at \
               [1:32]` and `… CLONE … PARTITION BY d` gives `CREATE TABLE CLONE cannot be used \
               together with PARTITION BY at [1:57]`. Run for real it copies the source's rows \
               and its whole schema, and `INFORMATION_SCHEMA.TABLES.table_type` reads `CLONE` \
               rather than `BASE TABLE`. options.proto:589-590 still marks it in_development, so \
               MAXIMUM excludes it even though the service has it (dry runs and real runs \
               2026-08-10)",
        analyzer_gate_errors: &["CREATE TABLE CLONE is not supported"],
    },
    CreateTableClusterBy => "CREATE_TABLE_CLUSTER_BY" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x INT64) CLUSTER BY x` dry-runs \
               clean, so the gate at resolver_stmt.cc:4074 ('… with CLUSTER BY is unsupported') \
               is open; clustered tables are GA. options.proto:219 is a bare declaration",
    },
    CreateTableCopy => "CREATE_TABLE_COPY" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE sq_scratch.lcc_t3 COPY sq_scratch.lcc_src` \
               dry-runs clean, so the gate at resolver_stmt.cc:4050 ('CREATE TABLE COPY is not \
               supported') is open. It differs from CLONE in exactly two measured ways: the \
               resulting table's `table_type` is `BASE TABLE`, and a view source is refused with \
               `Allowed types: [TABLE]` where CLONE says `[TABLE, SNAPSHOT]`. options.proto:623 \
               is a bare declaration (dry runs and real runs 2026-08-10)",
        analyzer_gate_errors: &["CREATE TABLE COPY is not supported"],
    },
    CreateTableFieldAnnotations => "CREATE_TABLE_FIELD_ANNOTATIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (s STRUCT<a INT64 NOT NULL>)` \
               dry-runs clean, so nested annotations resolve — with the feature off \
               resolver_stmt.cc:2090 passes a null annotations out-parameter and :2074 answers \
               'Nested column attributes are unsupported'. options.proto:246 is a bare declaration",
    },
    CreateTableFunction => "CREATE_TABLE_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE FUNCTION sq_scratch.no_such_tf_xyz(a INT64) AS \
               SELECT a AS x` dry-runs clean, as do the no-parameter, `t ANY TABLE`, `t \
               TABLE<x INT64>`, `RETURNS TABLE<x INT64>` and `CREATE OR REPLACE` spellings, so \
               the gate at resolver_stmt.cc:5538 ('Creating table-valued functions is not \
               supported') is open; `DROP TABLE FUNCTION sq_scratch.no_such_tf_xyz` answers \
               `Not found: Routine …`, so resolver_stmt.cc:7862's twin gate is open too. Two \
               spellings the same feature does NOT reach: `CREATE TEMP TABLE FUNCTION \
               tf_tmp_xyz(a INT64) AS SELECT a AS x` answers the UNPOSITIONED `CREATE \
               TEMPORARY TABLE FUNCTION statements are not currently supported.`, which is \
               BigQuery's post-resolver layer rather than this gate, and `(m ANY MODEL)` / \
               `(c ANY CONNECTION)` / `(g ANY GRAPH)` are refused in the grammar with `Syntax \
               error: unexpected ANY template type at [1:55]`. options.proto:201 is a bare \
               declaration, so the annotations do not settle it and the service does \
               (dry runs 2026-07-31)",
        analyzer_gate_errors: &[
            "Creating table-valued functions is not supported",
            "Dropping table-valued functions is not supported",
        ],
    },
    CreateTableLike => "CREATE_TABLE_LIKE" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE sq_scratch.lcc_t1 LIKE sq_scratch.lcc_src` \
               dry-runs clean, so the gate at resolver_stmt.cc:4038 ('CREATE TABLE LIKE is not \
               supported') is open, while `CREATE EXTERNAL TABLE … LIKE …` still answers \
               resolver_stmt.cc's own `CREATE EXTERNAL TABLE LIKE is not supported at [1:46]`, \
               which is a separate gate this feature does not reach. Run for real it copies the \
               source's columns, their NOT NULL modes and descriptions, its PRIMARY KEY, \
               PARTITION BY, CLUSTER BY, description and labels, and none of its rows. \
               options.proto:567 is a bare declaration (dry runs and real runs 2026-08-10)",
        analyzer_gate_errors: &["CREATE TABLE LIKE is not supported"],
    },
    CreateTableNotNull => "CREATE_TABLE_NOT_NULL" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x INT64 NOT NULL)` dry-runs \
               clean, so the gate at resolver_stmt.cc:1429 ('NOT NULL constraint is unsupported') \
               is open; BigQuery documents the NOT NULL column constraint. options.proto:227 is a \
               bare declaration",
        analyzer_gate_errors: &["NOT NULL constraint is unsupported"],
    },
    CreateTableWithConnection => "CREATE_TABLE_WITH_CONNECTION" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE OR REPLACE TABLE sq_scratch.ct_conn (x INT64) WITH \
               CONNECTION sq_scratch.c OPTIONS(description='d')` dry-runs past the resolver to \
               the service's own `BigLake config must have storage_uri specified when specifying \
               managed_table_type='BIGLAKE' or WITH CONNECTION clause.`, so the gate at \
               resolver_stmt.cc:3944 (`WITH CONNECTION clause is unsupported for CREATE TABLE`) \
               is open. options.proto:724 is a bare declaration (dry run 2026-08-02)",
        analyzer_gate_errors: &["WITH CONNECTION clause is unsupported for CREATE TABLE"],
    },
    CreateTempGenericDdl => "CREATE_TEMP_GENERIC_DDL" {
        in_maximum: false,
        note: "BigQuery-verified as closed, measured 2026-09-26 through scripts/bq_oracle.py: \
               `CREATE TEMP RESERVATION myProject.myReservation` and `CREATE TEMPORARY \
               RESERVATION <region path>` dry-run as `CREATE TEMP RESERVATION is not supported \
               at [1:1]`, the refusal resolver_stmt.cc:8548-8553 raises with the feature off, \
               and CAPACITY, ASSIGNMENT and RESERVATION_GROUP answer the same sentence with \
               their own type. On 2026-07-27 the service still refused the scope as a syntax \
               error at the type word. Offline cases live in smallquery's spectests \
               statements/data-definition-language/administrative-ddl.yml. \
               options.proto:961-963 marks it in_development, so MAXIMUM leaves it out too",
        analyzer_gate_errors: &["CREATE TEMP RESERVATION is not supported"],
    },
    CreateViewWithColumnList => "CREATE_VIEW_WITH_COLUMN_LIST" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE VIEW <real dataset>.v (col) AS SELECT 1 AS a` dry-runs \
               clean, so the gate at resolver_stmt.cc:4712 ('CREATE VIEW with explicit column \
               list is not supported') is open; BigQuery documents the view column list. \
               options.proto:572 is a bare declaration. The materialized form reaches the same \
               open gate and is then refused by BigQuery's own unpositioned `Explicit column \
               lists not supported for MATERIALIZED VIEW` (dry run 2026-08-02)",
        analyzer_gate_errors: &[
            "CREATE VIEW with explicit column list is not supported",
            "CREATE MATERIALIZED VIEW with explicit column list is not supported",
            "CREATE APPROX VIEW with explicit column list is not supported",
        ],
    },
    CreateTablePartitionBy => "CREATE_TABLE_PARTITION_BY" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x DATE) PARTITION BY x` \
               dry-runs clean while `(x INT64) PARTITION BY x` answers BigQuery's own \
               partition-expression message, so the gate at resolver_stmt.cc:4069 ('… with \
               PARTITION BY is unsupported') is open. options.proto:215 is a bare declaration",
    },
    DateArithmetics => "DATE_ARITHMETICS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT DATE \'2020-01-01\' + 1` dry-runs clean. \
               `date_arithmetics_options` (builtin_function_internal_2.cc:1364-1366) is an \
               AddRequiredLanguageFeature for this feature carried by exactly three signatures \
               and nothing else — FN_ADD_DATE_INT64 and FN_ADD_INT64_DATE on `$add` (:1397-1404) \
               and FN_SUBTRACT_DATE_INT64 on `$subtract` (:1451-1454) — and the feature name \
               reaches no resolver site, so with it off the call is a signature mismatch rather \
               than a fixed gate sentence. options.proto:1261-1262 is a plain VERSION_1_3 \
               feature with neither in_development nor ideally_enabled=false, so the annotations \
               are silent",
    },
    DateTimeConstructors => "DATE_TIME_CONSTRUCTORS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT DATE(DATE \'2020-01-01\')` and \
               `SELECT TIME(TIME \'00:00:00\')` both dry-run clean, and FN_DATE_FROM_DATE / \
               FN_TIME_FROM_TIME carry AddRequiredLanguageFeature for this feature and nothing \
               else does (builtin_function_internal_2.cc:310-331 and :430-457). \
               options.proto:1256-1257 is a plain VERSION_1_3 feature with neither in_development nor \
               ideally_enabled=false, so the annotations are silent",
    },
    DecimalAlias => "DECIMAL_ALIAS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(1 AS DECIMAL)` and `SELECT CAST(1 AS BIGDECIMAL)` \
               both dry-run clean, so the alias_feature check at simple_type.cc:537-540 is open; \
               BigQuery's data-types page lists DECIMAL and BIGDECIMAL as the aliases of NUMERIC \
               and BIGNUMERIC. options.proto:1224 is a plain VERSION_1_3 feature. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted the two-line casts \
               opening `select cast(\"1e-38\" as BIGDECIMAL),` and `select \
               cast(\"99999999999999999999999999999.999999999\" as DECIMAL),`",
        analyzer_gate_errors: &[
            "Type not found: DECIMAL",
            "Type not found: BIGDECIMAL",
        ],
    },
    DeclarativeTypeFramework => "DECLARATIVE_TYPE_FRAMEWORK" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT CAST(NULL AS VECTOR)` dry-runs to `Type not \
               found: VECTOR at [1:21]`, and VECTOR is the declarative type \
               declarative_type.cc:233 makes findable only with this feature on \
               (builtin_function_vector.cc:42 reads the same flag). The parameterised spelling \
               does not even parse — `CAST(NULL AS VECTOR<FLOAT32>)` answers `Syntax error: \
               Expected \")\" or keyword FORMAT but got \"<\" at [1:27]`. options.proto:965-966 \
               marks it in_development (2026-08-10)",
    },
    DifferentialPrivacy => "DIFFERENTIAL_PRIVACY" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT WITH DIFFERENTIAL_PRIVACY \
               OPTIONS(epsilon=1.0, delta=1e-5, max_groups_contributed=1, \
               privacy_unit_column=uid) COUNT(*) FROM UNNEST([STRUCT(1 AS uid)])` dry-runs \
               clean, proving both the SELECT modifier and contextual COUNT registration are \
               enabled; options.proto:315 marks the upstream feature in-development",
    },
    DifferentialPrivacyMaxRowsContributed => "DIFFERENTIAL_PRIVACY_MAX_ROWS_CONTRIBUTED" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT WITH DIFFERENTIAL_PRIVACY \
               OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=c_int64, \
               max_rows_contributed=1) COUNT(*) FROM <real table>` dry-runs to \
               `max_rows_contributed is not supported at [1:41]`, word for word \
               resolver.cc:1348-1353 with the feature off, while the same statement spelled \
               `max_groups_contributed=1` is accepted outright — so it is this option and not \
               the DIFFERENTIAL_PRIVACY surface around it. options.proto:327-328 marks it \
               in_development (2026-08-10)",
        analyzer_gate_errors: &["max_rows_contributed is not supported"],
    },
    DifferentialPrivacyPerAggregationBudget => "DIFFERENTIAL_PRIVACY_PER_AGGREGATION_BUDGET" {
        in_maximum: false,
        note: "BigQuery-verified: a named `epsilon=>0.5` on DP `COUNT(*)` is rejected as \
               absent from the sole registered signature (dry run, 2026-07-30); \
               options.proto:357 marks the upstream feature in development",
    },
    DifferentialPrivacyPublicGroups => "DIFFERENTIAL_PRIVACY_PUBLIC_GROUPS" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT WITH DIFFERENTIAL_PRIVACY \
               OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=c_int64, \
               group_selection_strategy=PUBLIC_GROUPS) COUNT(*) FROM <real table>` dry-runs to \
               `Differential privacy option group_selection_strategy PUBLIC_GROUPS has not been \
               enabled at [1:96]`, which is anonymization_helper.cc:3184-3188 verbatim (the \
               prefix is that file's own kGroupSelectionErrorPrefix at :3309-3310) in the \
               branch taken only with this feature off. The same statement without the option \
               is accepted outright. options.proto:332-333 marks it in_development \
               (2026-08-10)",
        analyzer_gate_errors: &[
            "Differential privacy option group_selection_strategy PUBLIC_GROUPS has not been \
             enabled",
        ],
    },
    DifferentialPrivacyReportFunctions => "DIFFERENTIAL_PRIVACY_REPORT_FUNCTIONS" {
        in_maximum: false,
        note: "BigQuery-verified: a named `report_format=>'JSON'` on DP `COUNT(*)` is rejected \
               as absent from its signature, and `WITH REPORT` is independently rejected for \
               COUNT (dry runs, 2026-07-30); options.proto:318 marks the upstream feature in \
               development",
    },
    DisableAiIf => "DISABLE_AI_IF" {
        in_maximum: false,
        note: "BigQuery-verified as off: `SELECT AI.IF(\'x\', connection_id => \'c\')` dry-runs \
               to `Connection name should conform to the pattern: \
               projects/{project_id=*}/locations/{location_id=*}/connections/{connection_id=*}` \
               — the function resolved and its connection argument was validated, which cannot \
               happen unless AI.IF is in the catalog (measured 2026-08-10, when upstream still \
               gated it behind FEATURE_AI_IF). GoogleSQL 289c4bc6 made AI.IF default-on and \
               replaced FEATURE_AI_IF with this opt-out: GetAIFunctions registers nothing at \
               all when it is on (builtin_function_ai.cc:188-190), so a catalog holding AI.IF \
               is a configuration leaving this off. options.proto:982-988 marks it \
               ideally_enabled=false — upstream\'s own comment says the flag is for engines \
               whose catalogs already name AI.IF, and BigQuery is not one of them, so MAXIMUM \
               leaves it out too",
    },
    DisableArrayMinAndMax => "DISABLE_ARRAY_MIN_AND_MAX" {
        in_maximum: false,
        note: "BigQuery-verified as on, measured 2026-11-07: `SELECT ARRAY_MIN([3.5, 7])` \
               dry-runs to `Function not found: ARRAY_MIN at [1:8]`, `SELECT array_min([3.5, \
               7])` to `Function not found: array_min at [1:8]` and `SELECT ARRAY_MAX([1])` to \
               `Function not found: ARRAY_MAX at [1:8]`. builtin_function_array.cc:429-490 \
               registers array_min and array_max only while this feature is off, so a catalog \
               without them is a configuration with it on. The refusal comes before the call's \
               own arguments: `SELECT ARRAY_MIN([[1]])` answers `Function not found` rather than \
               the nested-array refusal, and `SELECT SAFE.ARRAY_MIN([1])` the same sentence. \
               options.proto:682-686 marks it ideally_enabled=false, upstream's comment calling \
               it a way to turn the functions off, so MAXIMUM leaves it out",
        names_bigquery_lacks: &[
            "Function not found: ARRAY_MIN",
            "Function not found: ARRAY_MAX",
        ],
    },
    DisableFloat32 => "DISABLE_FLOAT32" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT CAST(1 AS FLOAT32)` dry-runs as `Type not found: \
               FLOAT32 at [1:18]`, which is TYPE_FLOAT's disabling_type_feature engaged \
               (simple_type.cc:197-199, :532-535). Annotated in_development and \
               ideally_enabled=false (options.proto:1761-1765) all the same — upstream's own \
               comment says it expects engines to keep FLOAT32, and BigQuery is not one of them",
    },
    DisableOuterJoinArray => "DISABLE_OUTER_JOIN_ARRAY" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT 1 FROM UNNEST([1]) a RIGHT JOIN UNNEST([2]) b ON TRUE` \
               dry-runs as `Array scan is not allowed with RIGHT JOIN: UNNEST expression at \
               [1:40]` and the FULL spelling as its FULL twin — which is resolver_query.cc:15333 \
               engaged, a branch reachable only with this feature on. Annotated \
               ideally_enabled=false (options.proto:730-731) all the same, upstream's own comment \
               calling it a fallback engines may want rather than a shape they must reject",
    },
    DmlReturning => "DML_RETURNING" {
        in_maximum: true,
        note: "BigQuery-verified: `DELETE FROM <t> WHERE true THEN RETURN *` dry-runs to `THEN \
               RETURN is not supported at [1:58]`, `… THEN RETURN WITH ACTION *` to the same \
               sentence at the same position (WITH ACTION does not move it), and `UPDATE <t> SET \
               a = 1 WHERE true THEN RETURN a` to it at [1:63] — the analyzer's own gate \
               (resolver_dml.cc:215, :820, :2521) with the feature off, the three baselines \
               without the clause all validating. BigQuery's DML reference gives the full syntax \
               of INSERT, UPDATE, DELETE and MERGE and no returning clause appears in any of the \
               four; `THEN RETURN` is Cloud Spanner's. options.proto:1314-1316 is a plain \
               VERSION_1_3 feature with neither in_development nor ideally_enabled=false, so the \
               annotations are silent",
        analyzer_gate_errors: &["THEN RETURN is not supported"],
    },
    DmlUpdateWithJoin => "DML_UPDATE_WITH_JOIN" {
        in_maximum: true,
        note: "BigQuery-verified: over `va_t (a INT64, b INT64)` and `va_s (a INT64, b INT64)`, \
               `UPDATE <t> AS x SET x.a = 1 FROM <s> AS y WHERE x.a = y.a` dry-runs clean, and \
               that statement is exactly what resolver_dml.cc:2406 answers `Update with joins \
               not supported` to when the feature is off — so the gate is open. BigQuery's DML \
               reference agrees, giving UPDATE the form `UPDATE … SET … [FROM from_clause] WHERE \
               …`. options.proto:190 is a bare declaration",
    },
    EnableAlterArrayOptions => "ENABLE_ALTER_ARRAY_OPTIONS" {
        in_maximum: false,
        note: "BigQuery says `Expected \"+=\" or \"-=\" or \"=\" but got \")\"` for \
               ALTER TABLE t SET OPTIONS(a), and accepts OPTIONS(a += [1]) — and those \
               two tokens are in the expected set only when the feature is on \
               (parser_internal.cc:311-316). Annotated in_development and \
               ideally_enabled=false (options.proto:748) all the same, which is why the \
               annotation is a prior and the service is the evidence",
    },
    EnableEditDistanceBytes => "ENABLE_EDIT_DISTANCE_BYTES" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT EDIT_DISTANCE(b\'ab\', b\'cd\')` dry-runs clean, and only \
               this feature registers that pair — builtin_function_internal_3.cc:471-483 pushes \
               the FN_EDIT_DISTANCE_BYTES signature onto `edit_distance_signature` behind it, \
               leaving the STRING pair at :460-470 as the whole function with it off, so the \
               feature-off answer is a signature mismatch rather than a fixed gate sentence. \
               options.proto:1737-1742 still marks it in_development, so MAXIMUM excludes it \
               even though the BigQuery service ships it",
    },
    EnableMeasures => "ENABLE_MEASURES" {
        in_maximum: true,
        note: "BigQuery-verified, and verified **inhabited** — the second half being the one \
               that decides it, since a feature no statement can produce a value for would be as \
               good as absent. `SELECT AGG(1)` dry-runs to `No matching signature for aggregate \
               function AGG / Argument types: INT64 / Signature: AGG(MEASURE<T1>) / Argument 1: \
               expected MEASURE<T1>, found INT64 at [1:8]`, so the one signature \
               builtin_function_measure.cc:33-55 registers behind \
               `.AddRequiredLanguageFeature(FEATURE_ENABLE_MEASURES)` at :42 is in the catalog; \
               that alone is a fact about the *catalog*, not about what a user can call. The \
               value comes from a **property graph**, which is the only surface BigQuery gives \
               it. Measured by really creating `CREATE OR REPLACE PROPERTY GRAPH sq_scratch.mg \
               NODE TABLES (sq_scratch.sweep KEY(c_int64) PROPERTIES(c_int64, \
               MEASURE(SUM(c_int64)) AS total, MEASURE(COUNT(c_int64)) AS cnt))` and dry-running \
               against it: `SELECT AGG(sweep_total) FROM GRAPH_EXPAND(\"sq_scratch.mg\")` is \
               accepted outright, as are `AGG(sweep_cnt)`, `AGG(sweep_total) + 1`, `SELECT \
               sweep_c_int64, AGG(sweep_total) … GROUP BY sweep_c_int64` and `FROM \
               GRAPH_EXPAND(…) |> AGGREGATE AGG(sweep_total) AS t`. The service names the type on \
               the way past: `CAST(sweep_total AS INT64)` answers `Invalid cast from \
               MEASURE<INT64> to INT64 at [1:13]`, `SELECT sweep_total` and `SELECT *` answer \
               `Returning expressions of type MEASURE is not allowed at [1:1]`, `TYPEOF`, `SUM`, \
               `ARRAY_AGG` and `IS NULL` over it answer `MEASURE-typed arguments are only \
               permitted in the AGG function`. Re-measured on 2026-10-24: an explicit \
               `STRUCT(measure, 1 AS n).n` is accepted and executes, while returning that \
               STRUCT is rejected at statement output; `SELECT AS STRUCT measure` answers \
               `SELECT AS STRUCT cannot contain MEASURE at [1:8]`. Explicit arrays, array \
               subqueries, and generic function arguments also reject containers with measures. \
               **No written spelling of the type exists in any position, and the port must not \
               grow one.** `CAST(NULL AS MEASURE)`, `CREATE TABLE t (x INT64, m MEASURE)`, `ALTER \
               TABLE t ADD COLUMN m MEASURE` and `CREATE FUNCTION f() RETURNS MEASURE` all answer \
               `Type not found: MEASURE`; `MEASURE<…>` is a *parser* error wherever written \
               (`Syntax error: Expected \")\" or keyword FORMAT but got \"<\"` in a CAST, \
               `Expected \")\" or \",\" but got \"<\"` in a CREATE TABLE or CREATE EXTERNAL TABLE \
               column, `Expected \",\" or \">\" but got \"<\"` in a TVF `RETURNS TABLE<>`); no \
               table DDL attaches one to a column (`m INT64 MEASURE`, `m AGGREGATE INT64 AS \
               (SUM(x))` and `MEASURE m AS SUM(x)` are syntax errors, `OPTIONS(measure=…)`, \
               `OPTIONS(measures=…)` and `OPTIONS(measure_columns=…)` are `Unknown option`, \
               `ALTER TABLE t ADD MEASURE m AS SUM(c)` is `MEASURE is not a supported nested \
               object type at [1:34]`); `MEASURE(…)` outside a graph PROPERTIES list is `Function \
               not found: MEASURE`; and `tables.insert` with a field typed `MEASURE` is 400 \
               `Invalid value for type: MEASURE is not a valid value`, so the REST catalog is \
               shut too. GQL cannot reach a measure property either — `GRAPH sq_scratch.mg MATCH \
               (n) RETURN AGG(n.total)` answers `Property total is not exposed by element type \
               GRAPH_NODE(…)<c_int64 INT64>` — leaving `GRAPH_EXPAND` the only access path, which \
               is what BigQuery\'s own graph-measures page documents. So for this port a measure \
               column is a *catalog* question, as it is for upstream, whose corpus supplies one \
               the same way (the MeasureTable_* fixtures in measures.test; `MEASURE` appears \
               nowhere in googlesql.tm outside MATCH_RECOGNIZE\'s unrelated `MEASURES` keyword). \
               options.proto:1740 is a plain VERSION_1_4 feature. Pre-GA surface: BigQuery \
               banners its graph documentation Preview, so this verdict can be withdrawn in a way \
               a GA one cannot (all measured 2026-08-10)",
    },
    Encryption => "ENCRYPTION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT KEYS.NEW_KEYSET(\'AEAD_AES_GCM_256\')`, \
               `AEAD.ENCRYPT(...)`, `AEAD.DECRYPT_STRING(...)`, `KEYS.KEYSET_LENGTH(...)`, \
               `KEYS.ROTATE_KEYSET(...)` and `DETERMINISTIC_ENCRYPT(...)` all dry-run clean, \
               and `KEYS.ADD_KEY_FROM_RAW_BYTES(..., \'aes_cbc_pkcs\', ...)` answers the \
               argument check `Second argument (key type) in function \
               KEYS.ADD_KEY_FROM_RAW_BYTES must be one of \'AES_CBC_PKCS\', \'AES_GCM\', but is \
               \'aes_cbc_pkcs\' at [1:8]` — a constraint only a resolved call reaches. The \
               whole KEYS/AEAD family is registered under one \
               `FunctionOptions().AddRequiredLanguageFeature(FEATURE_ENCRYPTION)` at \
               builtin_function_internal_3.cc:3110. options.proto:291 is a bare declaration \
               (2026-08-10)",
    },
    EnforceConditionalEvaluation => "ENFORCE_CONDITIONAL_EVALUATION" {
        in_maximum: false,
        note: "BigQuery-verified as absent, measured 2026-10-20 through scripts/bq_oracle.py on \
               bigquerytest-503519. Under it upstream refuses a MATCH_RECOGNIZE inside a \
               side-effect scope (resolver_query.cc:13844-13849) and an aggregate inside one in \
               MEASURES (resolver_query.cc:13779-13792) with `Conditional evaluation is not \
               supported with MATCH_RECOGNIZE`. BigQuery dry-runs both corpus statements clean, \
               with the IF over a correlated MATCH_RECOGNIZE subquery in either syntax, its CASE \
               spelling, and COALESCE or CASE over MEASURES aggregates; executed, it evaluates the \
               subquery for the row IF or CASE discards and answers `division by zero: 1 / 0`. \
               Offline cases live in smallquery's spectests \
               query/match-recognize-name-scoping.yml. options.proto:1871-1874 marks it \
               in_development, so MAXIMUM excludes it too",
        analyzer_errors_it_raises: &["Conditional evaluation is not supported with MATCH_RECOGNIZE"],
    },
    EnforceMicrosModeInIntervalType => "ENFORCE_MICROS_MODE_IN_INTERVAL_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(INTERVAL '0:0:0.000000001' HOUR TO SECOND AS \
               STRING)` dry-runs clean, so nanosecond INTERVAL values are constructible and the \
               enforcement at resolver_expr.cc:12783-12786 is *not* engaged \
               (allow_nanos = TIMESTAMP_NANOS || !ENFORCE_MICROS_MODE). options.proto:821 is a \
               bare declaration, so the annotations are silent",
    },
    ExperimentalModules => "EXPERIMENTAL_MODULES" {
        in_maximum: true,
        note: "BigQuery-verified as absent, off the *wording* of a refusal rather than off the \
               refusal itself. `CREATE PUBLIC VIEW <real dataset>.v AS SELECT 1 AS a` dry-runs to \
               `CREATE VIEW with PUBLIC or PRIVATE modifiers is not supported at [1:1]`, and \
               resolver_stmt.cc:1396-1406 builds exactly that sentence from two facts: the \
               statement context is CONTEXT_DEFAULT, and the suffix is `not supported` rather \
               than `only supported inside modules` — the latter being what :1400-1402 prints \
               with this feature *on*. Every CREATE kind asked answers the same way (TABLE, \
               TABLE AS SELECT, FUNCTION, AGGREGATE FUNCTION, TABLE FUNCTION, EXTERNAL TABLE, \
               PROCEDURE, VIEW), and the module statements themselves are not analyzed at all: \
               `MODULE mymodule` and `IMPORT MODULE mymodule` answer `Statement not supported: \
               ModuleStatement` / `ImportStatement at [1:1]`. options.proto:2204-2212 is a bare \
               declaration, so MAXIMUM has it and the service does not (2026-08-10)",
        analyzer_gate_errors: &["only supported inside modules"],
    },
    ExtendedDateTimeSignatures => "EXTENDED_DATE_TIME_SIGNATURES" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT FORMAT_DATE(\'%Y\', DATETIME \'2020-01-01 \
               00:00:00\')` dry-runs clean, and format_date\'s DATETIME signature \
               (FN_FORMAT_DATETIME) is registered behind this feature alone \
               (builtin_function_internal_2.cc:1188-1204) — DATETIME does not coerce to DATE, so \
               no other signature of the function can match. options.proto:1265 is a plain \
               VERSION_1_3 feature with neither in_development nor ideally_enabled=false",
    },
    ExternalSchemaDdl => "EXTERNAL_SCHEMA_DDL" {
        in_maximum: true,
        note: "BigQuery-verified at both gates. `ALTER EXTERNAL SCHEMA sq_scratch SET \
               OPTIONS(location = \'US\')` dry-runs to `Unknown option: location at [1:46]`, an \
               options check downstream of resolver_stmt.cc:933-936 (`ALTER EXTERNAL SCHEMA is \
               not supported`); `CREATE EXTERNAL SCHEMA zz_ext_probe OPTIONS(location = \'US\')` \
               dry-runs to `CREATE EXTERNAL SCHEMA requires the option: external_source`, \
               likewise past resolver_stmt.cc:1041. options.proto:846 is a bare declaration \
               (2026-08-10)",
        analyzer_gate_errors: &[
            "ALTER EXTERNAL SCHEMA is not supported",
            "CREATE EXTERNAL SCHEMA is not supported",
        ],
    },
    FilterFields => "FILTER_FIELDS" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT FILTER_FIELDS(c_struct, +x) FROM <real \
               table>` dry-runs to `Function not found: FILTER_FIELDS at [1:8]`, and \
               builtin_function_internal_3.cc:3945 registers that one name behind this feature. \
               It is proto surface in any case — upstream\'s filter_fields.test operates on \
               proto messages, and BigQuery has no PROTO type: `SELECT NEW \
               zetasql_test__.KitchenSinkPB(1 AS int64_key_1)` answers `Type not found: \
               zetasql_test__.KitchenSinkPB at [1:12]`. options.proto:1323 is a plain \
               VERSION_1_3 feature (2026-08-10)",
    },
    ForIn => "FOR_IN" {
        in_maximum: true,
        note: "BigQuery-verified: `FOR record IN (SELECT 1 AS x) DO SELECT record.x; END FOR;` \
               dry-runs clean",
        gate_errors: &["FOR...IN is not supported"],
    },
    ForSystemTimeAsOf => "FOR_SYSTEM_TIME_AS_OF" {
        in_maximum: true,
        note: "BigQuery-verified on 2026-09-16 through scripts/bq_oracle.py: \
               SELECT * FROM sq_scratch.lcc_plain FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP() \
               dry-runs clean, including TABLESAMPLE SYSTEM (10 PERCENT). Timestamp literals \
               and TIMESTAMP parameters also dry-run clean; DATE operands receive positioned \
               type errors. Offline pins live in query/for-system-time.yml. options.proto \
               declares a plain VERSION_1_1 feature",
        analyzer_gate_errors: &["FOR SYSTEM_TIME AS OF is not supported"],
    },
    ForUpdate => "FOR_UPDATE" {
        in_maximum: true,
        note: "BigQuery documents no locking reads or lock modes on SELECT; FOR UPDATE is a \
               transactional-store construct (Spanner), absent from BigQuery's query syntax. \
               The service says so itself: `select a, b from Table1 for update` dry-runs to \
               `FOR UPDATE is not supported at [1:25]`, which is this gate's own sentence \
               (`googlesql.tm:8889`) and not a catalog complaint about `Table1`",
        gate_errors: &["FOR UPDATE is not supported"],
    },
    FormatInCast => "FORMAT_IN_CAST" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST('a' AS BYTES FORMAT 'hex')`, \
               `SELECT SAFE_CAST('a' AS BYTES FORMAT 'hex')`, \
               `SELECT CAST(1 AS STRING FORMAT '9')` and \
               `SELECT CAST(CURRENT_TIMESTAMP() AS STRING FORMAT 'YYYY' AT TIME ZONE 'UTC')` \
               all dry-run clean, so the gate at resolver_expr.cc:7192-7194 \
               ('CAST with FORMAT is not supported') is open. Eight of them were also *run* \
               (metered, 2026-08-07) rather than only dry-run, because a dry run settles \
               analysis and not evaluation: `CAST('a' AS BYTES FORMAT 'hex')` -> `Cg==` \
               (base64 of 0x0A, so the format element really drove the conversion), \
               `CAST(b'ab' AS STRING FORMAT 'hex')` -> `6162`, \
               `CAST(1 AS STRING FORMAT '9')` -> ` 1`, \
               `CAST('2020-01-02' AS DATE FORMAT 'YYYY-MM-DD')` -> `2020-01-02`, \
               `CAST(DATE '2020-01-01' AS STRING FORMAT 'YYYY')` -> `2020`, \
               `CAST(TIMESTAMP '2020-01-01 00:00:00' AS STRING FORMAT 'YYYY' AT TIME ZONE \
               'UTC')` -> `2020`, `CAST('2020' AS TIMESTAMP FORMAT 'YYYY' AT TIME ZONE 'UTC')` \
               -> `1.59624E9` and `SAFE_CAST('a' AS BYTES FORMAT 'hex')` -> `Cg==`. \
               The service also raises the \
               three sentences the feature-on path owns, word for word and at upstream's own \
               positions: `SELECT CAST('a' AS BOOL FORMAT 'hex')` -> `FORMAT is not allowed \
               for cast from STRING to BOOL at [1:25]`, `SELECT CAST('a' AS BYTES FORMAT 123)` \
               -> `FORMAT expression should return type STRING, but returns INT64 at [1:33]` \
               and `SELECT CAST('a' AS BYTES FORMAT 'hex' AT TIME ZONE 'UTC')` -> \
               `AT TIME ZONE is not allowed for cast from STRING to BYTES at [1:52]`, which is \
               GetCastFormatMap (resolver_expr.cc:242-285) answering for BigQuery's own type \
               pairs. options.proto:1299-1308 is a plain VERSION_1_3 feature, so the \
               annotations are silent",
        analyzer_gate_errors: &["CAST with FORMAT is not supported"],
    },
    ForeignKeys => "FOREIGN_KEYS" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x INT64, y INT64 REFERENCES \
               <real dataset>.u(k) NOT ENFORCED)` dry-runs all the way to the *referenced table's* \
               lookup (`Not found: Table …u`), which is past the gate at resolver_stmt.cc:2507/2540 \
               ('Foreign keys are not supported'); BigQuery documents primary and foreign keys as \
               GA table constraints. options.proto:400 is a bare declaration",
    },
    FunctionArgumentsWithDefaults => "FUNCTION_ARGUMENTS_WITH_DEFAULTS" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `CREATE FUNCTION <real dataset>.f(x INT64 DEFAULT 1) \
               AS (x)` dry-runs to `Function arguments with DEFAULT values are not supported at \
               [1:50]`, word for word resolver_stmt.cc:6587-6591 with the feature off, and \
               positioned on the default expression. The TEMP spelling cannot be asked this way \
               — `CREATE TEMP FUNCTION ...` alone answers `CREATE TEMPORARY FUNCTION statements \
               must be followed by an actual query.` from a layer above the analyzer — which is \
               why the persistent form is the probe. options.proto:612 is a bare declaration \
               (2026-08-10)",
        analyzer_gate_errors: &["Function arguments with DEFAULT values are not supported"],
    },
    Geography => "GEOGRAPHY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(NULL AS GEOGRAPHY)` dry-runs clean, so \
               TYPE_GEOGRAPHY's type_feature (simple_type.cc:211-212) is open; BigQuery \
               documents GEOGRAPHY as a GA data type with its own function family. \
               options.proto:393 is a bare declaration",
    },
    GeneralQuantifiedComparisons => "GENERAL_QUANTIFIED_COMPARISONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 = ANY (1, 2)`, `SELECT 1 = ANY (SELECT 1)`, \
               `SELECT 1 = ANY UNNEST([1,2])`, `SELECT 1 < ALL (1, 2)` and \
               `SELECT 1 = SOME (1, 2)` all dry-run as `Quantified comparisons (<op> <quantifier>) \
               are not supported`, which is resolver_expr.cc:4756-4762 word for word — the \
               feature-*off* branch, with the written operator and quantifier interpolated. \
               BigQuery's comparison-operator documentation lists no quantified form. \
               options.proto:2141-2144 is a plain VERSION_1_5 feature, so the annotations are silent",
    },
    GeneratedByDefault => "GENERATED_BY_DEFAULT" {
        in_maximum: true,
        note: "BigQuery-verified, with two independent witnesses that resolver_stmt.cc:1693-1697 \
               (`Generated by default is not supported`) is open. `CREATE TABLE t (x INT64, y \
               INT64 GENERATED BY DEFAULT AS (x + 1))` dry-runs to BigQuery\'s own unpositioned \
               `Unsupported generated column expression.` — a post-resolver validator, not this \
               gate — and `CREATE TABLE t (x INT64 GENERATED BY DEFAULT AS IDENTITY (START WITH \
               1))` answers `Identity columns are not supported at [1:68]`, which is the *next* \
               gate down (:1701-1703) and unreachable until this one passes. options.proto:817 \
               is a bare declaration (2026-08-10)",
        analyzer_gate_errors: &["Generated by default is not supported"],
    },
    GeneratedColumns => "GENERATED_COLUMNS" {
        in_maximum: true,
        note: "BigQuery-verified as an open gate under a narrow product validator, measured \
               2026-08-10. `CREATE TABLE t (x INT64, y INT64 GENERATED ALWAYS AS (SUM(x)))` \
               dry-runs to `Aggregate function SUM not allowed in computed column expression at \
               [1:73]` — positioned inside the generated-column expression, so \
               ResolveGeneratedColumnInfo ran and resolver_stmt.cc:2304-2306 (`Generated \
               columns are not supported`) is open. What sits on top of the open gate is \
               BigQuery\'s own unpositioned `Unsupported generated column expression.`, which \
               answers `AS (x)`, `AS (x + 1) STORED` and `AS (UPPER(x))` alike; the service\'s \
               generated columns are narrower than the language\'s, and the reply to `y STRING \
               GENERATED ALWAYS AS (CAST(x AS STRING))` says what they are for — `Generated \
               embedding column must be of type STRUCT<result ARRAY<FLOAT64>, status STRING>. \
               The fields cannot be renamed.` That validator is separate from this language \
               gate, as HAVING_IN_AGGREGATE\'s row records for its own. options.proto:1115 is a \
               plain VERSION_1_2 feature",
        analyzer_gate_errors: &["Generated columns are not supported"],
    },
    GroupByAll => "GROUP_BY_ALL" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT x, COUNT(*) FROM UNNEST([1]) x GROUP BY ALL` \
               dry-runs clean, so the gate in resolver_query.cc's \
               ResolveGroupByAll is open. BigQuery documents GROUP BY ALL. \
               options.proto:1746 is a VERSION_1_4 feature",
    },
    GroupByArray => "GROUP_BY_ARRAY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT a, COUNT(*) FROM (SELECT [1,2] AS a) GROUP BY a` \
               dry-runs clean, so ArrayType::SupportsGroupingImpl (array_type.cc:219) answers \
               yes; BigQuery's data-types page lists ARRAY among the groupable types and \
               documents the element-wise equality, and `SELECT t FROM (SELECT AS STRUCT 1 a, [1] \
               b) t GROUP BY t` executes (2026-11-07), so a STRUCT holding an ARRAY groups too. \
               options.proto:1081 is a plain VERSION_1_2 feature",
        analyzer_gate_errors: &[
            "Grouping by expressions of type ARRAY is not allowed",
            "Grouping by expressions of type STRUCT containing ARRAY is not allowed",
        ],
    },
    GroupByRollup => "GROUP_BY_ROLLUP" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 FROM UNNEST([1]) x GROUP BY ROLLUP(x)` dry-runs \
               clean, so the gate at resolver_query.cc:217 ('GROUP BY ROLLUP is unsupported') is \
               open; BigQuery documents ROLLUP as a group_by_specification. options.proto:204 is \
               a bare declaration",
        analyzer_gate_errors: &["GROUP BY ROLLUP is unsupported"],
    },
    GroupByStruct => "GROUP_BY_STRUCT" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT s, COUNT(*) FROM UNNEST([STRUCT(1 AS a)]) s GROUP BY s` \
               dry-runs clean, so StructType::SupportsGroupingImpl (struct_type.cc:103) answers \
               yes; the 2024-08-28 release note announced GROUP BY and SELECT DISTINCT over ARRAY \
               and STRUCT, and the data-types page lists both as groupable. options.proto:1073 is \
               a plain VERSION_1_2 feature. pivot.test's two feature-off PIVOT cases over an \
               unaliased and an aliased STRUCT implicit grouping column dry-run clean verbatim \
               (2026-11-08), while a JSON or GEOGRAPHY one answers `Column x of type JSON cannot \
               be used as an implicit grouping column of a PIVOT clause`",
        analyzer_gate_errors: &[
            "Grouping by expressions of type STRUCT is not allowed",
            "Column {name} of type STRUCT cannot be used as an implicit grouping column of a PIVOT \
             clause",
        ],
    },
    GroupingBuiltin => "GROUPING_BUILTIN" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT GROUPING(x) FROM UNNEST([1]) x GROUP BY ROLLUP(x)` \
               dry-runs clean, and `grouping` is registered only behind this feature \
               (builtin_function_internal_2.cc:1837-1838, its sole call site — there is no \
               analyzer reference at all); BigQuery documents GROUPING. options.proto:1643 is a \
               plain VERSION_1_4 feature",
    },
    GroupingSets => "GROUPING_SETS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 FROM UNNEST([1]) x GROUP BY GROUPING SETS (x)` \
               dry-runs clean, so the gates at resolver_query.cc:245 (CUBE), :265 (GROUPING SETS) \
               and :8372 (`GROUP BY ()`) are open; BigQuery documents GROUPING SETS and CUBE as \
               group_by_specification forms. options.proto:1648 is a plain VERSION_1_4 feature",
        analyzer_gate_errors: &[
            "GROUP BY CUBE is unsupported",
            "GROUP BY GROUPING SETS is unsupported",
        ],
    },
    HavingInAggregate => "HAVING_IN_AGGREGATE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT ANY_VALUE(x HAVING MAX y) FROM \
               UNNEST([STRUCT(1 AS x, 2 AS y)])` dry-runs clean, so the gate at \
               resolver_query.cc:11826 (`HAVING modifier in aggregate function is not \
               supported`) is open. BigQuery applies a narrower product validator to functions \
               other than ANY_VALUE; that is separate from this language gate. \
               options.proto:1043 is a VERSION_1_1 feature",
    },
    IdentityColumns => "IDENTITY_COLUMNS" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `CREATE TABLE t (x INT64 GENERATED ALWAYS AS \
               IDENTITY (START WITH 1))` dry-runs to `Identity columns are not supported at \
               [1:63]`, word for word resolver_stmt.cc:1700-1703 with the feature off and \
               positioned on the identity clause; the BY DEFAULT spelling answers the same \
               sentence at [1:68], which also shows the GENERATED_BY_DEFAULT gate above it is \
               open and this one is the refusal. options.proto:840 is a bare declaration \
               (2026-08-10)",
        analyzer_gate_errors: &["Identity columns are not supported"],
    },
    ImplicitCoercionStringLiteralToBytes => "IMPLICIT_COERCION_STRING_LITERAL_TO_BYTES" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT b\'abc\' = \'abc\'` dry-runs to `No matching \
               signature for operator = for argument types: BYTES, STRING. STRING and BYTES are \
               different types that are not directly comparable ... Unable to find common \
               supertype for templated argument <T1> / Input types for <T1>: {STRING, BYTES} at \
               [1:8]`, and `SELECT CONCAT(b\'abc\', \'def\')` to `Argument 2: Unable to coerce \
               type STRING to expected type BYTES`. With the feature on, coercer.cc:1030-1034 \
               and :1594-1598 would let the STRING *literal* coerce to BYTES and both would \
               resolve. options.proto:1860 is a plain VERSION_1_4 feature (2026-08-10)",
    },
    InsertOnConflictClause => "INSERT_ON_CONFLICT_CLAUSE" {
        in_maximum: true,
        note: "BigQuery-verified: `INSERT INTO <t> VALUES (1, 2) ON CONFLICT DO NOTHING` dry-runs \
               to `ON CONFLICT is not supported at [1:61]` and `INSERT INTO <t> (a, b) VALUES \
               (1, 2) ON CONFLICT (a) DO UPDATE SET b = 3` to the same sentence at [1:68], both \
               positioned on the ON, while the baseline `INSERT INTO <t> VALUES (1, 2)` \
               validates — so it is resolver_dml.cc:837 with the feature off and not the INSERT \
               around it. Not referenced under googlesql/parser/, so ON CONFLICT parses \
               unconditionally; BigQuery's DML reference has no ON CONFLICT clause. \
               options.proto:1908 is a plain declaration",
        analyzer_gate_errors: &["ON CONFLICT is not supported"],
    },
    InlineLambdaArgument => "INLINE_LAMBDA_ARGUMENT" {
        in_maximum: true,
        note: "BigQuery-verified as absent, and isolated from the function catalog: `SELECT \
               CONCAT(\'a\', e -> e)` dry-runs to `Lambda is not supported at [1:20]`, word for \
               word resolver_expr.cc:11085-11087 with the feature off and positioned on the \
               lambda. The isolation is the point — CONCAT, ARRAY_LENGTH, ARRAY_AGG and LEAST \
               are all functions BigQuery certainly has, and each answers that same sentence \
               rather than `No matching signature`, so the lambda is refused as *syntax the \
               resolver will not accept as an argument* and not by signature matching. \
               options.proto:1274 is a plain VERSION_1_3 feature (2026-08-10). Re-measured \
               2026-11-07: BigQuery now registers ARRAY_TRANSFORM — `SELECT ARRAY_TRANSFORM(1, \
               2)` answers `No matching signature for function ARRAY_TRANSFORM` listing \
               `Signature: ARRAY_TRANSFORM(ARRAY<T1>, FUNCTION<T1->T2>)` — and still refuses the \
               lambda it takes: `SELECT ARRAY_TRANSFORM([1,2], e -> e + 1)` answers `Lambda is \
               not supported at [1:31]`, so a function-typed signature does not open the gate. \
               ARRAY_FILTER and APPLY stay unregistered: `SELECT ARRAY_FILTER([1,2], e -> e > \
               1)` answers `Function not found: ARRAY_FILTER at [1:8]` and `SELECT apply(1, e -> \
               e + 1)` answers `Function not found: apply at [1:8]`. Every upstream ARRAY_FILTER \
               signature takes a lambda (builtin_function_array.cc:914-977) and APPLY's one \
               signature requires this feature (builtin_function_internal_3.cc:1395-1408), so a \
               recording that resolves either name was taken with the gate open",
        analyzer_gate_errors: &["Lambda is not supported"],
        names_bigquery_lacks: &[
            "Function not found: ARRAY_FILTER",
            "Function not found: APPLY",
        ],
    },
    IntervalType => "INTERVAL_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT INTERVAL 1 DAY` dry-runs clean, so TYPE_INTERVAL's \
               registration (simple_type.cc:209-210) is live and the blanket rejection at \
               resolver_expr.cc:1365 ('Unexpected INTERVAL expression') is not reached; BigQuery \
               documents INTERVAL as a GA data type with both literal grammars. \
               options.proto:545 is a bare declaration. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `select interval 1 \
               year` and `SELECT INTERVAL '7684416' MILLISECOND`, and refused `select interval \
               concat(\"1\", \"2\") month` with `Invalid interval literal. Expected INTERVAL keyword \
               to be followed by an INT64 expression or STRING literal at [1:17]`",
        analyzer_gate_errors: &[
            "Unexpected INTERVAL expression",
        ],
    },
    IsDistinct => "IS_DISTINCT" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 IS DISTINCT FROM 2` and `SELECT 1 IS NOT DISTINCT \
               FROM 2` both dry-run clean",
        gate_errors: &["IS DISTINCT FROM is not supported"],
    },
    JsonArrayFunctions => "JSON_ARRAY_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT JSON_VALUE_ARRAY('[1,2]')` dry-runs clean, and \
               JSON_VALUE_ARRAY / JSON_QUERY_ARRAY / JSON_EXTRACT_STRING_ARRAY are registered \
               only behind this feature (builtin_function_internal_3.cc:2126, :2151, :2191); \
               BigQuery's json_functions page documents all three. options.proto:493 is a bare \
               declaration",
    },
    JsonArrayValueExtractionFunctions => "JSON_ARRAY_VALUE_EXTRACTION_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT INT64_ARRAY(JSON '[1,2]')` dry-runs as `Function not \
               found: INT64_ARRAY at [1:8]`, and BOOL_ARRAY/FLOAT64_ARRAY/INT64_ARRAY/STRING_ARRAY \
               are registered only behind this feature (builtin_function_internal_3.cc:1719, \
               :1761). Not to be confused with JSON_ARRAY_FUNCTIONS, which BigQuery does have. \
               options.proto:1826 is a plain VERSION_1_4 feature",
    },
    JsonConstructorFunctions => "JSON_CONSTRUCTOR_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified, both names in the family asked: `SELECT JSON_ARRAY(1, \'a\')` \
               and `SELECT JSON_OBJECT(\'a\', 1)` dry-run clean, and \
               builtin_function_internal_3.cc:2112 and :2365 register exactly those two behind \
               this feature and FEATURE_JSON_TYPE. options.proto:510 is a bare declaration \
               (2026-08-24)",
    },
    JsonContainsFunction => "JSON_CONTAINS_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT JSON_CONTAINS(JSON \'{\\\"a\\\":1}\', JSON \
               \'1\')` dry-runs to `Function not found: JSON_CONTAINS; Did you mean \
               st_contains? at [1:8]`, and builtin_function_internal_3.cc:2336-2340 registers \
               that one name behind this feature. The neighbouring JSON_KEYS and JSON_FLATTEN \
               are accepted, so this is a per-name split inside the JSON family and not a \
               missing JSON type. options.proto:527 is a bare declaration (2026-08-10)",
        names_bigquery_lacks: &["Function not found: JSON_CONTAINS; Did you mean st_contains?"],
    },
    JsonFlattenFunction => "JSON_FLATTEN_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT JSON_FLATTEN(JSON \'[1,2]\')` dry-runs clean, and \
               builtin_function_internal_3.cc:2361-2365 registers that one name behind this \
               feature and FEATURE_JSON_TYPE. options.proto:535 is a bare declaration \
               (2026-08-10)",
    },
    JsonKeysFunction => "JSON_KEYS_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT JSON_KEYS(JSON \'{\\\"a\\\":1}\')` dry-runs clean, and \
               builtin_function_internal_3.cc:2343-2358 registers that one name behind this \
               feature and FEATURE_JSON_TYPE. options.proto:531 is a bare declaration \
               (2026-08-10)",
    },
    JsonMoreValueExtractionFunctions => "JSON_MORE_VALUE_EXTRACTION_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT INT32(JSON '1')` dry-runs as `Function not found: \
               INT32; Did you mean int64?`, and the narrower-width accessors (FLOAT32, INT32, \
               UINT64, UINT32) are registered only behind this feature \
               (builtin_function_internal_3.cc:1798, :1841, :1881, :1928); BigQuery's \
               json_functions page documents only the four wide accessors plus JSON_TYPE. \
               options.proto:1854 is a plain VERSION_1_4 feature",
    },
    JsonMutatorFunctions => "JSON_MUTATOR_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified, every name in the family asked: `JSON_SET`, `JSON_REMOVE`, \
               `JSON_STRIP_NULLS`, `JSON_ARRAY_INSERT` and `JSON_ARRAY_APPEND` all dry-run \
               clean, and those five are exactly what builtin_function_internal_3.cc:2025, \
               :2049, :2283, :2303 and :2316 register behind this feature. options.proto:519 is \
               a bare declaration (2026-08-10)",
    },
    JsonSubfieldsWithSet => "JSON_SUBFIELDS_WITH_SET" {
        in_maximum: true,
        note: "BigQuery-verified: over `va_j (a INT64, j JSON)`, `UPDATE va_j SET j.a = 1 WHERE \
               true` dry-runs to `UPDATE ... SET does not support modifying a JSON field at \
               [1:46]` (resolver_dml.cc:1733) and `UPDATE va_j SET j['a'] = 1 WHERE true` to \
               `UPDATE ... SET does not support value modification with [] for type JSON at \
               [1:48]` (:1419) — the gate's own words in both spellings — while the control \
               `UPDATE va_j SET j = JSON '{\"a\": 1}' WHERE true` validates, so this is a \
               subfield gate and not a refusal of JSON columns. BigQuery's DML reference agrees: \
               it enumerates the assignment target as a column name optionally carrying a STRUCT \
               field path (`update_item ::= column_name = expression`), and documents \
               JSON_SET(json_expr, json_path, value, …) — a function over the whole column inside \
               an ordinary `SET json_col = …` — as the way to modify a JSON value. \
               options.proto:872-873 declares it bare — no language_version and no annotation — \
               so EnableMaximumLanguageFeatures includes it by default",
        analyzer_gate_errors: &[
            "UPDATE ... SET does not support modifying a JSON field",
            "UPDATE ... SET does not support value modification with [] for type JSON",
        ],
    },
    JsonType => "JSON_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT JSON '1'` dry-runs clean, so TYPE_JSON's registration \
               (simple_type.cc:217-218) is live and the literal rejection at \
               resolver_expr.cc:1620 ('JSON literals are not supported') is not reached; BigQuery \
               documents JSON as a first-class type with the `JSON '…'` spelling. \
               options.proto:469 is a bare declaration. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `SELECT\\n  JSON \"true\"`",
        analyzer_gate_errors: &[
            "JSON literals are not supported",
        ],
    },
    JsonTypeComparison => "JSON_TYPE_COMPARISON" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT j FROM UNNEST([JSON '1']) j ORDER BY j` dry-runs to \
               `ORDER BY does not support expressions of type JSON`, `… GROUP BY j` to `Grouping \
               by expressions of type JSON is not allowed`, and `SELECT MIN(j) …` to `MIN is not \
               defined for arguments of type JSON` — the three predicates this feature gates \
               (type.cc:734-737, simple_type.cc:550-551), all answering no, while `SELECT j` \
               itself validates. options.proto:876 is a bare declaration, so the annotations are \
               silent",
    },
    JsonTypeComparisonCoercion => "JSON_TYPE_COMPARISON_COERCION" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT JSON \'1\' = JSON \'1\'` dry-runs to \
               `Equality is not defined for arguments of type JSON at [1:8]` and `SELECT JSON \
               \'1\' < JSON \'2\'` to the `Less than` spelling of the same sentence \
               (builtin_function_internal_1.cc:1194-1207). builtin_function_comparison.cc:257, \
               :268, :313, :324, :385 and onwards add the comparison signatures that reach JSON \
               only with this feature on, so with it off no signature accepts a JSON argument \
               and this is exactly what the service says. options.proto:888 is a bare \
               declaration (2026-08-10)",
    },
    JsonValueExtractionFunctions => "JSON_VALUE_EXTRACTION_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT INT64(JSON '1')` dry-runs clean, and the STRING/INT64/ \
               BOOL/DOUBLE/JSON_TYPE accessors are registered only behind this feature \
               (builtin_function_internal_3.cc:328, :1648); BigQuery's json_functions page \
               documents exactly those. options.proto:498 is a bare declaration",
    },
    KllQuantilesExtractRelativeRank => "KLL_QUANTILES_EXTRACT_RELATIVE_RANK" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT \
               KLL_QUANTILES.EXTRACT_RELATIVE_RANK_INT64(KLL_QUANTILES.INIT_INT64(1), 1)` \
               dry-runs to `Function not found: KLL_QUANTILES.EXTRACT_RELATIVE_RANK_INT64 at \
               [1:8]`. The name that is *not* reported missing is the control: \
               KLL_QUANTILES.INIT_INT64 nested inside it is fine, so the KLL family is present \
               and this feature\'s addition to it is not. options.proto:2076 is a plain \
               VERSION_1_4 feature (2026-08-10)",
    },
    LateralColumnReferences => "LATERAL_COLUMN_REFERENCES" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT 1 AS a, a + 1 AS b` dry-runs to \
               `Unrecognized name: a at [1:16]`, and `SELECT c_int64 AS a, a + 1 AS b FROM \
               <real table>` to the same sentence at [1:22] — a select-list alias is not in \
               scope for a later select-list item, which is the whole of what this feature \
               adds (resolver_query.cc:4071, :5001, :7325). options.proto:2096-2097 marks it \
               ideally_enabled=false, so MAXIMUM leaves it out as well (2026-08-10)",
    },
    LateralJoin => "LATERAL_JOIN" {
        in_maximum: true,
        note: "BigQuery-verified as ABSENT: `SELECT * FROM UNNEST([1,2]) t, LATERAL (SELECT t)` \
               dry-runs to `LATERAL join is not supported at [1:32]`, upstream's own gate \
               message (resolver_query.cc:12143) raised only when the feature is off. The gate \
               precedes name resolution, which is how it is known to be the gate and not a \
               lookup: `LATERAL nosuchtvf(t)` answers the same sentence. options.proto:1973 is \
               a bare VERSION_1_4 declaration, so the annotations do not settle it and the \
               service does",
        analyzer_gate_errors: &["LATERAL join is not supported"],
    },
    LikeAnySomeAll => "LIKE_ANY_SOME_ALL" {
        in_maximum: true,
        note: "not referenced under googlesql/parser/, so the expression-list form parses \
               unconditionally and resolver_expr.cc:4465 is the gate; BigQuery documents the \
               quantified LIKE operator in full. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `select 'a' LIKE ANY \
               ('a', 'b', 'c');`",
        analyzer_gate_errors: &[
            "LIKE ANY is not supported",
            "LIKE SOME is not supported",
            "LIKE ALL is not supported",
        ],
    },
    LikeAnySomeAllArray => "LIKE_ANY_SOME_ALL_ARRAY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 'abc' LIKE ANY UNNEST(['a%'])` dry-runs clean, so the \
               gate at resolver_expr.cc:4399 is open; BigQuery documents the UNNEST form of the \
               quantified LIKE operator's patterns. options.proto:1670 is a plain VERSION_1_5 \
               feature. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `SELECT 'a' LIKE ANY \
               UNNEST(['a','b','c'])`",
        analyzer_gate_errors: &[
            "The LIKE ANY|SOME|ALL operator does not support an array of patterns; did you mean LIKE ANY (pattern1, pattern2, ...)?",
            "The LIKE ANY|SOME|ALL operator does not support an array of patterns; did you mean LIKE SOME (pattern1, pattern2, ...)?",
            "The LIKE ANY|SOME|ALL operator does not support an array of patterns; did you mean LIKE ALL (pattern1, pattern2, ...)?",
        ],
    },
    LikeAnySomeAllSubquery => "LIKE_ANY_SOME_ALL_SUBQUERY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 'abc' LIKE ANY (SELECT 'a%')` dry-runs as `The LIKE \
               ANY|SOME|ALL operator does not support subquery expression as patterns. Patterns \
               must be string or bytes; did you mean LIKE ANY (pattern1, pattern2, ...)?`, which \
               is resolver_expr.cc:4501-4505 word for word — the feature-*off* branch. \
               options.proto:1677 is a plain VERSION_1_5 feature",
    },
    LimitAll => "LIMIT_ALL" {
        in_maximum: false,
        note: "in_development (options.proto:2063), so excluded from MAXIMUM. BigQuery-verified: \
               `SELECT 1 LIMIT ALL` dry-runs as `LIMIT ALL is not supported`, which is \
               resolver_query.cc:11878 word for word — the feature-off branch. The syntax parses \
               unconditionally upstream, so this cannot change a recorded tree",
        analyzer_gate_errors: &["LIMIT ALL is not supported"],
    },
    LimitInAggregate => "LIMIT_IN_AGGREGATE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT ARRAY_AGG(x LIMIT 1) FROM UNNEST([1,2]) x` dry-runs \
               clean, so the gate at resolver_expr.cc:10393 ('LIMIT in aggregate function \
               arguments is not supported') is open; BigQuery documents the in-call LIMIT in \
               ARRAY_AGG's syntax block. Which functions accept it is the signature's business, \
               not this feature's. options.proto:1039 is a plain VERSION_1_1 feature",
    },
    LimitOffsetExpressions => "LIMIT_OFFSET_EXPRESSIONS" {
        in_maximum: true,
        note: "not referenced under googlesql/parser/ — the grammar takes a general expression \
               and resolver_query.cc:11791 narrows it. The service rejects the general form: \
               `SELECT 1 LIMIT 1+1` dry-runs as `LIMIT expects an integer literal or parameter \
               at [1:16]`, which is ValidateParameterOrLiteralAndCoerceToInt64IfNeeded, i.e. the \
               feature-off branch",
        analyzer_gate_errors: &[
            "LIMIT expects an integer literal or parameter",
            "OFFSET expects an integer literal or parameter",
            "LIMIT expects a non-negative integer literal or parameter",
            "OFFSET expects a non-negative integer literal or parameter",
            "LIMIT must not be null",
            "OFFSET must not be null",
        ],
    },
    LiteralConcatenation => "LITERAL_CONCATENATION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 'abc' 'def'` dry-runs clean, so the gate at \
               resolver_expr.cc:1519-1524 ('Concatenation of subsequent string literals is not \
               supported…') is open; BigQuery documents adjacent string-literal concatenation. \
               options.proto:1769 is a plain VERSION_1_4 feature",
        analyzer_gate_errors: &[
            "Concatenation of subsequent string literals is not supported. Did you mean to \
          use the || operator?",
            "Concatenation of subsequent bytes literals is not supported. Did you mean to \
          use the || operator?",
        ],
    },
    LoadDataPartitions => "LOAD_DATA_PARTITIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `LOAD DATA INTO sq_scratch.load_probe \
               PARTITIONS(_PARTITIONTIME = TIMESTAMP '2020-01-01') FROM FILES(format = 'CSV')` \
               dry-runs past the parser to `required option uris missing`, the very reply the \
               same statement without the PARTITIONS clause gets, so the parse-time gate never \
               fires; the OVERWRITE spelling answers the same",
        gate_errors: &["LOAD DATA statement with PARTITIONS is not supported"],
    },
    LoadDataTempTable => "LOAD_DATA_TEMP_TABLE" {
        in_maximum: true,
        note: "BigQuery-verified: `LOAD DATA INTO TEMP TABLE load_temp_probe FROM FILES(format \
               = 'CSV', uris = ['gs://bucket/f.csv'])` dry-runs past the parser and is refused \
               semantically instead — `Use of LOAD DATA statement with TEMP TABLE requires a \
               script or session` — a sentence that names the construct rather than gating it, \
               so the syntax is enabled and only the context was wrong",
        gate_errors: &["LOAD DATA statement with TEMP TABLE is not supported"],
    },
    MapType => "MAP_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified as absent at three separate sites: `CREATE TABLE t (m \
               MAP<STRING, INT64>)` dry-runs to `MAP type is not supported at [1:35]`, word for \
               word resolver_stmt.cc:2186-2188 with the feature off; `SELECT CAST(NULL AS \
               MAP<STRING, INT64>)` to BigQuery\'s own `MAP datatype is not supported at \
               [1:21]`; and the constructors `MAP_FROM_ARRAY`, `MAP_ENTRIES` and `MAP_GET` all \
               to `Function not found: <name> at [1:8]`, those being what \
               builtin_function_map.cc:310-434 registers behind the feature. \
               options.proto:1754 is a plain VERSION_1_5 feature (2026-08-10). All 17 MAP_ \
               builtin names below were remeasured with SELECT <name>(NULL) dry runs on \
               2026-11-03: every name returns Function not found at [1:8], before argument \
               validation; testdata/functions/map-functions-unavailable.yml pins the replies",
        analyzer_gate_errors: &[
            "MAP type is not supported",
            "Function not found: MAP_CARDINALITY",
            "Function not found: MAP_CONTAINS_KEY",
            "Function not found: MAP_DELETE",
            "Function not found: MAP_EMPTY",
            "Function not found: MAP_ENTRIES_SORTED",
            "Function not found: MAP_ENTRIES_UNSORTED",
            "Function not found: MAP_FILTER",
            "Function not found: MAP_FROM_ARRAY",
            "Function not found: MAP_GET",
            "Function not found: MAP_INSERT",
            "Function not found: MAP_INSERT_OR_REPLACE",
            "Function not found: MAP_KEYS_SORTED",
            "Function not found: MAP_KEYS_UNSORTED",
            "Function not found: MAP_REPLACE",
            "Function not found: MAP_VALUES_SORTED",
            "Function not found: MAP_VALUES_SORTED_BY_KEY",
            "Function not found: MAP_VALUES_UNSORTED",
        ],
    },
    MatchRecognize => "MATCH_RECOGNIZE" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `SELECT * FROM (SELECT 1 AS x) MATCH_RECOGNIZE \
               (ORDER BY x MEASURES COUNT(*) AS c PATTERN (a) DEFINE a AS TRUE)` dry-runs clean \
               and the operator really resolves rather than being waved through — `SELECT x` \
               over it answers `Unrecognized name: x`, because the output name list is the \
               MEASURES, and a PATTERN naming an undefined variable answers upstream's own \
               ``Pattern variable `b` is not defined in the DEFINE clause``. So the gate at \
               resolver_query.cc:13720-13723 is open; that feature-off branch reports the \
               positioned `MATCH_RECOGNIZE is not supported`. options.proto:1543 is a \
               VERSION_1_4 feature",
        analyzer_gate_errors: &["MATCH_RECOGNIZE is not supported"],
    },
    ModelArg => "MODEL_ARG" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT COUNT(MODEL sq_scratch.m)` dry-runs as `Model args \
               are not supported at [1:14]`, word for word the refusal resolver_expr.cc:11077 \
               raises with the feature off, positioned at the argument; `SELECT SUM(MODEL \
               sq_scratch.m)`, `SELECT CONCAT(MODEL sq_scratch.m, 'a')`, `SELECT COUNT(1, \
               MODEL sq_scratch.m)` and `SELECT COUNT(DISTINCT MODEL sq_scratch.m)` all answer \
               the same sentence, so the gate fires after the function lookup (`SELECT \
               foo(MODEL sq_scratch.m)` answers `Function not found: foo at [1:8]`) and before \
               signature matching. The grammar takes `model_arg` unconditionally \
               (googlesql.tm:11188-11192), so the gate is entirely the resolver's. \
               options.proto:1639-1640 is a plain VERSION_1_5 feature (dry runs 2026-08-02)",
        analyzer_gate_errors: &["Model args are not supported"],
    },
    MultiGroupingSets => "MULTI_GROUPING_SETS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT 1 FROM UNNEST([1]) x GROUP BY x, ROLLUP(x)` dry-runs \
               as `The GROUP BY clause only supports ROLLUP when there are no other grouping \
               elements at [1:41]`, which is resolver_query.cc:225-227 word for word — the \
               feature-*off* branch. The restriction is on siblings and not on nesting: \
               `GROUP BY GROUPING SETS(ROLLUP(x))` validates. options.proto:2041 is a plain \
               VERSION_1_4 feature",
    },
    MultilevelAggregation => "MULTILEVEL_AGGREGATION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT SUM(COUNT(*)) FROM (SELECT 1 AS k)` dry-runs as \
               `Multi-level aggregation requires the enclosing aggregate function to have one or \
               more GROUP BY modifiers. at [1:8]`, which is resolver_expr.cc:10643-10645 word for \
               word — the feature-*on* branch, where off would answer `Aggregations of \
               aggregations are not allowed`. options.proto:1868 is a plain VERSION_1_4 feature",
        analyzer_gate_errors: &["Multi-level aggregation is not yet supported."],
    },
    MultiwayUnnest => "MULTIWAY_UNNEST" {
        in_maximum: true,
        note: "BigQuery-verified as ABSENT: `SELECT 1 FROM UNNEST([1],[2])` dry-runs as `The \
               UNNEST operator supports exactly one argument at [1:26]`, `UNNEST([1] AS a)` as \
               `Argument alias is not supported in the UNNEST operator at [1:26]` and \
               `UNNEST([1], mode => 'PAD')` as ``Argument `mode` is not supported at [1:27]`` — \
               the three branches ValidateUnnestAliases and ResolveArrayZipMode take with the \
               feature off (resolver_query.cc:17717-17726, :17765). options.proto:1714-1717 is a \
               plain VERSION_1_4 feature, so the annotations are silent",
        analyzer_gate_errors: &[
            "The UNNEST operator supports exactly one argument",
            "Argument alias is not supported in the UNNEST operator",
            "Argument `mode` is not supported",
        ],
    },
    NamedArguments => "NAMED_ARGUMENTS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT FLOAT64(JSON '1', wide_number_mode=>'exact')` dry-runs \
               clean, so the gate at function_resolver.cc:872-875 ('Named arguments are not \
               supported') is open — the `name => value` syntax is in the grammar unconditionally. \
               Which slots carry a name is per signature and not per product: `SELECT \
               MAKE_INTERVAL(day => 1)` and `SELECT TO_JSON(STRUCT(1 AS a), \
               stringify_wide_numbers => TRUE)` are accepted while `SELECT \
               TO_JSON_STRING(STRUCT(1 AS a), pretty_print => TRUE)` answers ``Named argument \
               `pretty_print` does not exist in signature at [1:8]`` (dry runs 2026-08-09), so \
               the documented `pretty_print` spelling is positional-only. options.proto:426 is a \
               bare declaration",
        analyzer_gate_errors: &["Named arguments are not supported"],
    },
    NestedUpdateDeleteWithOffset => "NESTED_UPDATE_DELETE_WITH_OFFSET" {
        in_maximum: true,
        note: "BigQuery-verified: over `va_n (a INT64, s STRUCT<x INT64>, arr ARRAY<STRUCT<x \
               INT64>>)`, `UPDATE va_n SET (DELETE arr WITH OFFSET off WHERE off = 0) WHERE true` \
               dry-runs to `DELETE does not support WITH OFFSET at [1:58]`, positioned on the \
               WITH — the nested gate's own words (resolver_dml.cc:161, the UPDATE twin at \
               :2463). The reply is a resolver sentence and not BigQuery's unpositioned `Nested \
               UPDATE not yet supported.`, which is what the offset-free `UPDATE va_n SET (DELETE \
               arr WHERE x = 1) WHERE true` answers — so the gate fires ahead of the product \
               limit and the verdict is the language's. BigQuery's DML reference agrees, giving \
               `update_item ::= \
               column_name = expression` — an assignment, never a nested statement — while \
               documenting whole-array replacement as the way to delete repeated entries (`SET \
               comments = ARRAY(SELECT c FROM UNNEST(comments) AS c WHERE …)`). \
               options.proto:1108-1111 is a plain VERSION_1_2 feature with neither \
               in_development nor ideally_enabled=false, so the annotations are silent",
        analyzer_gate_errors: &[
            "DELETE does not support WITH OFFSET",
            "UPDATE ... SET does not support WITH OFFSET",
        ],
    },
    NonSqlProcedure => "NON_SQL_PROCEDURE" {
        in_maximum: false,
        note: "not referenced under googlesql/parser/; the gate is resolver_stmt.cc:6245/6298. \
               options.proto:655-656 marks it in_development, so MaximumFeatures() \
               (language_options.cc:151-171, ideally_enabled && !in_development) leaves it out — \
               yet BigQuery has it. Dry run 2026-08-03: `CREATE PROCEDURE sq_scratch.p1() WITH \
               CONNECTION `us.test` OPTIONS(engine='SPARK') LANGUAGE python AS r'''print(1)'''` \
               answers `Not found: Connection test at [1:1]`, a name resolution the gate at \
               :6245 would have preempted with `WITH CONNECTION clause is not supported`",
    },
    NullHandlingModifierInAggregate => "NULL_HANDLING_MODIFIER_IN_AGGREGATE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT ARRAY_AGG(x IGNORE NULLS) FROM UNNEST([1,2]) x` \
               dry-runs clean, so the gate at resolver_expr.cc:10660-10664 ('IGNORE NULLS and \
               RESPECT NULLS in aggregate functions are not supported') is open; BigQuery \
               documents the modifier in ARRAY_AGG's own syntax block. options.proto:1051 is a \
               plain VERSION_1_1 feature",
        analyzer_gate_errors: &[
            "IGNORE NULLS and RESPECT NULLS in aggregate functions are not supported",
        ],
    },
    NullHandlingModifierInAnalytic => "NULL_HANDLING_MODIFIER_IN_ANALYTIC" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT FIRST_VALUE(x IGNORE NULLS) OVER (ORDER BY x) FROM \
               UNNEST([1,2]) x` dry-runs clean, so the gate at analytic_function_resolver.cc:485-489 \
               is open (the bare `OVER ()` spelling fails for an unrelated reason — FIRST_VALUE \
               requires a window ORDER BY — which is why the probe carries one); BigQuery \
               documents the modifier on its navigation functions. options.proto:1047 is a plain \
               VERSION_1_1 feature",
        analyzer_gate_errors: &[
            "IGNORE NULLS and RESPECT NULLS in analytic functions are not supported",
        ],
    },
    NullsFirstLastInOrderBy => "NULLS_FIRST_LAST_IN_ORDER_BY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT x FROM UNNEST([1]) x ORDER BY x NULLS FIRST` dry-runs \
               clean, so the gate at resolver_query.cc:7542-7545 ('NULLS FIRST and NULLS LAST are \
               not supported') is open; BigQuery documents the modifier in its ORDER BY syntax. \
               options.proto:1188 is a plain VERSION_1_3 feature",
        analyzer_gate_errors: &["NULLS FIRST and NULLS LAST are not supported"],
    },
    NumericType => "NUMERIC_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT NUMERIC '1.5'` dry-runs clean, so TYPE_NUMERIC's \
               registration (simple_type.cc:213-214) is live — that entry is what puts the name \
               in SimpleType::GetTypeKindIfSimple (:528-531), which is why this is a type-system \
               row and not the literal rejection at resolver_expr.cc:1570. BigQuery documents \
               NUMERIC (DECIMAL) as GA with precision 38, scale 9. options.proto:222 is a bare \
               declaration. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `select cast(1 AS \
               NUMERIC)` and `SELECT DECIMAL '1'`, and refused `SELECT NUMERIC 'abc'` with \
               `Invalid NUMERIC literal: \"abc\" at [1:8]` and `select cast(NUMERIC '0' as bool);` \
               with `Invalid cast from NUMERIC to BOOL at [1:13]`",
        analyzer_gate_errors: &[
            "NUMERIC literals are not supported",
            "DECIMAL literals are not supported",
            "Type not found: NUMERIC",
            "Type not found: DECIMAL",
        ],
    },
    OmitInsertColumnList => "OMIT_INSERT_COLUMN_LIST" {
        in_maximum: true,
        note: "BigQuery-verified: over `va_t (a INT64, b INT64)`, `INSERT INTO <t> VALUES (1, 2)` \
               dry-runs clean, and that statement is what resolver_dml.cc:697 answers `INSERT \
               must specify a column list` to when the feature is off — so the gate is open. \
               BigQuery's DML reference agrees, making the column list optional and saying that \
               omitting it 'includes all columns in the target table in ascending order based on \
               their ordinal positions'. options.proto:1153 is a plain VERSION_1_3 feature",
        analyzer_gate_errors: &["INSERT must specify a column list"],
    },
    OptionsFromStruct => "OPTIONS_FROM_STRUCT" {
        in_maximum: false,
        note: "BigQuery-verified: `CREATE TABLE sq_scratch.options_from_struct_probe (x INT64) \
               OPTIONS(FROM s)` dry-runs as `Syntax error: OPTIONS (FROM <struct_expression>) \
               is not supported at [1:69]` — upstream's own gate (googlesql.tm:12199-12204) \
               word for word — while the same statement written `OPTIONS(description = 'x')` \
               is accepted, so the refusal is the FROM form and not the OPTIONS list. Also \
               in_development (options.proto:881), so MAXIMUM excludes it",
        gate_errors: &["OPTIONS (FROM <struct_expression>) is not supported"],
        analyzer_gate_errors: &["OPTIONS (FROM <struct_expression>) is not supported"],
    },
    OrderByCollate => "ORDER_BY_COLLATE" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT c_string FROM <real table> ORDER BY c_string \
               COLLATE \'und:ci\'` dry-runs to `COLLATE is not supported at [1:57]`, word for \
               word resolver_query.cc:7525-7526 with the feature off, and the aggregate form \
               `ARRAY_AGG(c_string ORDER BY c_string COLLATE \'und:ci\')` answers the same at \
               [1:45]. Ordering an INT64 the same way answers the *same* sentence rather than \
               the type check three lines below it (`COLLATE can only be applied to expressions \
               of type STRING`), which is how the gate is known to be the refusal and not the \
               collation name. options.proto:1011 is a plain VERSION_1_1 feature (2026-08-10)",
        analyzer_gate_errors: &["COLLATE is not supported"],
    },
    OrderByInAggregate => "ORDER_BY_IN_AGGREGATE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT ARRAY_AGG(x ORDER BY x) FROM UNNEST([1,2]) x` dry-runs \
               clean, so the gate at resolver_expr.cc:10222-10224 ('ORDER BY in aggregate function \
               is not supported') is open; BigQuery documents the in-call ORDER BY in the syntax \
               block of ARRAY_AGG, ARRAY_CONCAT_AGG and STRING_AGG, and refuses it elsewhere by \
               signature rather than by this feature. What the open feature does *not* buy is \
               either non-default null order on that ORDER BY: BigQuery refuses ASC NULLS LAST \
               and DESC NULLS FIRST unpositioned, which puts them in \
               product/post_resolver/aggregate.rs. options.proto:1027 is a plain VERSION_1_1 \
               feature",
    },
    OrderedPrimaryKeys => "ORDERED_PRIMARY_KEYS" {
        in_maximum: false,
        note: "BigQuery-verified: `CREATE TABLE sq_scratch.ordered_pk_probe (a INT64, b STRING, \
               PRIMARY KEY (a ASC) NOT ENFORCED)` dry-runs as `Ordering for primary keys is not \
               supported at [1:77]`, and so do the DESC and NULLS LAST spellings, while the same \
               key with no ordering at all is accepted — the key is BigQuery surface, the \
               ordering on it is not. Also in_development (options.proto:1411), so MAXIMUM \
               excludes it",
        gate_errors: &["Ordering for primary keys is not supported"],
    },
    ParameterizedTypes => "PARAMETERIZED_TYPES" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x STRING(10))` dry-runs clean, \
               so the gate at resolver_stmt.cc:2092 ('Parameterized types are not supported') is \
               open. `CAST('a' AS STRING(10))` answers `Parameterized types are not allowed in \
               CAST expressions.` — BigQuery's own scope rule ('You can only use parameterized \
               data types with columns and script variables'), a different sentence from the \
               feature-off one. That refusal reads the resolved tree rather than the syntax: \
               `SELECT CAST(NULL AS NUMERIC(10, 2)) AS amount` and \
               `SELECT CAST(NULL AS STRING(MAX))` dry-run clean \
               (2026-08-05), because upstream's untyped-NULL short-circuit at \
               resolver_expr.cc:7351-7358 emits no ResolvedCast for the modifiers to hang \
               off, as do the untyped empty array under an ARRAY target (:7360-7371, whose \
               else branch answers `Invalid cast from ARRAY<INT64> to STRING` for a non-array \
               one) and an ERROR() call \
               (function_resolver.cc:1488-1513); every other operand keeps them and stays \
               refused, a folded `CAST(1+1 AS NUMERIC(10, 2))` included. \
               options.proto:562 is a bare declaration",
        analyzer_gate_errors: &["Parameterized types are not supported"],
    },
    ParametersInGranteeList => "PARAMETERS_IN_GRANTEE_LIST" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE ROW ACCESS POLICY p1 ON sq_scratch.rap_kv GRANT TO \
               (@@project_id) FILTER USING (key = 321)` is accepted outright, where the \
               feature-off branch of resolver_stmt.cc:6821 answers `The GRANTEE list only \
               supports string literals, not system variables` — a system variable settles it \
               where a query parameter cannot, `GRANT TO (@grantee)` answering `Incomplete query \
               parameters grantee`, which a missing value could explain on its own. Both dry \
               runs 2026-08-02. options.proto:408-415 is a bare declaration with no \
               in_development or ideally_enabled=false, so the annotations are silent",
        analyzer_gate_errors: &[
            "The GRANTEE list only supports string literals, not parameters",
            "The GRANTEE list only supports string literals, not system variables",
        ],
    },
    ParseTimestampWithPrecisionAndTimezone => "PARSE_TIMESTAMP_WITH_PRECISION_AND_TIMEZONE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT PARSE_TIMESTAMP(\'%Y\',\'2020\', precision => 6)` \
               dry-runs as `No matching signature for function PARSE_TIMESTAMP … Signature: \
               PARSE_TIMESTAMP(STRING, STRING, [STRING])`, and that printed list is \
               HideInSupportedSignatureList (function_signature.cc:1983-1988) suppressing the two \
               precision/timezone signatures for want of this feature — so the service is \
               reporting the gate and not a mistyped argument. Registered at \
               builtin_function_internal_2.cc:1244-1266. options.proto:166-167 is a plain \
               VERSION_1_4 feature with no annotation, so it is `in_maximum` and the annotations \
               cannot decide it",
    },
    PipeAggregateWithDifferentialPrivacy => "PIPE_AGGREGATE_WITH_DIFFERENTIAL_PRIVACY" {
        in_maximum: false,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> AGGREGATE WITH \
               DIFFERENTIAL_PRIVACY COUNT(*) AS c GROUP BY x` dry-runs \
               `AGGREGATE WITH DIFFERENTIAL_PRIVACY is not supported at [1:43]`, which is the \
               gate's own sentence (resolver_query.cc:1712-1719). options.proto:811-812 marks it \
               in_development, so it is outside MAXIMUM too",
        analyzer_gate_errors: &["AGGREGATE WITH DIFFERENTIAL_PRIVACY is not supported"],
    },
    PipeAssert => "PIPE_ASSERT" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> ASSERT x > 0` \
               dry-runs `Pipe ASSERT not supported at [1:30]`, the gate's own sentence \
               (resolver_query.cc:2064-2066)",
        analyzer_gate_errors: &["Pipe ASSERT not supported"],
    },
    PipeCallInputTable => "PIPE_CALL_INPUT_TABLE" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `FROM <real table> |> CALL APPENDS(INPUT TABLE, \
               NULL, NULL)` dry-runs to `INPUT TABLE arguments are not supported at [1:39]`, \
               word for word resolver_query.cc:16482-16486. That site tests PIPES and this \
               feature together, and PIPES is separately verified enabled here, so the refusal \
               pins this one. options.proto:2045 is a plain VERSION_1_4 feature (2026-08-10)",
        analyzer_gate_errors: &["INPUT TABLE arguments are not supported"],
    },
    PipeCreateTable => "PIPE_CREATE_TABLE" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> CREATE TABLE \
               sq_scratch.no_such_pipe_ct` dry-runs `Pipe CREATE TABLE not supported at [1:30]`, \
               the shared terminal-operator gate's sentence (resolver_query.cc:2829-2832)",
        analyzer_gate_errors: &["Pipe CREATE TABLE not supported"],
    },
    PipeDescribe => "PIPE_DESCRIBE" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> DESCRIBE` dry-runs \
               `Pipe DESCRIBE not supported at [1:30]`, the gate's own sentence \
               (resolver_query.cc:2264-2266)",
        analyzer_gate_errors: &["Pipe DESCRIBE not supported"],
    },
    PipeExportData => "PIPE_EXPORT_DATA" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> EXPORT DATA \
               OPTIONS(uri='gs://x/y', format='CSV')` dry-runs `Pipe EXPORT DATA not supported \
               at [1:30]`, the shared terminal-operator gate's sentence \
               (resolver_query.cc:2829-2832)",
        analyzer_gate_errors: &["Pipe EXPORT DATA not supported"],
    },
    PipeFinish => "PIPE_FINISH" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> FINISH` dry-runs \
               `Pipe FINISH not supported at [1:30]`, the shared terminal-operator gate's \
               sentence (resolver_query.cc:2829-2832)",
        analyzer_gate_errors: &["Pipe FINISH not supported"],
    },
    PipeFork => "PIPE_FORK" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> FORK (|> WHERE x > \
               0)` dry-runs `Pipe FORK not supported at [1:30]`, the shared terminal-operator \
               gate's sentence (resolver_query.cc:2829-2832); |> FORK is also absent from \
               BigQuery's documented pipe-operator set",
        analyzer_gate_errors: &["Pipe FORK not supported"],
    },
    PipeIf => "PIPE_IF" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> IF x > 0 THEN (|> \
               WHERE true)` dry-runs `Pipe IF not supported at [1:30]`, the gate's own sentence \
               (resolver_query.cc:2388-2390)",
        analyzer_gate_errors: &["Pipe IF not supported"],
    },
    PipeInsert => "PIPE_INSERT" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01 against an existing table, because the target's own \
               `Not found: Table …` answers first: `FROM (SELECT 1 AS k, 2 AS x, 3 AS y) |> \
               INSERT INTO sq_scratch.pk_one` dry-runs `Pipe INSERT not supported at [1:38]`, \
               the shared terminal-operator gate's sentence (resolver_query.cc:2829-2832)",
        analyzer_gate_errors: &["Pipe INSERT not supported"],
    },
    PipeLog => "PIPE_LOG" {
        in_maximum: false,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> LOG` dry-runs \
               `Pipe LOG not supported at [1:30]`, the gate's own sentence \
               (resolver_query.cc:2173-2176). options.proto:771 marks it in_development, so it \
               is outside MAXIMUM too",
        analyzer_gate_errors: &["Pipe LOG not supported"],
    },
    PipeNamedWindows => "PIPE_NAMED_WINDOWS" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> EXTEND SUM(x) OVER \
               w AS s WINDOW w AS (ORDER BY x)` dry-runs clean, and without this feature the \
               resolver refuses the WINDOW clause on pipe SELECT/EXTEND outright \
               (resolver_query.cc:1576-1580, :1631-1635)",
        analyzer_gate_errors: &[
            "Pipe SELECT does not support the WINDOW clause",
            "Pipe EXTEND does not support the WINDOW clause",
        ],
    },
    PipeRecursiveUnion => "PIPE_RECURSIVE_UNION" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x) |> RECURSIVE UNION ALL (|> \
               WHERE x < 5)` dry-runs `Pipe RECURSIVE UNION is not supported at [1:22]`, the \
               gate's own sentence (resolver_query.cc:19398-19400). The sibling case naming a \
               table instead of a subpipeline answers with the table's own error first, so the \
               subpipeline form is the one that reaches the gate",
        analyzer_gate_errors: &["Pipe RECURSIVE UNION is not supported"],
    },
    PipeStaticDescribe => "PIPE_STATIC_DESCRIBE" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> STATIC_DESCRIBE` \
               dry-runs `Pipe STATIC_DESCRIBE not supported at [1:30]`, the gate's own sentence \
               (resolver_query.cc:2298-2301)",
        analyzer_gate_errors: &["Pipe STATIC_DESCRIBE not supported"],
    },
    PipeTee => "PIPE_TEE" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> TEE (|> WHERE x > \
               0)` dry-runs `Pipe TEE not supported at [1:30]`, the shared terminal-operator \
               gate's sentence (resolver_query.cc:2829-2832)",
        analyzer_gate_errors: &["Pipe TEE not supported"],
    },
    PipeWith => "PIPE_WITH" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `FROM (SELECT 1 AS x, 2 AS y) |> WITH w AS (SELECT \
               1)` dry-runs clean, where every pipe operator BigQuery lacks answers `Pipe <name> \
               not supported` at the `|>` instead (resolver_query.cc:2657-2660 is the gate this \
               one passes)",
        analyzer_gate_errors: &["Pipe WITH not supported"],
    },
    Pipes => "PIPES" {
        in_maximum: true,
        note: "BigQuery-verified 2026-08-01: `(SELECT 1 AS x) |> WHERE x > 0` dry-runs clean, so \
               the gate at resolver_query.cc:1211-1214 ('Pipe query syntax not supported') is \
               open; BigQuery documents pipe query syntax",
        gate_errors: &[
            "Alias not allowed on parenthesized outer query",
            "Unexpected FROM",
            "Unexpected |",
        ],
        analyzer_gate_errors: &["Pipe query syntax not supported"],
    },
    Pivot => "PIVOT" {
        in_maximum: true,
        note: "BigQuery-verified 2026-07-30: `SELECT * FROM (SELECT 1 AS k, 'x' AS v) \
               PIVOT(COUNT(v) FOR k IN (1))` dry-runs clean; the grammar is ungated and \
               ResolvePivotClause checks FEATURE_PIVOT (resolver_query.cc:12661-12670)",
        analyzer_gate_errors: &["PIVOT is not supported"],
    },
    Qualify => "QUALIFY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT x FROM (SELECT 1 AS x) QUALIFY ROW_NUMBER() OVER \
               (ORDER BY x) = 1` dry-runs clean; BigQuery also reserves the keyword, which \
               `product::reserves_keyword` states independently",
        gate_errors: &["QUALIFY is not supported"],
    },
    RangeType => "RANGE_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(NULL AS RANGE<DATE>)` dry-runs clean, so \
               RangeType::IsSupportedType (range_type.cc:76-82) is open; BigQuery documents \
               RANGE<DATE|DATETIME|TIMESTAMP> as GA. The `range_type` production itself is \
               ungated in googlesql.tm, which is why ParserImpact is None. options.proto:652 \
               is a bare declaration",
    },
    RelaxedWithRecursive => "RELAXED_WITH_RECURSIVE" {
        in_maximum: false,
        note: "BigQuery-verified with three witnesses: `WITH RECURSIVE q AS (SELECT 1 AS n UNION \
               ALL SELECT COUNT(*) FROM q) SELECT * FROM q` dry-runs clean, as do the DISTINCT \
               form and the analytic form `SELECT SUM(n) OVER () FROM q`. With the feature off, \
               resolver_query.cc:10654-10658 and :10666-10669 refuse exactly those — `A \
               subquery containing a recursive reference must not use DISTINCT, GROUP BY, or \
               any aggregate function` and `... must not use an analytic function`. The \
               unrelaxed refusals are still in force, which is the control: a recursive \
               reference inside an expression subquery answers `A recursive reference from \
               inside an expression subquery is not allowed at [1:73]`. \
               options.proto:2048-2051 marks it in_development, so MAXIMUM excludes it \
               (2026-08-10). The relaxation's other three branches measured the same way on \
               2026-09-27: a recursive reference as the right operand of a LEFT JOIN, the left \
               of a RIGHT JOIN, or either side of a FULL JOIN dry-runs clean and executes \
               (`smallquery-spectests` query/recursive-cte-relaxed-terms.yml)",
        analyzer_gate_errors: &[
            "A subquery containing a recursive reference must not use DISTINCT, GROUP BY, or \
             any aggregate function",
            "A subquery containing a recursive reference must not use an analytic function",
            "A query containing a recursive reference must not be used as the right operand of \
             a LEFT JOIN",
            "A query containing a recursive reference must not be used as the left operand of \
             a RIGHT JOIN",
            "A query containing a recursive reference must not be used as an operand of a FULL \
             OUTER JOIN",
        ],
    },
    Remote => "REMOTE_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified: CREATE FUNCTION sq_scratch.f() RETURNS INT64 \
               REMOTE WITH CONNECTION `us.myconn` dry-runs past the parser to \
               'Not found: Connection myconn', so the first arm's gate in \
               `remote_with_connection_clause` (`googlesql.tm:2429`) is open; \
               BigQuery also documents it",
        gate_errors: &["Keyword REMOTE is not supported"],
    },
    RemoteModel => "REMOTE_MODEL" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE OR REPLACE MODEL sq_scratch.m REMOTE \
               OPTIONS(endpoint='https://example.com')` dry-runs past the resolver to BQML's \
               own `Unsupported remote model endpoint …`, and the WITH CONNECTION form reaches \
               the catalog's `Not found: Connection c`, so the four gates \
               resolver_stmt.cc:3426-3466 raise without it (`REMOTE is not supported`, `INPUT \
               and OUTPUT clause is not supported`, `WITH CONNECTION is not supported`, `The AS \
               SELECT clause is required for CREATE MODEL`) are all open. `CREATE MODEL … INPUT \
               (f INT64) OUTPUT (label INT64) OPTIONS(model_type='linear_reg')` likewise \
               reaches BQML's `CREATE MODEL statements with model type LINEAR_REG should be \
               followed by an AS SELECT statement.` rather than the INPUT/OUTPUT gate. \
               options.proto:1583-1584 is a VERSION_1_4 declaration (dry runs 2026-08-02)",
        analyzer_gate_errors: &[
            "REMOTE is not supported",
            "INPUT and OUTPUT clause is not supported",
            "WITH CONNECTION is not supported",
            "The AS SELECT clause is required for CREATE MODEL",
            "Either the AS SELECT clause or AS aliased query list is required for CREATE MODEL",
        ],
    },
    Repeat => "REPEAT" {
        in_maximum: true,
        note: "BigQuery-verified: `REPEAT SELECT 1; UNTIL TRUE END REPEAT;` dry-runs clean",
        gate_errors: &["REPEAT is not supported"],
    },
    ReplaceFields => "REPLACE_FIELDS" {
        in_maximum: true,
        note: "BigQuery-verified: `select replace_fields(some_proto, 0 as int32_field)` dry-runs to \
               `REPLACE_FIELDS() is not supported at [1:8]`, byte for byte the gate message at \
               resolver_expr.cc:3672, so the feature is off. The syntax parses unconditionally \
               upstream, so this cannot change a recorded tree",
        analyzer_gate_errors: &["REPLACE_FIELDS() is not supported"],
    },
    RoundWithRoundingMode => "ROUND_WITH_ROUNDING_MODE" {
        in_maximum: true,
        note: "BigQuery-verified by reading the catalog back: `SELECT ROUND(1.5, 0, \
               \'ROUND_HALF_EVEN\')` dry-runs to a `No matching signature for function ROUND` \
               listing that *includes* `Signature: ROUND(NUMERIC, INT64, ROUNDING_MODE)` and \
               `Signature: ROUND(BIGNUMERIC, INT64, ROUNDING_MODE)`, failing only on `At least \
               one argument must have NUMERIC type` — the three-argument signatures this \
               feature adds are present, and the FLOAT64 literal is what missed them. \
               options.proto:658 is a bare declaration (2026-08-10)",
    },
    RowType => "ROW_TYPE" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT CAST(NULL AS ROW)` dry-runs to `Type not \
               found: `ROW` at [1:21]` and `SELECT ROW(1, 2)` to `Function not found: ROW; Did \
               you mean pow?`, so neither the type name nor the constructor exists. What upstream \
               makes a ROW *out of* is a range variable, and BigQuery makes a STRUCT of it \
               instead — `SELECT TYPEOF(t) FROM (SELECT 1 AS x, 'a' AS y) AS t` really returns \
               `STRUCT<x INT64, y STRING>`, and the service's own refusals spell it STRUCT too \
               (`FROM sq_scratch.sweep AS t |> AGGREGATE COUNT(*) GROUP BY t` answers `Grouping \
               by expressions of type STRUCT containing JSON is not allowed at [1:59]`). The \
               direction that matters for the port: `SELECT t FROM sq_scratch.sweep AS t` and \
               `FROM sq_scratch.sweep AS t |> SELECT t` are both accepted outright, where \
               upstream with the feature on refuses `Returning expressions of type ROW is not \
               allowed`, so porting that refusal would reject SQL the service runs. \
               options.proto:2099-2101 marks FEATURE_ROW_TYPE in_development, so MAXIMUM excludes \
               it and the corpus reaches it only through explicit `+ROW_TYPE` directives. This \
               row is a verdict and not a lever: the 119 cases over it die at `Table not found: \
               KeyValueLazy` / `KeyValueFindOnly`, which is not a comparison, so no gate here is \
               consulted — `crate::reference::catalog`'s `Blocker::BigQueryLacksTheCapability` is \
               what takes them out of the denominator",
    },
    RunStatement => "RUN_STATEMENT" {
        in_maximum: false,
        note: "BigQuery-verified: both spellings of the production — `RUN \
               'gs://bucket/script.sql'` and `RUN sq_scratch.some_run (a = 'b')` — dry-run as \
               `RUN statement is not supported. at [1:1]`, upstream's own gate \
               (googlesql.tm:1545, :1552) word for word. Also in_development \
               (options.proto:2058), so MAXIMUM excludes it",
        gate_errors: &["RUN statement is not supported."],
    },
    SafeFunctionCall => "SAFE_FUNCTION_CALL" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT SAFE.SUBSTR('abc', 1)` dry-runs clean, so the gate at \
               resolver_expr.cc:11839-11846 ('Function calls with SAFE are not supported') is \
               open — `SAFE.F(…)` parses as an ordinary path-prefixed call, so the gate is \
               entirely the resolver's. BigQuery documents SAFE-prefixed calls. options.proto:1069 \
               is a plain VERSION_1_2 feature. \
               `analyzer_gate_errors` are the sentences upstream raises where it meets the gated \
               construct, so the corpus also records them on inputs BigQuery refuses later; \
               dry runs against bigquerytest-503519 on 2026-11-07 accepted `select safe.concat(\"a\")`, \
               and refused `select saFE.Concav('abc')` with `Function not found: Concav; Did you \
               mean saFE.concat? at [1:8]`",
        analyzer_gate_errors: &[
            "Function calls with SAFE are not supported",
        ],
    },
    ScriptLabel => "SCRIPT_LABEL" {
        in_maximum: true,
        note: "BigQuery-verified: `outer_label: BEGIN SELECT 1; END outer_label;` and \
               `outer_label: LOOP BREAK outer_label; END LOOP;` both dry-run clean, reaching \
               the label on a block and the label on a BREAK, which are separate call sites of \
               upstream's ValidateLabelSupport; the unlabelled `BEGIN SELECT 1; END;` is \
               equally accepted, so the acceptance is not the block's",
        gate_errors: &["Script labels are not supported"],
    },
    SelectStarExceptReplace => "SELECT_STAR_EXCEPT_REPLACE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT * EXCEPT (x) FROM (SELECT 1 AS x, 2 AS y)` and \
               `SELECT * REPLACE (3 AS x) FROM (SELECT 1 AS x, 2 AS y)` both dry-run clean, so \
               both halves of the gate at resolver_query.cc:6459-6467 are open. The grammar takes \
               `star_modifiers` unconditionally (googlesql.tm:6142), so the gate is entirely the \
               resolver's. options.proto:1020-1023 is a plain VERSION_1_1 feature",
        analyzer_gate_errors: &[
            "SELECT * EXCEPT is not supported",
            "SELECT * REPLACE is not supported",
        ],
    },
    SequenceArg => "SEQUENCE_ARG" {
        in_maximum: false,
        note: "BigQuery-verified: `SELECT COUNT(SEQUENCE sq_scratch.s)` and `SELECT \
               LOWER(SEQUENCE sq_scratch.s)` both dry-run as `Sequence args are not supported \
               at [1:14]`, word for word the refusal resolver_expr.cc:11058 raises with the \
               feature off, positioned at the argument and raised after the function lookup \
               (`SELECT foo(SEQUENCE sq_scratch.s)` answers `Function not found: foo at \
               [1:8]`). The grammar takes `sequence_arg` unconditionally \
               (googlesql.tm:11181-11185), so the gate is entirely the resolver's. \
               options.proto:1633-1636 marks the feature in_development, which is why MAXIMUM \
               excludes it (dry runs 2026-08-02)",
        analyzer_gate_errors: &["Sequence args are not supported"],
    },
    SpannerLegacyDdl => "SPANNER_LEGACY_DDL" {
        in_maximum: false,
        note: "options.proto:669-677: 'meant to allow Cloud Spanner Emulator to use GoogleSQL' \
               and 'Spanner-specific syntax is not supported outside of this mode and will \
               cause parsing errors'; also ideally_enabled=false + in_development",
        gate_errors: &[
            "PRIMARY KEY must be defined in the table element list as column attribute or constraint.",
            "A table must define at least one column.",
            "null_filtered is not a supported object type",
        ],
    },
    SqlGraph => "SQL_GRAPH" {
        in_maximum: true,
        note: "BigQuery-verified: over a property graph `pg` (a Person node keyed on gt_person.id, a \
               Knows edge), `SELECT * FROM GRAPH_TABLE(pg MATCH (n:Person) COLUMNS (n.id AS id))` \
               dry-runs clean, likewise `COLUMNS (n.name AS nm)` — so a GraphElementType was \
               constructed and a property read off it, which is the type gate at \
               graph_element_type.cc:191 (and graph_path_type.cc:72) open, and the resolver gate at \
               graph_query_resolver.cc:622 (`Graph query is not supported`) open with it. Not \
               referenced under googlesql/parser/: the graph grammar parses unconditionally. \
               options.proto:1441 is a plain VERSION_1_4 feature. Pre-GA surface: BigQuery banners \
               its graph documentation Preview, so this verdict can be withdrawn in a way a GA one \
               cannot",
        analyzer_gate_errors: &["Graph query is not supported"],
    },
    SqlGraphAdvancedQuery => "SQL_GRAPH_ADVANCED_QUERY" {
        in_maximum: true,
        note: "BigQuery-verified at both gates. :648 (`Graph query with GQL extension is not \
               supported`): all four of `GRAPH pg MATCH (n) RETURN 1 AS x`, `… LET y = 1 RETURN y AS \
               c1`, `… RETURN 1 AS x NEXT RETURN 2 AS y` and `… FILTER n.id > 0 RETURN n.id AS id` \
               dry-run clean — the top-level GQL statement plus the linear-composition operators \
               this feature names. :832 (`GQL subquery is not supported`): `GRAPH pg RETURN EXISTS { \
               (p:Person)-[k:Knows]->(q:Person) } AS r` and `… EXISTS { (p:Person) } …` validate, \
               which are the bare-pattern production that site serves, and `… EXISTS { MATCH \
               (p:Person) } …` validates too. Not referenced under googlesql/parser/. \
               options.proto:1450 is a plain VERSION_1_4 feature. Pre-GA surface: BigQuery banners \
               its graph documentation Preview, so this verdict can be withdrawn in a way a GA one \
               cannot",
        analyzer_gate_errors: &[
            "Graph query with GQL extension is not supported",
            "GQL subquery is not supported",
        ],
    },
    SqlGraphBoundedPathQuantification => "SQL_GRAPH_BOUNDED_PATH_QUANTIFICATION" {
        in_maximum: true,
        note: "BigQuery-verified: `GRAPH pg MATCH (a)-[e]->{1,3}(b) RETURN 1 AS x` dry-runs clean, \
               so the gate at graph_query_resolver.cc:1995 (`Graph query with quantifiers is not \
               supported`) is open, and with it the group-variable construction at :4798. Not \
               referenced under googlesql/parser/. options.proto:1463 is a plain VERSION_1_4 \
               feature. Pre-GA surface: BigQuery banners its graph documentation Preview, so this \
               verdict can be withdrawn in a way a GA one cannot",
        analyzer_gate_errors: &["Graph query with quantifiers is not supported"],
    },
    SqlGraphCall => "SQL_GRAPH_CALL" {
        in_maximum: true,
        note: "BigQuery-verified by the accepted inline forms `GRAPH pg MATCH (n) CALL (n) { RETURN \
               n AS m } RETURN m AS m` and `GRAPH pg MATCH (n) OPTIONAL CALL (n) { RETURN n AS m } \
               RETURN m AS m`; disabling the upstream gate at graph_query_resolver.cc:4077/4261 \
               answers `CALL is not supported`. Not referenced under googlesql/parser/. \
               options.proto:1543 is a plain VERSION_1_4 feature. Pre-GA surface: BigQuery banners \
               its graph documentation Preview, so this verdict can be withdrawn in a way a GA one \
               cannot",
        analyzer_gate_errors: &["CALL is not supported"],
    },
    SqlGraphCheapestPath => "SQL_GRAPH_CHEAPEST_PATH" {
        in_maximum: true,
        note: "BigQuery-verified: over the property graph `pg`, `GRAPH <dataset>.pg MATCH ANY \
               CHEAPEST (a)-[e COST 1.0]->(b) RETURN 1 AS x` dry-runs clean, so both gates this \
               feature guards are open — the cost definition at graph_query_resolver.cc:1368-1372 \
               (`Cost definition is not supported`) and the CHEAPEST search prefix at \
               :1867-1871 (`CHEAPEST search is unimplemented`). The ALL spelling confirms it \
               from the far side: `MATCH ALL CHEAPEST (a)-[e COST 1.0]->(b)` answers `ALL \
               CHEAPEST search is not supported at [1:27]`, which is :1883-1884, reachable only \
               once the feature check at :1877-1882 has passed. Dropping the cost answers the \
               AST-level `CHEAPEST search prefix must include at least one edge cost \
               expression` (:472-475), which is not feature-gated and settles nothing on its \
               own. options.proto:1536 is a plain VERSION_1_4 feature. Pre-GA surface: BigQuery \
               banners its graph documentation Preview, so this verdict can be withdrawn in a \
               way a GA one cannot (2026-08-10)",
        analyzer_gate_errors: &[
            "Cost definition is not supported",
            "CHEAPEST search is unimplemented",
        ],
    },
    SqlGraphDefaultLabelAndPropertyDefinitionOptions => "SQL_GRAPH_DEFAULT_LABEL_AND_PROPERTY_DEFINITION_OPTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: in a CREATE PROPERTY GRAPH dry run, `DEFAULT LABEL OPTIONS \
               (synonyms = ['human', 'individual'])` validates, so the gate at \
               graph_ddl_resolver.cc:1081-1083 (`OPTIONS clause is not supported for labels`) is \
               open; the derived-property site (:929-931, `… for property definitions`) is reached \
               too, `PROPERTIES (id, name AS nm OPTIONS (description = 'the name'))` validating in \
               turn. The accepted option set is `{description, synonyms}` at both sites, singly and \
               combined. **BigQuery's own DDL reference has a one-character typo**: it prints \
               `descriptions`, which the service answers `Unknown option: descriptions at [4:28]` — \
               the same generic name-lookup miss a deliberately bogus `zzz_not_an_option` gets, at \
               the same position shape, so the plural is simply not in the option table. \
               options.proto:1553 is a plain VERSION_1_4 feature with no annotation. Pre-GA surface: \
               BigQuery banners its graph documentation Preview, so this verdict can be withdrawn in \
               a way a GA one cannot",
        analyzer_gate_errors: &[
            "OPTIONS clause is not supported for labels",
            "OPTIONS clause is not supported for property definitions",
        ],
    },
    SqlGraphExposeGraphElement => "SQL_GRAPH_EXPOSE_GRAPH_ELEMENT" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT TO_JSON(n) AS j FROM GRAPH_TABLE(pg MATCH (n:Person) \
               COLUMNS (n AS n))` dry-runs clean — a GraphElementType crossing out of the graph \
               query into ordinary SQL, which is `CheckGraphElementExpr` not being reached \
               (resolver_expr.cc:1455-1459) — and so do `GRAPH pg MATCH (n:Person) RETURN TO_JSON(n) \
               AS j` and a `LET m = n` variant. The feature's other site is the COLUMNS-less \
               GRAPH_TABLE at graph_query_resolver.cc:706-710 (`Graph query without COLUMNS clause \
               is not supported`), reading the same bit. options.proto:1455 is a plain VERSION_1_4 \
               feature. Pre-GA surface: BigQuery banners its graph documentation Preview, so this \
               verdict can be withdrawn in a way a GA one cannot",
        analyzer_gate_errors: &["Graph query without COLUMNS clause is not supported"],
    },
    SqlGraphMeasureAllowColumns => "SQL_GRAPH_MEASURE_ALLOW_COLUMNS" {
        in_maximum: true,
        note: "BigQuery-verified: in a CREATE PROPERTY GRAPH dry run, `LABEL Person PROPERTIES (id, \
               MEASURE(COUNT(name)) AS n_names)` — `name` a column of the element table but *not* \
               declared a property — answers `Columns are not supported in graph measure property \
               expressions at [4:48]`, upstream's own gate with the feature off \
               (resolver_expr.cc:2149-2153), while the same statement with `name` declared \
               (`PROPERTIES (id, name, MEASURE(COUNT(name)) AS n_names)`) validates. \
               options.proto:1565 is a plain VERSION_1_4 feature with no annotation, so the \
               annotations do not decide it. Pre-GA surface: BigQuery banners its graph \
               documentation Preview, so this verdict can be withdrawn in a way a GA one cannot",
        analyzer_gate_errors: &["Columns are not supported in graph measure property expressions"],
    },
    SqlGraphMeasureDdl => "SQL_GRAPH_MEASURE_DDL" {
        in_maximum: true,
        note: "BigQuery-verified: `MEASURE(COUNT(id)) AS cnt` inside a PROPERTIES (…) list validates \
               in a CREATE PROPERTY GRAPH dry run, so the gate at graph_ddl_resolver.cc:942-944 \
               (`MEASURE is not supported for property definitions`, which upstream's own corpus \
               records at analyzer/testdata/create_property_graph.test:5671) is open. BigQuery's DDL \
               reference documents MEASURE(AGG(prop)) AS name as a derived_property, and agrees. \
               options.proto:1558 is a plain VERSION_1_4 feature with no annotation. Pre-GA surface: \
               BigQuery banners its graph documentation Preview, so this verdict can be withdrawn in \
               a way a GA one cannot",
        analyzer_gate_errors: &["MEASURE is not supported for property definitions"],
    },
    SqlGraphPathMode => "SQL_GRAPH_PATH_MODE" {
        in_maximum: true,
        note: "BigQuery-verified: over the property graph `pg`, all three path modes dry-run \
               clean — `SELECT * FROM GRAPH_TABLE(<dataset>.pg MATCH TRAIL (a)-[e]->(b) COLUMNS \
               (1 AS x))`, and the same with WALK and with ACYCLIC — against the no-mode \
               control, which is also clean. graph_query_resolver.cc:1783-1787 raises `path \
               mode is not supported` for any mode other than PATH_MODE_UNSPECIFIED with the \
               feature off, so the gate is open. options.proto:1501 is a plain VERSION_1_4 \
               feature. Pre-GA surface: BigQuery banners its graph documentation Preview, so \
               this verdict can be withdrawn in a way a GA one cannot (2026-08-10). Three of \
               four is the whole story and the fourth is a separate verdict: SIMPLE is refused \
               with the unpositioned `SIMPLE path mode not supported`, which is the service's \
               own validator sitting *after* this gate rather than the gate itself — measured \
               2026-08-14, pinned in `smallquery-spectests`' graph/match.yml, and scored here by \
               `analyzer::applicability::MEASURED_REFUSALS`",
        analyzer_gate_errors: &["path mode is not supported"],
    },
    SqlGraphPathSearchPrefixPathCount => "SQL_GRAPH_PATH_SEARCH_PREFIX_PATH_COUNT" {
        in_maximum: true,
        note: "BigQuery-verified as absent, and isolated to the *count*: over the property graph \
               `pg`, `GRAPH <dataset>.pg MATCH SHORTEST 2 (a)-[e]->(b) RETURN 1 AS x` dry-runs \
               to `Path search prefix with path count is not supported at [1:36]`, word for \
               word graph_query_resolver.cc:1799-1802 with the feature off, while the \
               countless prefixes `MATCH ANY (a)-[e]->(b)` and `MATCH ANY SHORTEST \
               (a)-[e]->(b)` are both accepted outright. options.proto:1495 is a plain \
               VERSION_1_4 feature (2026-08-10)",
        analyzer_gate_errors: &["Path search prefix with path count is not supported"],
    },
    SqlGraphPathType => "SQL_GRAPH_PATH_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified, and isolated: `SELECT * FROM GRAPH_TABLE(pg MATCH p = (a)-[e]->(b) \
               COLUMNS (PATH_LENGTH(p) AS n))` dry-runs clean, which needs neither \
               SQL_GRAPH_ADVANCED_QUERY nor any other graph row — the GRAPH_PATH type is constructed \
               by the `p =` and consumed by PATH_LENGTH, so the gate at graph_path_type.cc:72 is \
               open. The standalone `GRAPH pg MATCH p = (a)-[e]->(b) RETURN PATH_LENGTH(p) AS n` \
               validates as well. Not referenced under googlesql/parser/. options.proto:1484 is a \
               plain VERSION_1_4 feature. Pre-GA surface: BigQuery banners its graph documentation \
               Preview, so this verdict can be withdrawn in a way a GA one cannot",
    },
    SqlGraphReturnExtensions => "SQL_GRAPH_RETURN_EXTENSIONS" {
        in_maximum: true,
        note: "BigQuery-verified by `GRAPH pg MATCH (n) WITH n.id AS id RETURN id AS id`, \
               aggregate-only RETURN and RETURN star mixed with another item; the gate at \
               graph_query_resolver.cc:4560 answers `WITH is not supported`. Not referenced under \
               googlesql/parser/. options.proto:1482 is a plain VERSION_1_4 feature. Pre-GA surface: \
               BigQuery banners its graph documentation Preview, so this verdict can be withdrawn in \
               a way a GA one cannot",
        analyzer_gate_errors: &["WITH is not supported"],
    },
    SqlGraphSetOperationPropagationMode => "SQL_GRAPH_SET_OPERATION_PROPAGATION_MODE" {
        in_maximum: true,
        note: "BigQuery-verified off on 2026-07-30: each of `GRAPH sq_scratch.pg RETURN 1 AS x FULL \
               UNION ALL RETURN 2 AS y`, and the corresponding LEFT and INNER spellings, reaches the \
               graph analyzer and answers `Gql set operation does not support column propagation \
               mode at [1:35]`. The installed reference analyzer agrees. The grammar is \
               unconditional; the analyzer gate is graph_query_resolver.cc:3038-3047. \
               options.proto:1549 is a VERSION_1_4 feature. Pre-GA surface: BigQuery banners its \
               graph documentation Preview, so this verdict can be withdrawn in a way a GA one \
               cannot",
        analyzer_gate_errors: &["Gql set operation does not support column propagation mode"],
    },
    SqlGraphTerminalInsert => "SQL_GRAPH_TERMINAL_INSERT" {
        in_maximum: false,
        note: "BigQuery-verified: `GRAPH pg INSERT (n:Person {id: 1})` dry-runs to `Graph INSERT is \
               not supported at [1:39]`, upstream's own gate with the feature off, against a \
               property graph whose CREATE succeeded and whose other GQL forms validate — so this is \
               the feature and not a missing graph. The gate is the AST_GQL_INSERT arm of the GQL \
               operator dispatch (graph_query_resolver.cc:2905-2906) and **not** in \
               graph_dml_resolver.cc, which is where a reader coming from the DML side looks and \
               concludes upstream has no gate at all. in_development (options.proto:1576), so it is \
               outside MAXIMUM too. Pre-GA surface: BigQuery banners its graph documentation \
               Preview, so this verdict can be withdrawn in a way a GA one cannot",
        analyzer_gate_errors: &["Graph INSERT is not supported"],
    },
    SqlGraphUnboundedPathQuantification => "SQL_GRAPH_UNBOUNDED_PATH_QUANTIFICATION" {
        in_maximum: true,
        note: "BigQuery-verified: `GRAPH pg MATCH (a)-[e]->{1,}(b) RETURN 1 AS x` and `GRAPH pg \
               MATCH (a)-[e]->*(b) RETURN 1 AS x` both dry-run to `Unbounded quantifier is not \
               supported at [1:54]`, upstream's own gate (graph_query_resolver.cc:582-584) with the \
               feature off — while the bounded `{1,3}` form validates, so \
               SQL_GRAPH_BOUNDED_PATH_QUANTIFICATION is on and this one is off. The row is \
               `in_maximum` all the same: options.proto:1469 is a plain VERSION_1_4 feature with no \
               annotation, which is exactly the case the annotations cannot decide. Pre-GA surface: \
               BigQuery banners its graph documentation Preview, so this verdict can be withdrawn in \
               a way a GA one cannot",
        analyzer_gate_errors: &["Unbounded quantifier is not supported"],
    },
    StatementWithPipeOperators => "STATEMENT_WITH_PIPE_OPERATORS" {
        in_maximum: false,
        note: "ideally_enabled=false (options.proto:925), so excluded from MAXIMUM: \
               pipe operators on non-query statements are not shipped language",
        gate_errors: &["Pipe operators are not supported on this statement"],
    },
    StratifiedReservoirTablesample => "STRATIFIED_RESERVOIR_TABLESAMPLE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT * FROM (SELECT 1 AS x) TABLESAMPLE SYSTEM \
               (1 ROWS PARTITION BY x)` reaches the method-specific positioned error `The \
               TABLESAMPLE SYSTEM method does not support PARTITION BY. Remove PARTITION BY, or \
               use the TABLESAMPLE RESERVOIR method at [1:58]`, proving it passed the earlier feature-off \
               `TABLESAMPLE does not support the PARTITION BY clause` gate at \
               resolver_query.cc:14829-14840. options.proto:395-397 is a plain declaration",
        analyzer_gate_errors: &["TABLESAMPLE does not support the PARTITION BY clause"],
    },
    StructBracedConstructors => "STRUCT_BRACED_CONSTRUCTORS" {
        in_maximum: false,
        note: "declared but unreferenced: no call site anywhere under googlesql/ outside \
               options.proto and the two corpus files named for it (re-checked 2026-08-03), so \
               the setting cannot change any output. options.proto:1809-1812 marks it \
               in_development, so MaximumFeatures() (language_options.cc:151-171) leaves it out. \
               BigQuery has no braced struct constructor syntax; the row exists because the \
               parser corpus names the feature",
    },
    StructPositionalAccessor => "STRUCT_POSITIONAL_ACCESSOR" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT STRUCT(1 AS a, 2 AS b)[0]` and its `[OFFSET(0)]` / \
               `[ORDINAL(1)]` / `[SAFE_OFFSET(0)]` spellings all dry-run clean, and \
               `SELECT STRUCT(1 AS a)[OFFSET(5)]` answers `Field offset 5 is out of bounds in \
               STRUCT<a INT64> at [1:23]` — a sentence only ResolveStructSubscriptElementAccess \
               raises (resolver_expr.cc:7924-7931), so the branch at :7687-7693 was taken. \
               options.proto:1586 is a plain VERSION_1_4 feature with neither in_development nor \
               ideally_enabled=false, so the annotations are silent, and the feature has no \
               analyzer-corpus coverage to read a verdict off either",
    },
    TableValuedFunctions => "TABLE_VALUED_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT * FROM APPENDS(TABLE sq_scratch.sweep, NULL, NULL)` \
               dry-runs clean, as do `GAP_FILL(TABLE …, 'c_timestamp', INTERVAL 1 DAY)` and \
               `VECTOR_SEARCH(TABLE …, 'c_arr_float64', TABLE …, top_k => 3)`, so the gate at \
               resolver_query.cc:16044 ('Table-valued functions are not supported') is open. \
               The gate precedes the catalog lookup, which is how it is known to be open and \
               not a lookup succeeding: an unknown name answers `Table-valued function not \
               found: no_such_tvf_xyz at [1:15]` rather than the gate sentence. The service \
               also shows which argument kinds the fork carries: relation \
               (`APPENDS(sq_scratch.sweep, …)` answers `… argument 1 must be a relation (i.e. \
               table subquery); if you meant to refer to table sq_scratch.sweep then add the \
               TABLE keyword …`), model (`APPENDS(TABLE …, MODEL sq_scratch.m, NULL)` answers \
               `Not found: Model …`), connection (`… CONNECTION sq_scratch.c …` answers \
               `Connection not found: sq_scratch.c at [1:58]`) and descriptor \
               (`DESCRIPTOR(1+1)` is a *syntax* error and `DESCRIPTOR(unknown_col)` raises no \
               name error, so it is the grammar's descriptor_argument and not a call) — but \
               NOT graph: `no_such_tvf_xyz(GRAPH g)` answers `Syntax error: Expected \")\" but \
               got identifier \"g\" at [1:37]` and `APPENDS(TABLE …, GRAPH, NULL)` answers \
               `Unrecognized name: GRAPH`, i.e. the fork has no graph_clause and reads GRAPH \
               as an ordinary identifier. options.proto:194 is a bare declaration, so the \
               annotations do not settle it and the service does (dry runs 2026-07-31)",
        analyzer_gate_errors: &["Table-valued functions are not supported"],
    },
    Tablesample => "TABLESAMPLE" {
        in_maximum: true,
        note: "BigQuery accepts TABLESAMPLE SYSTEM, so the resolver gate at \
               resolver_query.cc:14799-14800 is open. The grammar is unconditional and \
               options.proto:146-148 is a plain declaration",
        analyzer_gate_errors: &["TABLESAMPLE not supported"],
    },
    TablesampleFromTableValuedFunctions => "TABLESAMPLE_FROM_TABLE_VALUED_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified as ABSENT: `SELECT * FROM APPENDS(TABLE sq_scratch.sweep, \
               NULL, NULL) TABLESAMPLE SYSTEM (10 PERCENT)` dry-runs to `TABLESAMPLE from \
               table-valued function calls is not supported at [1:59]`, upstream's own gate \
               sentence (resolver_query.cc:16394-16397) raised only when this feature is off, \
               while the same TABLESAMPLE over a plain table is accepted (the TABLESAMPLE row \
               above) and the same TVF call without it is accepted. So it is this feature that \
               is off and neither TABLESAMPLE nor the TVF. options.proto:287 is a bare \
               declaration, so the annotations do not settle it and the service does (dry run \
               2026-07-31)",
        analyzer_gate_errors: &["TABLESAMPLE from table-valued function calls is not supported"],
    },
    TagDataPolicyDdl => "TAG_DATA_POLICY_DDL" {
        in_maximum: false,
        note: "BigQuery-verified, and its refusal is *not* upstream's gate sentence: `CREATE \
               DATA_POLICY sq_scratch.dp_probe WITH CONDITION (TRUE)` dry-runs as `Syntax \
               error: Expected end of input but got keyword WITH at [1:40]`, and `ALTER \
               DATA_POLICY sq_scratch.dp_probe SET CONDITION (TRUE)` as `Syntax error: \
               Expected keyword AS or keyword DEFAULT or keyword ON or keyword OPTIONS but got \
               identifier \"CONDITION\" at [1:43]`. BigQuery's grammar has no condition clause \
               to gate, where upstream has one and gates it, so the `gate_errors` below are \
               upstream's words for reading the corpus and never this port's answer — the port \
               already matches the service on both probes. The DDL either side of the \
               condition is BigQuery surface (`CREATE DATA_POLICY sq_scratch.dp_probe` and \
               `ALTER DATA_POLICY sq_scratch.dp_probe SET OPTIONS(description = 'x')` both \
               parse). Also in_development (options.proto:2202), so MAXIMUM excludes it; it \
               changes the node kind CREATE/ALTER DATA_POLICY builds",
        gate_errors: &[
            "WITH CONDITION is not supported.",
            "SET CONDITION is not supported.",
        ],
    },
    TemplateFunctions => "TEMPLATE_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TEMP FUNCTION anyf(x ANY TYPE) AS (x + 1); SELECT \
               anyf(1)`, the two-argument `(x ANY TYPE, y ANY TYPE)` spelling, the persistent \
               `CREATE FUNCTION sq_scratch.sweep_anyf(x ANY TYPE) AS (x + 1)` and the \
               table form `CREATE TABLE FUNCTION sq_scratch.tf(t ANY TABLE) AS (SELECT 1 AS c)` \
               all dry-run clean, so the gate at resolver_stmt.cc:6153 (`Functions with \
               templated arguments are not supported`) is open. The table form has to be the \
               *persistent* one: `CREATE TEMP TABLE FUNCTION` answers the unpositioned `CREATE \
               TEMPORARY TABLE FUNCTION statements are not currently supported.` whatever its \
               arguments, which is a statement-kind refusal and measures nothing about this \
               feature. The neighbouring kinds are refused by a \
               gate this feature does not reach: `(x ANY PROTO|ANY ENUM|ANY STRUCT|ANY ARRAY)` \
               each answer `Templated arguments other than ANY TYPE or ANY TABLE in function \
               declarations are not supported yet`, the ANY-STRING-less spelling of \
               resolver_stmt.cc:6182 — so FEATURE_ANY_STRING_TEMPLATED_ARGUMENT is off — and \
               `(x ANY TABLE)` on a scalar CREATE FUNCTION answers `TABLE parameters are not \
               allowed in CREATE FUNCTION statement`. options.proto:211 is a bare declaration, \
               so MAXIMUM includes it (dry runs 2026-08-01)",
        analyzer_gate_errors: &["Functions with templated arguments are not supported"],
    },
    TimeBucketFunctions => "TIME_BUCKET_FUNCTIONS" {
        in_maximum: true,
        note: "BigQuery-verified, every name in the family asked: `DATE_BUCKET(DATE \
               \'2020-01-01\', INTERVAL 1 DAY)`, `TIMESTAMP_BUCKET(...)` and \
               `DATETIME_BUCKET(...)` all dry-run clean, and those three are exactly what \
               GetDatetimeBucketFunctions inserts (builtin_function_internal_2.cc:1071, :1087, \
               :1103) after returning early at :1050-1053 without this feature. `TIME_BUCKET` \
               is not one of them — it answers `Function not found: TIME_BUCKET; Did you mean \
               date_bucket?`, which is the feature\'s name and not a function\'s. \
               options.proto:643 is a bare declaration (2026-08-10)",
    },
    TimestampNanos => "TIMESTAMP_NANOS" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT TIMESTAMP '2020-01-01 00:00:00.1234567'` dry-runs as \
               `Invalid TIMESTAMP literal at [1:8]`, and `DATETIME '2020-01-01 00:00:00.1234567'` \
               / `TIME '00:00:00.1234567'` likewise, while the six-digit forms are clean — so all \
               three literal scales are microseconds and the feature is off (the seven-digit \
               refusal is ParsePrefixToTimeParts' `scale - digits < 0`, date_time_util.cc:318-321). \
               BigQuery documents TIMESTAMP as microsecond precision. options.proto:150-158 is a \
               bare declaration, so the annotations are silent",
    },
    TimestampPicos => "TIMESTAMP_PICOS" {
        in_maximum: true,
        note: "Implied by TIMESTAMP_NANOS being off — options.proto:161 states \"If enabled, \
               FEATURE_TIMESTAMP_NANOS must also be enabled\", and the same seven-digit dry run \
               that settles that row settles this one a fortiori. options.proto:160-162 is a bare \
               declaration, so the annotations are silent",
    },
    TimestampPrecision => "TIMESTAMP_PRECISION" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (t TIMESTAMP(3))` dry-runs as \
               `Timestamp precision type parameter is not supported at [1:40]`, which is this \
               feature's own gate (resolver_expr.cc:7513, raised after \
               SimpleType::ResolveTimestampTypeParameters has already accepted 3) — \
               `TIMESTAMP(4)` answers `TIMESTAMP precision must be 0, 3, 6, 9, or 12 at [1:40]` \
               instead, so the validation runs first and the gate is what shuts. \
               options.proto:1981-1985 is a plain VERSION_1_4 feature, so the annotations are \
               silent",
        analyzer_gate_errors: &["Timestamp precision type parameter is not supported"],
    },
    TokenizedSearch => "TOKENIZED_SEARCH" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(NULL AS TOKENLIST)` dry-runs as `Type not found: \
               TOKENLIST at [1:21]`, which is TYPE_TOKENLIST's type_feature closed \
               (simple_type.cc:219-220, :528-531); BigQuery's search index is built with \
               SEARCH()/CREATE SEARCH INDEX and exposes no TOKENLIST type. options.proto:555 \
               is a bare declaration, so the annotations do not decide it",
    },
    TopLevelTableStatements => "TOP_LEVEL_TABLE_STATEMENTS" {
        in_maximum: true,
        note: "BigQuery-verified: `INSERT INTO <t> TABLE <s>` dry-runs to `TABLE statements are \
               not supported at [1:47]` and `INSERT INTO <t> (a, b) TABLE <s>` to the same \
               sentence at [1:54], both positioned on the TABLE keyword, while the baseline \
               `INSERT INTO <t> VALUES (1, 2)` validates — so the gate is \
               resolver_query.cc:4646-4655 with the feature off and not the surrounding INSERT. \
               Upstream includes it in MAXIMUM: options.proto:933 is a bare declaration",
        analyzer_gate_errors: &["TABLE statements are not supported"],
    },
    TumbleHopTvfs => "TUMBLE_HOP_TVFS" {
        in_maximum: false,
        note: "BigQuery-verified as UNREACHABLE, which is not the same as undocumented, and the \
               distinction is the whole content of this row. BigQuery *documents* TUMBLE with \
               exactly this syntax — `TUMBLE(TABLE table, \"timestamp_column\", window_size)` at \
               docs.cloud.google.com/bigquery/docs/window-aggregations — but scopes it verbatim \
               to `BigQuery continuous queries` and marks it Pre-GA; HOP is not on that page at \
               all. Five shapes against a real `sq_scratch.tumble_probe (ts TIMESTAMP, v \
               INT64)`, including the documented string-literal form and not only the \
               DESCRIPTOR one, all answer `Table-valued function not found`. So the verdict is \
               false because the name does not resolve in an ordinary query, not because \
               BigQuery lacks the concept; it is a product surface a dry run cannot reach and \
               this emulator does not model, and being Pre-GA it can be withdrawn in a way a GA \
               verdict cannot. One row covers both names because they share the feature. \
               **Trap for whoever re-measures**: `TUMBLE(TABLE sq_scratch.no_such_t, …)` answers \
               `Not found: Table …` — the table error fires ahead of the function error, so a \
               not-found-*table* reply is not evidence the function name resolved. Every probe \
               behind this row used a table that exists. The two gate sentences below are \
               upstream's own answer with the feature off, established by A/B at \
               `googlesql-frontend` under `CATALOG_SAMPLE`: with `LANGUAGE_FEATURES_MAXIMUM` \
               (which excludes this feature, options.proto:369-370 marking it `in_development` \
               — also why in_maximum is false) `tumble(TABLE TableWithTimestampColumn, \
               \"ts_col\", INTERVAL 1 DAY)` answers `Table-valued function not found: tumble`, \
               and under `MAXIMUM,+TUMBLE_HOP_TVFS` the same statement resolves to a tree with \
               ts_col, WINDOW_START and WINDOW_END. The builtin is registered only behind the \
               feature (builtin_function_time_series.cc:152,160), so with it off the name is \
               absent from the catalog rather than gated at resolution — which is why the port \
               answering the same sentence is correct behaviour and not a porting gap. The \
               refusal echoes the name as the statement spells it, `tumble` above, so the gate \
               names compare in any letter case (dry runs and googlesql-frontend A/B \
               2026-07-31)",
        analyzer_gate_errors: &[
            "Table-valued function not found: TUMBLE",
            "Table-valued function not found: HOP",
        ],
    },
    Ttl => "TTL" {
        in_maximum: false,
        note: "in_development (options.proto:1417), so excluded from MAXIMUM; \
               ROW DELETION POLICY is a Spanner construct",
        gate_errors: &[
            "ADD ROW DELETION POLICY clause is not supported.",
            "REPLACE ROW DELETION POLICY clause is not supported.",
            "DROP ROW DELETION POLICY clause is not supported.",
            "ROW DELETION POLICY clause is not supported.",
        ],
    },
    TypeModifiersInExplicitConstructorsAndUdf => "TYPE_MODIFIERS_IN_EXPLICIT_CONSTRUCTORS_AND_UDF" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT ARRAY<STRING(10)>[\'ab\']` dry-runs to \
               `Parameterized types are not supported in literal value construction at [1:20]` \
               and `SELECT STRUCT<x STRING(10)>(\'ab\')` to the same sentence at [1:23]. That is \
               resolver.cc:1651 / :1776 printing the context string `literal value \
               construction`, which resolver_expr.cc:9251-9258 and :9631-9638 pass in with \
               `allow_type_parameters` set from this feature — so the message is only reachable \
               with it off. options.proto:173-178 marks it in_development (2026-08-10)",
    },
    TypeofFunction => "TYPEOF_FUNCTION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT TYPEOF(1) = \'INT64\'` dry-runs clean, and the whole \
               registration is wrapped in the feature check at \
               builtin_function_internal_3.cc:3917-3922, so an enabled TYPEOF is the feature and \
               nothing else. options.proto:1369 is a plain VERSION_1_3 feature with neither \
               in_development nor ideally_enabled=false, so the annotations are silent",
        analyzer_gate_errors: &["Function not found: TYPEOF"],
    },
    UdfLambdaArguments => "UDF_LAMBDA_ARGUMENTS" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `CREATE FUNCTION <real dataset>.f(g \
               FUNCTION<INT64->INT64>) AS (1)` dry-runs to `Function-typed arguments in UDFs \
               are not supported at [1:37]`, word for word resolver_stmt.cc:6642-6644 with the \
               feature off. The TEMP spelling answers the same sentence with a trailing `; \
               failed to parse CREATE [TEMP] FUNCTION statement`, the script wrapper adding its \
               own complaint. options.proto:2170-2171 marks it in_development (2026-08-10)",
        analyzer_gate_errors: &["Function-typed arguments in UDFs are not supported"],
    },
    UnenforcedPrimaryKeys => "UNENFORCED_PRIMARY_KEYS" {
        in_maximum: true,
        note: "BigQuery-verified: `CREATE TABLE <real dataset>.t (x INT64, PRIMARY KEY (x) NOT \
               ENFORCED)` dry-runs clean, so the gate at resolver_stmt.cc:2351 ('NOT ENFORCED \
               primary key table constraints are unsupported') is open; BigQuery documents \
               primary keys as GA and writes no other spelling than NOT ENFORCED. \
               options.proto:460 is a bare declaration",
    },
    UnnestAndFlattenArrays => "UNNEST_AND_FLATTEN_ARRAYS" {
        in_maximum: true,
        note: "BigQuery-verified as absent: `SELECT FLATTEN([1,2,3])` dry-runs to `Function not \
               found: FLATTEN at [1:8]`, and builtin_function_array.cc:135 registers that one \
               name behind this feature; the array-path spelling `FLATTEN(t.a.b)` over a \
               subquery answers the same. Ordinary correlated UNNEST is unaffected and is the \
               control — `SELECT * FROM UNNEST([STRUCT([1,2] AS b)]) AS s, UNNEST(s.b) AS e` is \
               accepted outright. options.proto:1229 is a plain VERSION_1_3 feature \
               (2026-08-10). The operator spelling was measured 2026-08-24 and is absent in \
               every position, an UNNEST input included: `t.arr.f` answers `Cannot access \
               field f on a value with type ARRAY<STRUCT<f INT64>>`, positioned at the field. \
               FLATTEN is refused late, after its own arguments, where every other absent name \
               is refused before them and after only a chained call's receiver (`SELECT \
               ([1]).ARRAY_SUM(nosuch)` answers `Function not found: ARRAY_SUM at [1:14]`; \
               measured 2026-11-07): `SELECT \
               FLATTEN()` answers `Number of arguments does not match for function FLATTEN. \
               Supported signature: FLATTEN(ARRAY, [depth => INT64]) at [1:8]`, `SELECT \
               FLATTEN(nosuchcolumn)` answers `Unrecognized name: nosuchcolumn at [1:16]`, `SELECT \
               FLATTEN([[1,2],[3]])` the nested-array refusal at [1:17], and `SELECT \
               FLATTEN([STRUCT([1] AS a)].a)` `Function not found: FLATTEN at [1:8]`, so its \
               arguments resolve first, the first one as an array path. Its refusal is therefore \
               not a gate sentence this port can answer from the name alone",
    },
    Unpivot => "UNPIVOT" {
        in_maximum: true,
        note: "BigQuery-verified 2026-07-30: `SELECT * FROM (SELECT 1 AS a) \
               UNPIVOT(v FOR k IN (a))` dry-runs clean; the grammar is ungated and \
               ResolveUnpivotClause checks FEATURE_UNPIVOT (resolver_query.cc:13028-13037)",
        analyzer_gate_errors: &["UNPIVOT is not supported"],
    },
    UuidType => "UUID_TYPE" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT CAST(NULL AS UUID)` dry-runs as `Type not found: UUID \
               at [1:21]`, which is TYPE_UUID's type_feature closed (simple_type.cc:221-222, \
               :528-531); BigQuery's data-types page lists no UUID type, and GENERATE_UUID() \
               returns STRING. The row is `in_maximum` all the same — options.proto:1864 is a \
               plain VERSION_1_4 feature with no annotation — which is exactly the case the \
               annotations cannot decide",
    },
    VectorSearchTvf => "VECTOR_SEARCH_TVF" {
        in_maximum: true,
        note: "BigQuery-verified by functions/vector-search-signatures.yml (2026-09-16): \
               batch and single-query forms resolve. The service signature includes \
               lexical_search_columns and lexical_search_query_value, uses STRING options, \
               and accepts nonpositive top_k during analysis. These differ from upstream \
               signatures with max_distance or proto options and their top_k constraint. \
               VECTOR_SEARCH registration is feature-gated upstream, so its disabled-feature \
               function-not-found recording is not a BigQuery rejection",
        analyzer_gate_errors: &[
            "Table-valued function not found: vector_search",
            "Table-valued function not found: VECTOR_SEARCH",
        ],
    },
    VectorType => "VECTOR_TYPE" {
        in_maximum: false,
        note: "BigQuery-verified as absent: `SELECT CAST(NULL AS VECTOR)` dry-runs to `Type not \
               found: VECTOR at [1:21]`, so the declarative VECTOR type is not in the catalog \
               at all and resolver_stmt.cc:2272-2277 (`Vector type parameters are not \
               supported`) is unreachable; the parameterised spelling `VECTOR<FLOAT32>` is not \
               even in BigQuery\'s grammar, answering `Syntax error: Expected \")\" or keyword \
               FORMAT but got \"<\" at [1:27]`. options.proto:982 marks it in_development \
               (2026-08-10). Dry runs on 2026-11-04 also reject nested and parameterized \
               VECTOR types and the four builtins registered behind this feature in \
               builtin_function_vector.cc:37-83. The calls fail before argument resolution; \
               functions/vector-type-unavailable.yml pins those refusals and accepted \
               ARRAY<FLOAT64> distance-function controls",
        analyzer_gate_errors: &[
            "Type not found: VECTOR",
            "Function not found: ENCODE_VECTOR",
            "Function not found: DECODE_VECTOR",
            "Function not found: VECTOR_DIMENSION_COUNT",
            "Function not found: VECTOR_ENCODING",
        ],
    },
    VersionAwareDml => "VERSION_AWARE_DML" {
        in_maximum: false,
        note: "BigQuery-verified as accepted-and-discarded, which is not the same as enabled. \
               Accepted: `INSERT INTO <t> AT (5) VALUES (1, 2)`, `DELETE FROM <t> AT (5) WHERE \
               true`, `UPDATE <t> AT (5) SET a = 1 WHERE true` and all three bare `WITH TIMESTAMP` \
               spellings all validate — an INT64 where a timestamp would belong, and a version \
               with no expression at all. Never resolved: `AT (nosuch)` (a name in no scope), \
               `AT ('not a timestamp')`, `AT ((SELECT 1))`, `AT (a)` (a column of the target) and \
               `AT (RAND())` all validate too, and an unresolvable name surviving is decisive — \
               nothing resolved that expression. Still parsed, so it is not skipped lexically: \
               `DELETE FROM <t> AT (1 +) WHERE true` and `AT ()` are syntax errors (`Unexpected \
               \")\"`), i.e. the grammar reads a full expression into the slot. And not honoured \
               at execution either: run for real against a freshly emptied table, `INSERT INTO \
               <t> AT (TIMESTAMP '2020-01-01') VALUES (7, 7)` reports one affected row and \
               `SELECT COUNT(*)` then answers 1, though that timestamp predates the table and is \
               years outside the time-travel window. So acceptance here is evidence there is no \
               gate on a node nothing reads. in_development (options.proto:2184) and it requires \
               FEATURE_ANNOTATION_FRAMEWORK, so it is outside MAXIMUM as well",
    },
    WeekWithWeekday => "WEEK_WITH_WEEKDAY" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT EXTRACT(WEEK(MONDAY) FROM DATE '2020-01-01')` dry-runs \
               clean, which is the gate at resolver_expr.cc:5138-5142 open — with it closed the \
               answer would be `Date part arguments are not supported`, located on the weekday \
               argument (civiltime.test:195-199). BigQuery's date-part documentation lists \
               WEEK(<WEEKDAY>) among the parts EXTRACT and DATE_TRUNC accept. \
               options.proto:1100 is a plain VERSION_1_2 feature with neither in_development nor \
               ideally_enabled=false, so the annotations are silent",
        analyzer_gate_errors: &["Date part arguments are not supported"],
    },
    WithExpression => "WITH_EXPRESSION" {
        in_maximum: true,
        note: "BigQuery-verified: `SELECT WITH(a AS 2, b AS 3 * 4, a + b)` dry-runs clean, so the \
               gate at resolver_expr.cc:12816-12823 ('WITH expressions are not enabled.') is \
               open; `SELECT WITH(a AS 1, SUM(a)) FROM UNNEST([1]) AS x` answers upstream's own \
               `Column 'a' is introduced by WITH. Columns introduced by WITH cannot be used in \
               the arguments to aggregate or analytic functions. at [1:25]`, which is the \
               feature-*on* branch (resolver_expr.cc:12902-12907) and so is the second half of \
               the evidence. options.proto:1403 is a plain VERSION_1_4 feature with neither \
               in_development nor ideally_enabled=false, so the annotations are silent",
        analyzer_gate_errors: &["WITH expressions are not enabled."],
    },
    WithGroupRows => "WITH_GROUP_ROWS" {
        in_maximum: false,
        note: "BigQuery-verified, measured 2026-09-28: `SELECT (WITH f() AS GROUP ROWS SELECT \
               1)` dry-runs as `GROUP ROWS is not supported at [1:14]`, the feature-off refusal \
               at resolver_query.cc:921-926 positioned on the entry, and appending `@@@@` moves \
               the answer to a syntax error at the `@@`, so the parser takes the entry. \
               Also in_development (options.proto:1268-1271), so MAXIMUM excludes it",
        analyzer_gate_errors: &["GROUP ROWS is not supported"],
    },
    WithOnSubquery => "WITH_ON_SUBQUERY" {
        in_maximum: true,
        note: "BigQuery-verified: a dry run of \
               `SELECT * FROM (WITH q AS (SELECT 1 a) SELECT * FROM q)` validates, so the gate is \
               open (options.proto:1017-1018 is a plain VERSION_1_1 feature with no product \
               qualifier)",
        analyzer_gate_errors: &["WITH is not supported on subqueries in this language version"],
    },
    WithRecursive => "WITH_RECURSIVE" {
        in_maximum: true,
        note: "BigQuery-verified: `WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL SELECT a+1 FROM q \
               WHERE a < 3) SELECT * FROM q` dry-runs clean, so the gate at resolver_query.cc:933 \
               ('RECURSIVE is not supported in the WITH clause') is open; recursive CTEs are GA. \
               options.proto:1208 is a plain VERSION_1_3 feature",
        analyzer_gate_errors: &["RECURSIVE is not supported in the WITH clause"],
    },
    WithRecursiveDepthModifier => "WITH_RECURSIVE_DEPTH_MODIFIER" {
        in_maximum: true,
        note: "BigQuery-verified: `WITH RECURSIVE q AS (SELECT 1 AS a UNION ALL SELECT a+1 FROM q \
               WHERE a < 3) WITH DEPTH SELECT * FROM q` dry-runs as `Recursion depth modifier is \
               not supported`, which is ValidateAliasedQueryModifiers' feature-*off* branch \
               (options.proto:1819 is a plain VERSION_1_4 feature, so the annotations are silent). \
               Every with_recursive.test WITH DEPTH case dry-runs verbatim as `Recursion depth \
               modifier is not supported` at the modifier, before name resolution (`... FROM \
               Fibonacci WHERE depth < 3\\n) WITH DEPTH AS depth` answers at [5:3], not \
               `Unrecognized name: depth`)",
        analyzer_gate_errors: &["Recursion depth modifier is not supported"],
    },
}

impl LanguageFeature {
    pub fn info(self) -> &'static FeatureInfo {
        FEATURES
            .get(self as usize)
            .expect("every LanguageFeature has a FEATURES row")
    }

    pub fn upstream_name(self) -> &'static str {
        self.info().name
    }

    pub fn from_upstream_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix("FEATURE_").unwrap_or(name);
        FEATURES.iter().find(|f| f.name == name).map(|f| f.feature)
    }

    pub fn maximum_set() -> impl Iterator<Item = LanguageFeature> {
        FEATURES.iter().filter(|f| f.in_maximum).map(|f| f.feature)
    }

    pub fn all() -> impl Iterator<Item = LanguageFeature> {
        FEATURES.iter().map(|f| f.feature)
    }
}

pub fn enabled_features() -> impl Iterator<Item = LanguageFeature> {
    FEATURES.iter().map(|f| f.feature).filter(|&f| f.enabled())
}

impl LanguageFeature {
    pub const fn enabled(self) -> bool {
        match self {
            Self::AdditionalStringFunctions
            | Self::AggregationThreshold
            | Self::AlterColumnDropGenerated
            | Self::AlterColumnSetDataType
            | Self::AlterViewsAlterColumnSetOptions
            | Self::AlterTableRenameColumn
            | Self::AllowConsecutiveOn
            | Self::AllowDashesInTableName
            | Self::AllowMissingPathExpressionInAlterDdl
            | Self::AllowRegexpExtractOptionals
            | Self::AnalyticFunctions
            | Self::AnnotationFramework
            | Self::BareArrayAccess
            | Self::BigNumericType
            | Self::ByName
            | Self::CaseStmt
            | Self::CbrtFunctions
            | Self::ChainedFunctionCalls
            | Self::CivilTime
            | Self::DateArithmetics
            | Self::CollationSupport
            | Self::ColumnDefaultValue
            | Self::ConcatMixedTypes
            | Self::Corresponding
            | Self::CorrespondingFull
            | Self::CreateFunctionLanguageWithConnection
            | Self::CreateAggregateFunction
            | Self::CreateExternalTableWithConnection
            | Self::CreateExternalTableWithPartitionColumns
            | Self::CreateExternalTableWithTableElementList
            | Self::CreateMaterializedViewAsReplicaOf
            | Self::CreateMaterializedViewClusterBy
            | Self::CreateMaterializedViewPartitionBy
            | Self::CreateModelWithAliasedQueryList
            | Self::CreateTableAsSelectColumnList
            | Self::CreateTableClusterBy
            | Self::CreateTableFieldAnnotations
            | Self::CreateTableFunction
            | Self::CreateTableNotNull
            | Self::CreateTableWithConnection
            | Self::CreateViewWithColumnList
            | Self::CreateTablePartitionBy
            | Self::DateTimeConstructors
            | Self::DecimalAlias
            | Self::DifferentialPrivacy
            | Self::DisableArrayMinAndMax
            | Self::DisableFloat32
            | Self::DisableOuterJoinArray
            | Self::DmlUpdateWithJoin
            | Self::EnableAlterArrayOptions
            | Self::EnableEditDistanceBytes
            | Self::ExtendedDateTimeSignatures
            | Self::ForIn
            | Self::ForSystemTimeAsOf
            | Self::FormatInCast
            | Self::ForeignKeys
            | Self::Geography
            | Self::GroupByAll
            | Self::GroupByArray
            | Self::GroupByRollup
            | Self::GroupByStruct
            | Self::GroupingBuiltin
            | Self::GroupingSets
            | Self::HavingInAggregate
            | Self::IntervalType
            | Self::IsDistinct
            | Self::JsonArrayFunctions
            | Self::JsonType
            | Self::JsonValueExtractionFunctions
            | Self::LikeAnySomeAll
            | Self::LikeAnySomeAllArray
            | Self::LimitInAggregate
            | Self::LiteralConcatenation
            | Self::LoadDataPartitions
            | Self::LoadDataTempTable
            | Self::MatchRecognize
            | Self::MultilevelAggregation
            | Self::NamedArguments
            | Self::NonSqlProcedure
            | Self::NullHandlingModifierInAggregate
            | Self::NullHandlingModifierInAnalytic
            | Self::NullsFirstLastInOrderBy
            | Self::NumericType
            | Self::OmitInsertColumnList
            | Self::OrderByInAggregate
            | Self::ParameterizedTypes
            | Self::ParametersInGranteeList
            | Self::PipeNamedWindows
            | Self::PipeWith
            | Self::Pipes
            | Self::Pivot
            | Self::Qualify
            | Self::RangeType
            | Self::Remote
            | Self::RemoteModel
            | Self::Repeat
            | Self::SafeFunctionCall
            | Self::ScriptLabel
            | Self::SelectStarExceptReplace
            | Self::SqlGraph
            | Self::SqlGraphAdvancedQuery
            | Self::SqlGraphBoundedPathQuantification
            | Self::SqlGraphCall
            | Self::SqlGraphDefaultLabelAndPropertyDefinitionOptions
            | Self::SqlGraphExposeGraphElement
            | Self::SqlGraphMeasureDdl
            | Self::SqlGraphPathType
            | Self::SqlGraphReturnExtensions
            | Self::StratifiedReservoirTablesample
            | Self::StructPositionalAccessor
            | Self::TableValuedFunctions
            | Self::Tablesample
            | Self::TemplateFunctions
            | Self::TypeofFunction
            | Self::UnenforcedPrimaryKeys
            | Self::Unpivot
            | Self::VectorSearchTvf
            | Self::WeekWithWeekday
            | Self::WithOnSubquery
            | Self::WithExpression
            | Self::AggregateFiltering
            | Self::CreateIndexPartitionBy
            | Self::CreateSnapshotTable
            | Self::CreateTableClone
            | Self::CreateTableCopy
            | Self::CreateTableLike
            | Self::EnableMeasures
            | Self::Encryption
            | Self::ExternalSchemaDdl
            | Self::GeneratedByDefault
            | Self::GeneratedColumns
            | Self::JsonConstructorFunctions
            | Self::JsonFlattenFunction
            | Self::JsonKeysFunction
            | Self::JsonMutatorFunctions
            | Self::RelaxedWithRecursive
            | Self::RoundWithRoundingMode
            | Self::SqlGraphCheapestPath
            | Self::SqlGraphPathMode
            | Self::TimeBucketFunctions
            | Self::WithRecursive => true,
            Self::AlterColumnSetGeneratedAsIdentity
            | Self::AlterMaterializedViewAlterColumnSetOptions
            | Self::AllowLegacyRowAccessPolicySyntax
            | Self::AllowSlashPaths
            | Self::Anonymization
            | Self::ArrayElementsWithSet
            | Self::ArrayEquality
            | Self::ArrayOrdering
            | Self::BracedProtoConstructors
            | Self::CastDifferentArrayTypes
            | Self::CheckConstraint
            | Self::ColumnListSpec
            | Self::CreateLiveTable
            | Self::CreateLocalityGroup
            | Self::CreateTempGenericDdl
            | Self::DifferentialPrivacyPerAggregationBudget
            | Self::DisableAiIf
            | Self::DifferentialPrivacyReportFunctions
            | Self::DmlReturning
            | Self::EnforceConditionalEvaluation
            | Self::EnforceMicrosModeInIntervalType
            | Self::ForUpdate
            | Self::GeneralQuantifiedComparisons
            | Self::InsertOnConflictClause
            | Self::JsonArrayValueExtractionFunctions
            | Self::JsonMoreValueExtractionFunctions
            | Self::JsonSubfieldsWithSet
            | Self::JsonTypeComparison
            | Self::LateralJoin
            | Self::LikeAnySomeAllSubquery
            | Self::LimitAll
            | Self::LimitOffsetExpressions
            | Self::ModelArg
            | Self::MultiGroupingSets
            | Self::MultiwayUnnest
            | Self::NestedUpdateDeleteWithOffset
            | Self::OptionsFromStruct
            | Self::OrderedPrimaryKeys
            | Self::ParseTimestampWithPrecisionAndTimezone
            | Self::PipeAggregateWithDifferentialPrivacy
            | Self::PipeAssert
            | Self::PipeCreateTable
            | Self::PipeDescribe
            | Self::PipeExportData
            | Self::PipeFinish
            | Self::PipeFork
            | Self::PipeIf
            | Self::PipeInsert
            | Self::PipeLog
            | Self::PipeRecursiveUnion
            | Self::PipeStaticDescribe
            | Self::PipeTee
            | Self::ReplaceFields
            | Self::RowType
            | Self::RunStatement
            | Self::SequenceArg
            | Self::SpannerLegacyDdl
            | Self::SqlGraphMeasureAllowColumns
            | Self::SqlGraphSetOperationPropagationMode
            | Self::SqlGraphTerminalInsert
            | Self::SqlGraphUnboundedPathQuantification
            | Self::StatementWithPipeOperators
            | Self::StructBracedConstructors
            | Self::TablesampleFromTableValuedFunctions
            | Self::TagDataPolicyDdl
            | Self::TimestampNanos
            | Self::TimestampPicos
            | Self::TimestampPrecision
            | Self::TokenizedSearch
            | Self::TopLevelTableStatements
            | Self::TumbleHopTvfs
            | Self::Ttl
            | Self::UuidType
            | Self::VersionAwareDml
            | Self::WithGroupRows
            | Self::AlignOperator
            | Self::ArrayAggregationFunctions
            | Self::ArrayFindFunctions
            | Self::ArrayOfArray
            | Self::ArrayZip
            | Self::CollationInExplicitCast
            | Self::CorrelatedWithOnSubquery
            | Self::DeclarativeTypeFramework
            | Self::DifferentialPrivacyMaxRowsContributed
            | Self::DifferentialPrivacyPublicGroups
            | Self::FilterFields
            | Self::FunctionArgumentsWithDefaults
            | Self::IdentityColumns
            | Self::ImplicitCoercionStringLiteralToBytes
            | Self::InlineLambdaArgument
            | Self::JsonContainsFunction
            | Self::JsonTypeComparisonCoercion
            | Self::KllQuantilesExtractRelativeRank
            | Self::LateralColumnReferences
            | Self::MapType
            | Self::OrderByCollate
            | Self::PipeCallInputTable
            | Self::SqlGraphPathSearchPrefixPathCount
            | Self::TypeModifiersInExplicitConstructorsAndUdf
            | Self::UdfLambdaArguments
            | Self::UnnestAndFlattenArrays
            | Self::VectorType
            | Self::ExperimentalModules
            | Self::WithRecursiveDepthModifier => false,
        }
    }
}

pub fn upstream_feature_spec() -> String {
    let mut spec = String::from("NONE");
    for f in enabled_features() {
        spec.push_str(",+");
        spec.push_str(f.upstream_name());
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::{FEATURES, FeatureInfo};

    fn squashed(text: &str) -> String {
        text.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    }

    fn cites_the_live_service(note: &str) -> bool {
        note.contains("BigQuery-verified") || note.contains("dry-run") || note.contains("dry run")
    }

    fn cites_an_upstream_line(note: &str) -> bool {
        const SUFFIXES: [&str; 5] = [".cc:", ".h:", ".proto:", ".tm:", ".test:"];
        SUFFIXES.iter().any(|suffix| {
            note.match_indices(suffix).any(|(at, _)| {
                note[at + suffix.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
            })
        })
    }

    fn unevidenced(info: &FeatureInfo) -> Option<&'static str> {
        if info.note.trim().is_empty() {
            return Some("empty");
        }
        if squashed(info.note) == squashed(info.name) {
            return Some("only the feature's own name");
        }
        if !cites_the_live_service(info.note) && !cites_an_upstream_line(info.note) {
            return Some("cites neither a dry run nor an upstream file:line");
        }
        None
    }

    #[test]
    fn a_name_hole_in_a_gate_sentence_stands_for_one_name_and_nothing_wider() {
        let info = super::LanguageFeature::GroupByStruct.info();
        let pivot = |name: &str, ty: &str| {
            format!(
                "Column {name} of type {ty} cannot be used as an implicit grouping column of a \
                 PIVOT clause"
            )
        };
        for (sentence, gate) in [
            (pivot("x", "STRUCT"), true),
            (pivot("1", "STRUCT"), true),
            (pivot("x", "JSON"), false),
            (pivot("", "STRUCT"), false),
            (pivot("a b", "STRUCT"), false),
            (format!("{} [at 7:1]", pivot("x", "STRUCT")), false),
            (
                "Grouping by expressions of type STRUCT is not allowed".to_string(),
                true,
            ),
            (
                "Grouping by expressions of type STRUCT is not allowed.".to_string(),
                false,
            ),
        ] {
            assert_eq!(
                info.is_analyzer_gate_error(&sentence),
                gate,
                "`{sentence}` against GROUP_BY_STRUCT's gate sentences: `{{name}}` matches one \
                 column name or ordinal, and every other sentence matches only itself",
            );
        }
    }

    #[test]
    fn every_feature_row_carries_evidence_for_its_verdict() {
        let flagged: Vec<String> = FEATURES
            .iter()
            .filter_map(|info| unevidenced(info).map(|why| format!("  {}: {why}", info.name)))
            .collect();
        assert!(
            flagged.is_empty(),
            "{} of {} feature rows lack supporting evidence. Each note must cite a live \
             BigQuery dry run (`BigQuery-verified: <sql> dry-runs ...`) or an upstream file \
             and line. Live BigQuery evidence takes precedence.\n{}",
            flagged.len(),
            FEATURES.len(),
            flagged.join("\n"),
        );
    }
}
