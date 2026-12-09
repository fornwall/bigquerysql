use crate::analyzer::corpus::{Case, Expected, ProductMode, split_position};
use crate::analyzer::outcome::{Evaluation, Reason};
use crate::feature::LanguageFeature;
use crate::harness::word::uses_word;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefusalPosition {
    Positioned,
    Unpositioned,
    At(&'static str),
}

impl RefusalPosition {
    fn admits(self, position: Option<&str>) -> bool {
        match self {
            RefusalPosition::Positioned => position.is_some(),
            RefusalPosition::Unpositioned => position.is_none(),
            RefusalPosition::At(at) => position == Some(at),
        }
    }
}

const INTERNAL_ONLY_TYPE_NAMES: [&str; 5] = ["int32", "uint32", "uint64", "float", "double"];

const TYPE_SPELLINGS_INTERNAL_DIFFERS_ON: [(&str, &str); 2] =
    [("FLOAT64", "DOUBLE"), ("FLOAT32", "FLOAT")];

const KINDS_EXTERNAL_HAS_NO_SIGNATURES_OVER: [&str; 4] = ["INT32", "UINT32", "UINT64", "FLOAT32"];

pub fn product_mode_bigquery_lacks(case: &Case, evaluation: &Evaluation) -> Option<String> {
    if case.config.product_mode != ProductMode::Internal {
        return None;
    }
    if let Some(rest) = evaluation.actual.strip_prefix("ERROR: Type not found: ") {
        let name = rest.split_once(" [at ").map_or(rest, |(name, _)| name);
        if INTERNAL_ONLY_TYPE_NAMES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
        {
            return Some(format!(
                "`{name}` is a type name PRODUCT_INTERNAL spells and PRODUCT_EXTERNAL does not \
                 (simple_type.cc:111-120); real BigQuery answers `Type not found: {name}` too",
            ));
        }
    }
    if let Some(literal) = an_integer_literal_only_internal_reads(case, evaluation) {
        return Some(format!(
            "`{literal}` is above INT64_MAX, so PRODUCT_INTERNAL reads it as UINT64 while \
             PRODUCT_EXTERNAL, which has no UINT64, refuses it at the literal; real_bigquery on \
             2026-11-07: `SELECT 18446744073709551615` answers `Invalid integer literal: \
             18446744073709551615 at [1:8]`, `SELECT x = 10000000000000000000 FROM (SELECT \
             NUMERIC '1' AS x)` answers `Invalid integer literal: 10000000000000000000 at [1:12]` \
             and `SELECT 0x8000000000000000` answers `Invalid hex integer literal: \
             0x8000000000000000 at [1:8]`",
        ));
    }
    if let Some(kind) = a_kind_external_has_no_signatures_over(&evaluation.actual) {
        return Some(format!(
            "`{kind}` is a kind PRODUCT_EXTERNAL removes every signature over at registration \
             (FunctionSignatureIsDisabled, builtin_function_internal_1.cc:1621-1632), so the \
             call this mode resolves has no overload to match under BigQuery",
        ));
    }
    if matches!(case.expected, Some(Expected::Error { .. })) {
        let internalized = TYPE_SPELLINGS_INTERNAL_DIFFERS_ON
            .iter()
            .fold(evaluation.actual.clone(), |text, (external, internal)| {
                text.replace(external, internal)
            });
        if internalized != evaluation.actual && internalized == evaluation.expected {
            return Some(
                "the two answers differ only in how a type is spelled — PRODUCT_INTERNAL's \
                 DOUBLE / FLOAT against PRODUCT_EXTERNAL's FLOAT64 / FLOAT32 (type.cc:450-456)"
                    .to_string(),
            );
        }
    }
    None
}

/// Our refusal of a decimal or hex literal in (INT64_MAX, UINT64_MAX], when the recording does
/// not refuse the statement earlier: an earlier recorded refusal is one the port passed over.
/// Both products fold a unary minus into the literal it negates, so a refusal of a negated
/// literal is a port regression whatever the recording.
fn an_integer_literal_only_internal_reads(case: &Case, evaluation: &Evaluation) -> Option<String> {
    let (ours, position) = split_position(evaluation.actual.trim_end());
    let position = position?;
    let literal = ours
        .strip_prefix("ERROR: Invalid integer literal: ")
        .or_else(|| ours.strip_prefix("ERROR: Invalid hex integer literal: "))?;
    let value = match literal
        .strip_prefix("0x")
        .or_else(|| literal.strip_prefix("0X"))
    {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => literal.parse::<u64>().ok(),
    };
    let above_int64 = value.is_some_and(|value| value > i64::MAX.unsigned_abs());
    (above_int64
        && recording_refuses_no_earlier_than(evaluation, Some(position))
        && !a_unary_minus_may_negate_the_literal_at(case, position))
    .then(|| literal.to_string())
}

fn a_unary_minus_may_negate_the_literal_at(case: &Case, position: &str) -> bool {
    use bigquerysql::ast::{Expr, UnaryOp, visit::Node};

    let Ok(statement) = bigquerysql::parse(&case.sql) else {
        return true;
    };
    Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_expr)
        .any(|expr| {
            let Expr::Unary {
                op: UnaryOp::Minus,
                operand,
                ..
            } = expr
            else {
                return false;
            };
            let Expr::IntLiteral { span, .. } = &**operand else {
                return false;
            };
            case.is_at(span.start, position)
        })
}

fn a_kind_external_has_no_signatures_over(actual: &str) -> Option<&'static str> {
    let types = argument_types_line(actual)?;
    KINDS_EXTERNAL_HAS_NO_SIGNATURES_OVER
        .into_iter()
        .find(|kind| types.split(", ").any(|written| written == *kind))
}

fn argument_types_line(actual: &str) -> Option<&str> {
    if !actual.starts_with("ERROR: No matching signature for ") {
        return None;
    }
    let rest = actual
        .split_once("\n  Argument types: ")
        .or_else(|| actual.split_once(" for argument types: "))?
        .1;
    Some(rest.split_once('\n').map_or(rest, |(line, _)| line))
}

pub fn reserved_keyword_bigquery_lacks(case: &Case) -> Option<String> {
    let keyword = RESERVED_BY_THE_DRIVER_ONLY
        .iter()
        .find(|word| uses_word(&case.sql, word))?;
    Some(format!(
        "input uses {}, which `EnableAllReservableKeywords()` reserves for the whole corpus \
         (run_analyzer_test.cc:658) and BigQuery does not reserve at all; nothing was \
         substituted for the recording, so this case is judged against nothing",
        keyword.to_uppercase(),
    ))
}

/// The sentence this port answered with, `ERROR: ` stripped, and whether it
/// carried a position. Which of the two a rule requires is the rule's whole
/// claim about BigQuery, so it is stated rather than left to a bare `?`.
fn our_refusal_with_position(evaluation: &Evaluation) -> Option<(&str, Option<&str>)> {
    let (sentence, position) = split_position(evaluation.actual.trim_end());
    Some((sentence.strip_prefix("ERROR: ")?, position))
}

fn our_refusal(evaluation: &Evaluation, want: RefusalPosition) -> Option<&str> {
    let (ours, position) = our_refusal_with_position(evaluation)?;
    want.admits(position).then_some(ours)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recorded {
    QueryStmt,
    CreatePropertyGraphStmtOrErrorNoEarlier,
    GraphWideDynamicLabelError,
    QueryStmtOrErrorLike(&'static [&'static [&'static str]]),
    ErrorLike(&'static [&'static [&'static str]]),
    Tree,
    TreeOrError,
    /// Any recording but a tree whose set operation reads the data a privacy aggregation
    /// protects, which BigQuery refuses for that first.
    NoSetOperationOnPrivateData,
}

const PRIVATE_DATA_AGGREGATIONS: &[&str] = &[
    "DifferentialPrivacyAggregateScan",
    "AnonymizedAggregateScan",
    "AggregationThresholdAggregateScan",
];

impl Recorded {
    fn admits(self, recorded: &str, our_position: Option<&str>) -> bool {
        match self {
            Recorded::QueryStmt => recorded.starts_with("QueryStmt\n"),
            Recorded::CreatePropertyGraphStmtOrErrorNoEarlier => {
                recorded.starts_with("CreatePropertyGraphStmt\n")
                    || recorded_error_no_earlier_than(recorded, our_position)
            }
            Recorded::GraphWideDynamicLabelError => {
                let (sentence, _) = split_position(recorded.trim_end());
                sentence.strip_prefix("ERROR: ").is_some_and(|sentence| {
                    GRAPH_WIDE_DYNAMIC_LABEL_ERRORS
                        .iter()
                        .any(|opening| sentence.starts_with(opening))
                })
            }
            Recorded::QueryStmtOrErrorLike(patterns) => {
                recorded.starts_with("QueryStmt\n")
                    || Recorded::ErrorLike(patterns).admits(recorded, our_position)
            }
            Recorded::ErrorLike(patterns) => {
                let (sentence, _) = split_position(recorded.trim_end());
                sentence.strip_prefix("ERROR: ").is_some_and(|sentence| {
                    patterns
                        .iter()
                        .any(|parts| matches_pattern(parts, sentence))
                })
            }
            Recorded::Tree => !recorded.starts_with("ERROR: "),
            Recorded::TreeOrError => true,
            Recorded::NoSetOperationOnPrivateData => !sets_operate_on_private_data(recorded),
        }
    }
}

fn recorded_error_no_earlier_than(recorded: &str, our_position: Option<&str>) -> bool {
    let (sentence, recorded_at) = split_position(recorded.trim_end());
    sentence.starts_with("ERROR: ")
        && matches!(
            (line_and_column(recorded_at), line_and_column(our_position)),
            (Some(theirs), Some(ours)) if theirs >= ours
        )
}

/// Whether a recorded tree has a SetOperationScan beneath a privacy aggregation: a line's
/// depth is where its `+-` starts, and an aggregation's subtree ends at the next line no deeper.
fn sets_operate_on_private_data(recorded: &str) -> bool {
    let mut aggregation = None;
    for line in recorded.lines() {
        let Some(depth) = line.find("+-") else {
            continue;
        };
        let node = &line[depth + 2..];
        match aggregation {
            Some(outer) if depth > outer => {
                if node.starts_with("SetOperationScan") {
                    return true;
                }
            }
            _ => {
                aggregation = PRIVATE_DATA_AGGREGATIONS
                    .iter()
                    .any(|scan| node.starts_with(scan))
                    .then_some(depth);
            }
        }
    }
    false
}

/// A refusal BigQuery is measured to raise where upstream records something else.
/// Each pattern is our sentence after `ERROR: `, split at holes that match any text:
/// one part is the whole sentence, `[opening, ""]` an opening, `["", ending]` an ending.
struct MeasuredRefusal {
    patterns: &'static [&'static [&'static str]],
    position: RefusalPosition,
    recorded: Recorded,
    evidence: &'static str,
}

const MEASURED_REFUSALS: &[MeasuredRefusal] = &[
    MeasuredRefusal {
        patterns: &[&["CREATE APPROX VIEW is not supported"]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised before name resolution, so no configuration of upstream reaches the \
                   tree the recording holds",
    },
    MeasuredRefusal {
        patterns: &[
            &["CREATE TEMP EXTERNAL TABLE is not supported"],
            &["CREATE TEMP PROCEDURE is not supported"],
        ],
        position: RefusalPosition::Positioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised before name resolution, so no configuration of upstream reaches the \
                   tree the recording holds",
    },
    MeasuredRefusal {
        patterns: &[
            &["Unsupported target type INDEX in DROP statement"],
            &["Unsupported target type CONSTANT in DROP statement"],
            &["Unsupported target type DATABASE in DROP statement"],
            &["Unsupported target type SEQUENCE in DROP statement"],
            &["Unsupported target type APPROX VIEW in DROP statement"],
            &["Unsupported target type LIVE TABLE in DROP statement"],
            &["Unsupported target type PROPERTY GRAPH TYPE in DROP statement"],
        ],
        position: RefusalPosition::Positioned,
        recorded: Recorded::TreeOrError,
        evidence: "measured as dry runs against bigquerytest-503519 on 2026-09-17, where \
                   upstream carries the target type and resolves the DropStmt the recording \
                   holds",
    },
    MeasuredRefusal {
        patterns: &[&[
            "ANY TYPE parameter can only be used with procedure having \
             OPTIONS(strict_mode=false): ",
            "",
        ]],
        position: RefusalPosition::Positioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised for every non-scalar procedure parameter unless the statement writes \
                   OPTIONS(strict_mode=false), a rule upstream has at no configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["ANY TYPE arguments are not supported for aggregate functions"],
            &["User defined aggregate function does not support template argument"],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised for every templated argument on an aggregate declaration, \
                   a rule upstream has at no configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["Unsupported having modifier in the aggregate function count."],
            &["Unsupported having modifier in the aggregate function $count_star."],
            &["Unsupported having modifier in the aggregate function array_agg."],
            &["Unsupported having modifier in the aggregate function max."],
            &["Unsupported having modifier in the aggregate function string_agg."],
            &["WHERE clause not supported in ARRAY_AGG without IGNORE NULLS behavior"],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "measured by dry runs and execution against bigquerytest-503519 on \
                   2026-10-24, with successful ANY_VALUE HAVING and ARRAY_AGG IGNORE NULLS \
                   WHERE controls; upstream resolves more modifier combinations than the \
                   service accepts",
    },
    MeasuredRefusal {
        patterns: &[
            &["Unsupported sampling method RESERVOIR for TABLESAMPLE."],
            &["Unsupported sampling method BERNOULLI for TABLESAMPLE."],
            &["Unsupported sampling method RANDOM1 for TABLESAMPLE."],
            &["Unsupported sampling method SOME_RANDOM for TABLESAMPLE."],
            &["Units for SYSTEM sampling must be PERCENT."],
            &["REPEATABLE clause is unsupported."],
            &["WITH WEIGHT is unsupported with TABLESAMPLE."],
            &["TABLESAMPLE SYSTEM can only be applied directly to base tables."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "verified by dry runs and execution against bigquerytest-503519 on \
                   2026-10-24, with a successful base-table SYSTEM PERCENT control; upstream \
                   resolves these sampling methods and clause combinations before the service \
                   refuses them",
    },
    MeasuredRefusal {
        patterns: &[
            &[
                "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS \
                 SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            ],
            &["Only UNION ALL is supported for WITH RECURSIVE."],
            &["WITH is not allowed inside WITH RECURSIVE."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "verified by dry runs and execution against bigquerytest-503519 on \
                   2026-10-24, with successful top-level recursion and main-query WITH \
                   controls; upstream resolves these nested WITH and recursive UNION DISTINCT \
                   shapes before the service refuses them",
    },
    MeasuredRefusal {
        patterns: &[
            &["Collation 'binary' in collate function is not supported."],
            &["Collation 'en-us' in collate function is not supported."],
            &["Collation 'und:binary' in collate function is not supported."],
            &["Collation 'binary' is unsupported."],
            &["Collation 'und:cs' is unsupported."],
            &["Collation 'unicode:ci' is unsupported."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "verified by dry runs and execution against bigquerytest-503519 and \
                   smallquery-billing on 2026-10-24, with successful und:ci and empty-name \
                   controls; upstream resolves these collation names before the service \
                   refuses them",
    },
    MeasuredRefusal {
        patterns: &[&["Parameterized types are not allowed in CAST expressions."]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "verified by dry runs and execution against bigquerytest-503519 on \
                   2026-10-24; upstream resolves these typed-operand CAST and SAFE_CAST forms, \
                   while untyped NULL and empty-array controls remain accepted by the service \
                   and our analyzer",
    },
    MeasuredRefusal {
        patterns: &[&[
            "Struct constructors are not supported within group by keys of type STRUCT.",
        ]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "verified by dry runs and execution against bigquerytest-503519 on \
                   2026-10-24; upstream resolves constructors in ordinary, ROLLUP, and \
                   multi-level grouping keys, while struct-column and scalar-column controls \
                   remain accepted by the service and our analyzer",
    },
    MeasuredRefusal {
        patterns: &[
            &["Language \"", "\" is unsupported"],
            &[
                "CREATE AGGREGATE FUNCTION with language ",
                " is not supported",
            ],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery runs SQL and js routines only, a rule upstream has at no \
                   configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["Only 'js' or 'python' is supported as the 'language' for CREATE [TEMP] FUNCTION."],
            &["CREATE TEMP FUNCTION with language \"python\" is not supported"],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised for a temporary function in any language but js, a rule upstream has \
                   at no configuration",
    },
    MeasuredRefusal {
        patterns: &[&["Illegal field name: field ", " has no name"]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised for an unnamed field of every stored schema, a rule upstream has at \
                   no configuration",
    },
    MeasuredRefusal {
        patterns: &[&["Field ", " has maximum length ", ""]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "raised for a column DEFAULT longer than its declared length, a rule \
                   upstream has at no configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &[
                "Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: ",
                "",
            ],
            &["Differential Privacy Epsilon option must be a FLOAT64 literal."],
            &["Differential Privacy Epsilon option must be non-null and > 0."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "raised for this option over a view carrying a privacy policy, BigQuery's \
                   one way to give a table the privacy unit the sample catalog's \
                   anonymization tables carry; upstream has the rule at no configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["Epsilon must be finite and positive, but is ", ""],
            &[
                "Delta must be finite, positive, and no greater than 1 but is ",
                "",
            ],
            &["Anonymization option kappa must be an integer between 1 and 82000"],
            &["Differential privacy option EPSILON must be set and non-NULL."],
            &["Differential privacy option DELTA must be set and non-NULL."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "raised for a differential privacy clause's epsilon, delta or \
                   max_groups_contributed, or for an epsilon or delta left unset over data \
                   without a privacy policy, before the service builds the clause; upstream \
                   records the tree its resolver builds ahead of that check",
    },
    MeasuredRefusal {
        patterns: &[&["", " with PUBLIC or PRIVATE modifiers is not supported"]],
        position: RefusalPosition::Positioned,
        recorded: Recorded::TreeOrError,
        evidence: "upstream's CONTEXT_DEFAULT branch, which the recording escaped by being \
                   taken under CONTEXT_MODULE, a statement context BigQuery does not have",
    },
    MeasuredRefusal {
        patterns: &[&[
            "Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, \
             AGGREGATION_THRESHOLD but got: ",
            "",
        ]],
        position: RefusalPosition::Positioned,
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery has two SELECT WITH modes and names both in the sentence, so no \
                   configuration of upstream reaches the tree the recording holds",
    },
    MeasuredRefusal {
        patterns: &[
            &["ALTER TABLE with constraint changes does not support IF EXISTS clause"],
            &["ALTER TABLE with schema changes does not support IF EXISTS clause"],
        ],
        position: RefusalPosition::At("1:1"),
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery's ALTER TABLE IF EXISTS refusal at the statement, which upstream \
                   has no rule for at any configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["ALTER TABLE supports only one SET OPTIONS action"],
            &["ALTER VIEW supports only one SET OPTIONS action"],
            &["ALTER MATERIALIZED_VIEW supports only one SET OPTIONS action"],
            &["ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action"],
            &["ALTER EXTERNAL SCHEMA supports only one SET OPTIONS action"],
            &["ALTER MODEL supports only one SET OPTIONS action"],
            &[
                "ALTER CONNECTION supports only one SET OPTIONS() clause, which can contain \
                 multiple option assignments",
            ],
            &["ALTER ", " does not support mixing ", " actions"],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery's post-resolver refusal of a second SET OPTIONS action on one \
                   object or of an action list mixing two action classes, which upstream \
                   resolves at every configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["object_type is required, but missing"],
            &["Invalid object type for ", ""],
        ],
        position: RefusalPosition::Positioned,
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery requires one of its five object types on GRANT and REVOKE, where \
                   upstream resolves the statement or refuses it for something else",
    },
    MeasuredRefusal {
        patterns: &[
            &["EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported."],
            &["INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::NoSetOperationOnPrivateData,
        evidence: "upstream resolves the operation. A set operation reading a privacy-policy \
                   view is refused first, ALL or DISTINCT, with or without SELECT WITH \
                   DIFFERENTIAL_PRIVACY: `Set operations with private data are not supported.`; \
                   one combining two SELECT WITH DIFFERENTIAL_PRIVACY results keeps this refusal \
                   (bigquerytest-503519, dry runs, 2026-11-08)",
    },
    MeasuredRefusal {
        patterns: &[
            &[
                "Measure type rewriter expects argument to AGG function to be a direct column \
                 reference or a struct field access resolving to measure, or a row field access \
                 resolving to measure",
            ],
            &[
                "Measure type rewriter does not support aggregating measures in a \
                 MATCH_RECOGNIZE scan",
            ],
            &["Measure type rewriter does not support WITH expressions emitting a measure type"],
            &[
                "Measure type rewriter does not support WITH scans emitting duplicate measure \
                 columns",
            ],
            &["Measure type rewriter does not support scalar subqueries that emit measure columns"],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::Tree,
        evidence: "BigQuery dry runs over GRAPH_EXPAND('sq_run_measures_20261107.mg') on \
                   bigquerytest-503519, 2026-11-07, refuse each shape with this sentence once \
                   the statement calls AGG; upstream records the tree from before its measure \
                   type rewriter, which raises the same refusal as a rewrite error",
    },
    MeasuredRefusal {
        patterns: &[&["SIMPLE path mode not supported"]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "measured 2026-08-14 and pinned in graph/match.yml, where GoogleSQL resolves \
                   the mode like the other three",
    },
    MeasuredRefusal {
        patterns: &[
            &["Unsupported INSERT statement mode."],
            &["Unsupported INSERT statement."],
            &["Unsupported DELETE statement."],
            &["Unsupported UPDATE statement."],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery's post-resolver DML refusal, which upstream has no rule for at any \
                   configuration",
    },
    MeasuredRefusal {
        patterns: &[&["TRUNCATE TABLE with WHERE clause is not supported."]],
        position: RefusalPosition::At("1:1"),
        recorded: Recorded::TreeOrError,
        evidence: "raised at the statement, where upstream resolves a TRUNCATE TABLE WHERE \
                   clause at every configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["Enforcement of primary keys is not supported"],
            &["Enforcement of foreign keys is not supported yet"],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "upstream has no rule for key enforcement at any configuration",
    },
    MeasuredRefusal {
        patterns: &[
            &["Invalid cast from GEOGRAPHY to JSON"],
            &["Invalid cast from ARRAY<GEOGRAPHY> to JSON"],
            &["Invalid cast from STRUCT<geo GEOGRAPHY> to JSON"],
        ],
        position: RefusalPosition::At("1:13"),
        recorded: Recorded::QueryStmt,
        evidence: "BigQuery dry runs of the three CAST expressions measured 2026-10-24 refuse \
                   GEOGRAPHY, ARRAY<GEOGRAPHY>, and STRUCT<geo GEOGRAPHY> as JSON with this \
                   exact diagnostic and position; pinned in \
                   functions/json/cast-geography-to-json.yml",
    },
    MeasuredRefusal {
        patterns: &[
            &["Entries in the CLUSTER BY clause must be column names"],
            &["In the CLUSTER BY list, ", ""],
            &["Use of INTERVAL type as a CLUSTER BY column is not supported"],
            &[
                "CLUSTER BY columns may only have simple types, but column ",
                "",
            ],
            &[
                "Field can only appear once in clustering fields. Invalid field: ",
                "",
            ],
            &[
                "Same column cannot be used multiple times as clustering column: ",
                "",
            ],
            &["PARTITION BY expression must be ", ""],
            &[
                "Only a single PARTITION BY expression is supported but found ",
                "",
            ],
        ],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::TreeOrError,
        evidence: "BigQuery's post-resolver CLUSTER BY and PARTITION BY validation, which \
                   upstream has no rule for at any configuration",
    },
    MeasuredRefusal {
        patterns: GRAPH_DDL_REFUSALS,
        position: RefusalPosition::Positioned,
        recorded: Recorded::CreatePropertyGraphStmtOrErrorNoEarlier,
        evidence: "measured 2026-11-07 as dry runs against bigquerytest-503519 over \
                   sq_run_graph_20261107, a copy of the sample catalog's graph tables with their \
                   primary keys: each of the 42 corpus statements we refuse this way, written on \
                   one line, drew the same sentence at the same token, among them `CREATE \
                   PROPERTY GRAPH pgq4 NODE TABLES (Person EDGE AS owns JOIN KEY (id) REFERENCES \
                   Account (id), Account KEY (id))` answering `Inlined edge definition is not \
                   supported at [1:48]`, where upstream resolves the element table or refuses its \
                   contents at or after that token. BigQuery raises these after a missing table \
                   and after any earlier element table's own errors, as we now do, so a recorded \
                   error ahead of ours is no evidence and the rule declines it",
    },
    MeasuredRefusal {
        patterns: &[&["Dynamic label is not supported"]],
        position: RefusalPosition::Positioned,
        recorded: Recorded::GraphWideDynamicLabelError,
        evidence: "measured 2026-11-07 as dry runs against bigquerytest-503519 over \
                   sq_run_graph_20261107: the create_property_graph.test statements upstream \
                   refuses with a graph-wide dynamic-label rule at the statement or at its NODE \
                   or EDGE TABLES list, ahead of every DYNAMIC LABEL, drew `Dynamic label is not \
                   supported` at the DYNAMIC LABEL we refuse, among them `create property graph \
                   aml_multiple_nodes_with_dynamic node tables( DynamicGraphNode DYNAMIC LABEL \
                   (nodeLabelCol), Person )`, recorded as `Cannot define more than one node table \
                   when using dynamic labels [at 2:14]`, answering `Dynamic label is not \
                   supported at [1:100]`; BigQuery refuses the clause before any rule over the \
                   whole graph",
    },
    MeasuredRefusal {
        patterns: &[&["WITH RECURSIVE is not supported in pipe syntax."]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::QueryStmtOrErrorLike(&[
            &["Pipe WITH not supported"],
            &["RECURSIVE is not supported in the WITH clause"],
            &["Recursion depth modifier is not supported"],
            &["Unsupported WITH entry dependency cycle: ", ""],
        ]),
        evidence: "BigQuery raises it for a `|> WITH RECURSIVE` in a query, view or table body \
                   before names resolve, unless a misplaced WITH RECURSIVE is written earlier; \
                   only a temporary function's body runs one. `SELECT 1 |> WITH RECURSIVE t AS \
                   (SELECT 5)` and every pipe_with.test query this excuses, dry-run verbatim \
                   with their tables present, answer `WITH RECURSIVE is not supported in pipe \
                   syntax.` (bigquerytest-503519, 2026-11-07). A table the service cannot look \
                   up answers first, which this port's analysis does not model, so only a \
                   resolved QueryStmt, upstream's own gate on that pipe WITH, its RECURSIVE or \
                   its depth modifier, or the dependency cycle upstream finds in its entries is \
                   excused",
    },
    MeasuredRefusal {
        patterns: &[&[
            "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS \
             SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
        ]],
        position: RefusalPosition::Unpositioned,
        recorded: Recorded::ErrorLike(&[
            &[
                "Table '",
                "' must not be recursively referenced from inside an inner recursive query",
            ],
            &[
                "Recursive union subquery must contain a reference to the recursive input table ",
                "",
            ],
            &["Unrecognized name: ", ""],
            &["Table not found: ", ""],
            &["Unsupported WITH entry dependency cycle: ", ""],
        ]),
        evidence: "BigQuery raises it for a WITH RECURSIVE that does not head the statement's own \
                   query, before names resolve and after its tables are looked up, where \
                   upstream resolves on and fails inside the nested recursion: every \
                   with_recursive.test, with_recursive_relaxed.test, recursive_views.test and \
                   pipe_recursive_union.test query this excuses, dry-run verbatim with its \
                   tables present (bigquerytest-503519, 2026-11-07), answers `WITH RECURSIVE \
                   is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, \
                   CREATE VIEW, INSERT, EXPORT DATA statements.`",
    },
];

const GRAPH_WIDE_DYNAMIC_LABEL_ERRORS: [&str; 4] = [
    "If a dynamically labeled node table exists, any defined edge table must also be \
     dynamically labeled",
    "If a dynamically labeled edge table exists, any defined node table must also be \
     dynamically labeled",
    "Cannot define more than one node table when using dynamic labels",
    "Cannot define more than one edge table when using dynamic labels",
];

const GRAPH_DDL_REFUSALS: &[&[&str]] = &[
    &["Inlined edge definition is not supported"],
    &["Dynamic label is not supported"],
    &["Dynamic properties are not supported"],
];

/// SampleAnnotation (testdata/sample_annotation.h) propagates annotations through resolved
/// expressions and refuses none of these element-table clauses, so the measured refusal is
/// reached under it as without it. Only a refusal the measured rule accepts is let through.
pub fn graph_ddl_refusal_precedes_annotation_context(case: &Case, evaluation: &Evaluation) -> bool {
    case.config.unreproducible_options.len() == 1
        && case
            .config
            .unreproducible_options
            .contains("enable_sample_annotation")
        && our_refusal(evaluation, RefusalPosition::Positioned).is_some_and(|ours| {
            GRAPH_DDL_REFUSALS
                .iter()
                .any(|parts| matches_pattern(parts, ours))
        })
        && measured_refusal(evaluation).is_some()
}

/// Pruning runs only after successful resolution (resolver_stmt.cc's
/// FinishResolveStatement), so it cannot move a feature gate's refusal.
pub fn feature_gate_precedes_pruning_context(case: &Case, evaluation: &Evaluation) -> bool {
    case.config.unreproducible_options.len() == 1
        && case
            .config
            .unreproducible_options
            .contains("prune_unused_columns")
        && gate_error_for_a_feature_bigquery_lacks(case, evaluation).is_some()
}

fn matches_pattern(parts: &[&str], sentence: &str) -> bool {
    let Some((first, rest)) = parts.split_first() else {
        return false;
    };
    let Some((last, middle)) = rest.split_last() else {
        return sentence == *first;
    };
    let Some(mut hole) = sentence
        .strip_prefix(first)
        .and_then(|rest| rest.strip_suffix(last))
    else {
        return false;
    };
    middle.iter().all(|part| match hole.find(part) {
        Some(at) => {
            hole = &hole[at + part.len()..];
            true
        }
        None => false,
    })
}

pub fn measured_refusal(evaluation: &Evaluation) -> Option<String> {
    let (ours, position) = our_refusal_with_position(evaluation)?;
    let refusal = MEASURED_REFUSALS.iter().find(|refusal| {
        refusal.position.admits(position)
            && refusal.recorded.admits(&evaluation.expected, position)
            && refusal
                .patterns
                .iter()
                .any(|parts| matches_pattern(parts, ours))
    })?;
    Some(format!(
        "we answered with the service's own refusal — {ours} — {}",
        refusal.evidence
    ))
}

pub fn connection_name_bigquery_cannot_place(evaluation: &Evaluation) -> Option<String> {
    let ours = our_refusal(evaluation, RefusalPosition::Unpositioned)?;
    let name = ours
        .strip_prefix("connection name \"")?
        .strip_suffix("\" cannot be resolved: cannot determine project name or location.")?;
    (!name.is_empty() && !name.contains('"')).then(|| {
        format!(
            "we answered with the service's own refusal -- {ours} -- measured as a dry run \
             against bigquerytest-503519 on 2026-09-17, where upstream places a one-part \
             connection name and resolves the tree the recording holds",
        )
    })
}

const KEYSET_TYPES_BIGQUERY_EXPECTATION: &str = "ERROR: First argument (key type) in function \
    KEYS.NEW_KEYSET must be one of 'AEAD_AES_GCM_256', 'DETERMINISTIC_AEAD_AES_SIV_CMAC_256', \
    but is 'invalid key type' [at 1:8]";

pub fn keyset_type_list_bigquery_lacks(evaluation: &Evaluation) -> Option<String> {
    if evaluation.actual.trim_end() != KEYSET_TYPES_BIGQUERY_EXPECTATION {
        return None;
    }
    let upstream = KEYSET_TYPES_BIGQUERY_EXPECTATION.replace(
        "'DETERMINISTIC_AEAD_AES_SIV_CMAC_256',",
        "'DETERMINISTIC_AEAD_AES_SIV_CMAC_256', 'FPE_FF1',",
    );
    (evaluation.expected.trim_end() == upstream).then(|| {
        "BigQuery dry run of SELECT KEYS.NEW_KEYSET('invalid key type'), measured \
             2026-10-24, lists only the two AEAD key types; upstream additionally lists \
             FPE_FF1. The full positioned service diagnostic is pinned in \
             functions/encryption-signatures.yml"
            .to_string()
    })
}

const UNPIVOT_CORRELATION_BIGQUERY_SENTENCE: &str =
    "ERROR: Correlated column references in UNPIVOT IN clause is not allowed";
const UNPIVOT_CORRELATION_UPSTREAM_SENTENCE: &str =
    "ERROR: Correlated column references in UNPIVOT IN clause are not allowed";

pub fn unpivot_correlation_wording_bigquery_keeps(evaluation: &Evaluation) -> Option<String> {
    let (ours, our_position) = split_position(evaluation.actual.trim_end());
    let (recorded, recorded_position) = split_position(evaluation.expected.trim_end());
    (ours == UNPIVOT_CORRELATION_BIGQUERY_SENTENCE
        && recorded == UNPIVOT_CORRELATION_UPSTREAM_SENTENCE
        && our_position.is_some()
        && our_position == recorded_position)
        .then(|| {
            "BigQuery dry runs on bigquerytest-503519, measured 2026-11-07, of both corpus \
             shapes (`IN (Key, x)` and `IN (Key, input.x)`, inline rows standing in for \
             KeyValue) answer `Correlated column references in UNPIVOT IN clause is not \
             allowed at [2:84]`; upstream reworded its recording to `are not allowed` at \
             GoogleSQL d48c569. The service's sentence is pinned in \
             query/unpivot-correlated-in-list.yml"
                .to_string()
        })
}

const MEASURE_OUTPUT_REFUSAL: &str = "ERROR: Returning expressions of type MEASURE is not allowed";

const UPSTREAM_AGG_HINT: &str = ". Use AGG to aggregate MEASURE types.";

pub fn measure_output_hint_bigquery_omits(case: &Case, evaluation: &Evaluation) -> Option<String> {
    let position = evaluation
        .actual
        .trim_end()
        .strip_prefix(MEASURE_OUTPUT_REFUSAL)?;
    let creates_a_temporary_table_function = bigquerysql::parse(&case.sql).is_ok_and(|parsed| {
        matches!(
            &parsed.kind,
            bigquerysql::ast::StatementKind::CreateTableFunction(create)
                if create.scope == bigquerysql::ast::CreateScope::Temporary
        )
    });
    (!creates_a_temporary_table_function
        && position.starts_with(" [at ")
        && evaluation.expected.trim_end()
            == format!("{MEASURE_OUTPUT_REFUSAL}{UPSTREAM_AGG_HINT}{position}"))
    .then(|| {
        "BigQuery dry runs on bigquerytest-503519, 2026-11-07, of a query, CREATE VIEW, CREATE \
         TABLE AS SELECT, CREATE TABLE FUNCTION, CREATE FUNCTION and CREATE AGGREGATE FUNCTION \
         returning a GRAPH_EXPAND measure each answer `Returning expressions of type MEASURE is \
         not allowed` at the recorded position, without the `Use AGG to aggregate MEASURE \
         types.` sentence GoogleSQL d48c569 appends"
            .to_string()
    })
}

const MATERIALIZED_VIEW_BIGQUERY_ADDS: &str =
    "ERROR: Materialized view query must reference at least one base table.";

pub fn materialized_view_base_table_bigquery_adds(evaluation: &Evaluation) -> Option<String> {
    // A `[parse_multiple]` case records one section per statement, so the
    // refusal can sit behind the trees of the statements before it.
    evaluation
        .actual
        .trim_end()
        .split(crate::analyzer::corpus::SECTION_SEPARATOR)
        .any(|section| section.trim() == MATERIALIZED_VIEW_BIGQUERY_ADDS)
        .then(|| {
            format!(
                "we answered with the service's own refusal — {} — which upstream has no rule \
                 for at any configuration",
                MATERIALIZED_VIEW_BIGQUERY_ADDS.trim_start_matches("ERROR: "),
            )
        })
}

const PSEUDO_COLUMN_LIST_LINE: &str = "\n+-pseudo_column_list=";
const CREATE_TABLE_AS_SELECT_HEAD: &str = "CreateTableAsSelectStmt\n";

pub fn ddl_pseudo_columns_in_a_ctas_bigquery_lacks(evaluation: &Evaluation) -> Option<String> {
    let expected = evaluation.expected.trim_end();
    if !expected.starts_with(CREATE_TABLE_AS_SELECT_HEAD) {
        return None;
    }
    let (before, rest) = expected.split_once(PSEUDO_COLUMN_LIST_LINE)?;
    let (_declared, after) = rest.split_once('\n')?;
    let actual = evaluation.actual.trim_end();
    let names_a_declared_pseudo_column = || {
        let name = actual.strip_prefix("ERROR: Unrecognized name: ")?;
        let name = name.split_once(' ').map_or(name, |(name, _)| name);
        crate::analyzer::ddl_pseudo_columns::names_a_driver_pseudo_column(name).then_some(name)
    };
    if actual == format!("{before}\n{after}") {
        return Some(
            "we resolved upstream's own tree without its pseudo_column_list: BigQuery declares \
             no DDL pseudo-column in a CREATE TABLE AS SELECT, where upstream declares them at \
             every configuration"
                .to_string(),
        );
    }
    let name = names_a_declared_pseudo_column()?;
    Some(format!(
        "we answered `Unrecognized name: {name}`: BigQuery declares no DDL pseudo-column in a \
         CREATE TABLE AS SELECT, so the name upstream's partitioning clause resolves is not a \
         name at all here",
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SentenceShape {
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ModuleOnlyRefusal {
    pub shape: SentenceShape,
    pub sentence: &'static str,
    pub upstream: &'static str,
}

const REFUSALS_UPSTREAM_RAISES_ONLY_INSIDE_A_MODULE: &[ModuleOnlyRefusal] = &[
    ModuleOnlyRefusal {
        shape: SentenceShape::Prefix,
        sentence: "Statement not supported inside modules: ",
        upstream: "resolver_stmt.cc:414-434",
    },
    ModuleOnlyRefusal {
        shape: SentenceShape::Prefix,
        sentence: "Modules do not support CREATE OR REPLACE for ",
        upstream: "resolver_stmt.cc:1367-1372",
    },
    ModuleOnlyRefusal {
        shape: SentenceShape::Prefix,
        sentence: "Modules do not support IF NOT EXISTS for ",
        upstream: "resolver_stmt.cc:1375-1379",
    },
    ModuleOnlyRefusal {
        shape: SentenceShape::Suffix,
        sentence: " requires the PUBLIC or PRIVATE modifier when used inside a module",
        upstream: "resolver_stmt.cc:1386-1394",
    },
];

pub fn recorded_module_context_refusal(case: &Case, evaluation: &Evaluation) -> Option<String> {
    if !case.config.statement_context_is_module
        || evaluation.actual != crate::analyzer::outcome::RESOLVED_SUCCESSFULLY
    {
        return None;
    }
    let (recorded, _) = split_position(&evaluation.expected);
    let recorded = recorded.strip_prefix("ERROR: ")?;
    let refusal =
        REFUSALS_UPSTREAM_RAISES_ONLY_INSIDE_A_MODULE
            .iter()
            .find(|refusal| match refusal.shape {
                SentenceShape::Prefix => recorded.starts_with(refusal.sentence),
                SentenceShape::Suffix => recorded.ends_with(refusal.sentence),
            })?;
    Some(format!(
        "the recording was taken under CONTEXT_MODULE and holds a refusal upstream guards on \
         exactly that context ({}), so the service — which has only CONTEXT_DEFAULT — never \
         answers this case with an error at all, and what the port met is that acceptance",
        refusal.upstream,
    ))
}

pub fn generic_object_type_bigquery_lacks(evaluation: &Evaluation) -> Option<String> {
    let ours = our_refusal(evaluation, RefusalPosition::Positioned)?;
    let (written, noun, bigquerys_set) = match ours.strip_suffix(" is not a supported object type")
    {
        Some(name) => (
            name,
            "object type",
            bigquerysql::dialect::GENERIC_ENTITY_TYPES,
        ),
        None => (
            ours.strip_suffix(" is not a supported nested object type")?,
            "nested object type",
            bigquerysql::dialect::GENERIC_SUB_ENTITY_TYPES,
        ),
    };
    let name = written
        .strip_prefix('`')
        .and_then(|inner| inner.strip_suffix('`'))
        .unwrap_or(written);
    if bigquerys_set
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
    {
        return None;
    }
    Some(format!(
        "we answered with the service's own refusal — `{name}` is not a {noun} BigQuery's fixed \
         set carries — where the recording was taken with the corpus's own set named on the case",
    ))
}

pub fn vector_configuration_bigquery_lacks(case: &Case, evaluation: &Evaluation) -> Option<String> {
    let feature = LanguageFeature::VectorType;
    if feature.enabled() || !case.config.features.contains(&feature) {
        return None;
    }
    let (sentence, position) = split_position(&evaluation.actual);
    let refusal = sentence.strip_prefix("ERROR: ")?;
    (position.is_some() && feature.info().is_analyzer_gate_error(refusal))
        .then(|| feature.info().note.to_string())
}

pub fn gate_error_for_a_feature_bigquery_lacks(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let (ours, position) = split_position(&evaluation.actual);
    let ours = ours.strip_prefix("ERROR: ")?;
    let sentence = ours.strip_prefix("Syntax error: ").unwrap_or(ours);
    let feature = features_bigquery_lacks(case).into_iter().find(|f| {
        let info = f.info();
        info.analyzer_gate_errors
            .iter()
            .any(|gate| is_the_gate_refusal(gate, ours, position.is_some()))
            || info
                .gate_errors
                .iter()
                .any(|gate| sentence.starts_with(gate))
    })?;
    Some(format!(
        "the case enabled FEATURE_{}, which BigQuery lacks, and our answer is the error upstream \
         itself raises without it",
        feature.upstream_name(),
    ))
}

const NOT_FOUND_HEADS: [&str; 3] = [
    "Function not found: ",
    "Table-valued function not found: ",
    "Type not found: ",
];

/// A not-found gate sentence names what the statement wrote, in the spelling it wrote, so the
/// name compares without regard to case while a `; Did you mean …?` tail compares exactly. Such
/// a refusal is always positioned on the name, and an unpositioned one is something else.
fn is_the_gate_refusal(gate: &str, ours: &str, positioned: bool) -> bool {
    match NOT_FOUND_HEADS
        .iter()
        .find_map(|head| Some((not_found_name_and_tail(gate, head)?, head)))
    {
        None => crate::feature::is_gate_sentence(gate, ours),
        Some(((gate_name, gate_tail), head)) => {
            positioned
                && not_found_name_and_tail(ours, head).is_some_and(|(name, tail)| {
                    name.eq_ignore_ascii_case(gate_name) && tail == gate_tail
                })
        }
    }
}

fn not_found_name_and_tail<'a>(sentence: &'a str, head: &str) -> Option<(&'a str, &'a str)> {
    let rest = sentence.strip_prefix(head)?;
    Some(rest.split_once(';').unwrap_or((rest, "")))
}

pub fn missing_name_of_a_feature_bigquery_lacks(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let feature =
        feature_leaving_out_the_name_we_refuse(case, evaluation, features_bigquery_lacks(case))?;
    Some(format!(
        "the case enabled FEATURE_{}, which BigQuery lacks, and upstream registers the name our \
         refusal names only with it on; BigQuery's catalog lacks the name and refuses the call \
         with our sentence",
        feature.upstream_name(),
    ))
}

pub fn missing_name_of_a_feature_bigquery_has(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let feature = feature_leaving_out_the_name_we_refuse(
        case,
        evaluation,
        features_bigquery_has_that_the_case_left_off(case),
    )?;
    Some(format!(
        "the case left FEATURE_{} off, which BigQuery has on, and upstream registers the name our \
         refusal names only with it off; BigQuery's catalog lacks the name and refuses the call \
         with our sentence",
        feature.upstream_name(),
    ))
}

/// The feature among `features` whose BigQuery setting leaves out the name our refusal names.
/// BigQuery refuses such a name before the call's own arguments resolve, so a recording that
/// refuses the statement earlier than we do points at a check the port passed over, as does a
/// statement BigQuery refuses before resolving its query.
fn feature_leaving_out_the_name_we_refuse(
    case: &Case,
    evaluation: &Evaluation,
    features: Vec<LanguageFeature>,
) -> Option<LanguageFeature> {
    let (ours, position) = split_position(evaluation.actual.trim_end());
    let ours = ours.strip_prefix("ERROR: ")?;
    if !recording_refuses_no_earlier_than(evaluation, position)
        || bigquery_refuses_the_model_before_its_query(case)
    {
        return None;
    }
    features.into_iter().find(|f| {
        f.info()
            .names_bigquery_lacks
            .iter()
            .any(|name| is_the_gate_refusal(name, ours, position.is_some()))
    })
}

/// BigQuery validates a CREATE MODEL's training options before it resolves the query, with
/// sentences bigquerysql does not raise, so only the measured `model_type='linear_reg'` shape
/// reaches the query there.
fn bigquery_refuses_the_model_before_its_query(case: &Case) -> bool {
    use bigquerysql::ast::{Expr, StatementKind};

    let Ok(statement) = bigquerysql::parse(&case.sql) else {
        return false;
    };
    let StatementKind::CreateModel(model) = &statement.kind else {
        return false;
    };
    !model.options.as_ref().is_some_and(|options| {
        options.entries.iter().any(|entry| {
            entry.name.name.eq_ignore_ascii_case("model_type")
                && matches!(
                    &entry.value,
                    Expr::StringLiteral { value, .. } if value.eq_ignore_ascii_case("linear_reg")
                )
        })
    })
}

fn recording_refuses_no_earlier_than(evaluation: &Evaluation, ours_at: Option<&str>) -> bool {
    let (recorded, recorded_at) = split_position(evaluation.expected.trim_end());
    if !recorded.starts_with("ERROR: ") {
        return true;
    }
    match (line_and_column(recorded_at), line_and_column(ours_at)) {
        (Some(recorded), Some(ours)) => recorded >= ours,
        _ => false,
    }
}

pub fn recorded_error_of_a_feature_bigquery_lacks(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if evaluation.actual != crate::analyzer::outcome::RESOLVED_SUCCESSFULLY {
        return None;
    }
    let (recorded, _) = split_position(&evaluation.expected);
    let recorded = recorded.strip_prefix("ERROR: ")?;
    let feature = features_bigquery_lacks(case)
        .into_iter()
        .find(|f| f.info().analyzer_errors_it_raises.contains(&recorded))?;
    Some(format!(
        "the case turned FEATURE_{} on, which BigQuery lacks, and the recording is the error \
         upstream raises only with it — so the service never answers this case with that error, \
         and what the port met is the acceptance it gives instead",
        feature.upstream_name(),
    ))
}

const OPERATOR_SIGNATURE_MISMATCH: &str = "No matching signature for operator ";

/// The case turned on LATERAL_COLUMN_REFERENCES, which BigQuery lacks, and our refusal sits on
/// a lateral reference: a name in a SELECT's select list or WHERE clause, possibly inside a
/// subquery there, that another item of that select list outputs and that no FROM item of that
/// SELECT or of a subquery between provides. The feature resolves such a reference to the
/// select-list column; BigQuery resolves it as if that column were not there.
pub fn lateral_reference_bigquery_lacks(case: &Case, evaluation: &Evaluation) -> Option<String> {
    use bigquerysql::ast::visit::Node;

    let feature = LanguageFeature::LateralColumnReferences;
    if feature.enabled() || !case.config.features.contains(&feature) {
        return None;
    }
    let (ours, position) = our_refusal_with_position(evaluation)?;
    let (line, column) = line_and_column(position)?;
    let offset = bigquerysql::Position { line, column }.byte_offset(&case.sql)?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let referenced = Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_identifier)
        .find(|identifier| identifier.span.start == offset)?;
    if ours != format!("Unrecognized name: {referenced}")
        && !ours.starts_with(OPERATOR_SIGNATURE_MISMATCH)
    {
        return None;
    }
    let mut enclosing: Vec<&bigquerysql::ast::Select> = Node::Statement(&statement)
        .descendants()
        .filter_map(|node| match node {
            Node::Select(select) if contains(select.span, offset) => Some(select),
            _ => None,
        })
        .collect();
    enclosing.sort_by_key(|select| select.span.end - select.span.start);
    let name = referenced.as_str();
    let mut output_by_another_item = false;
    for block in enclosing {
        let provided = names_a_from_clause_provides(block.from.as_ref(), &statement)?;
        if provided.iter().any(|from| from.eq_ignore_ascii_case(name)) {
            return None;
        }
        let in_the_select_list = block
            .select_list
            .iter()
            .any(|item| contains(select_column_span(item), offset));
        let in_the_where_clause = block
            .where_clause
            .as_ref()
            .is_some_and(|clause| contains(clause.expr.span(), offset));
        output_by_another_item = (in_the_select_list || in_the_where_clause)
            && block
                .select_list
                .iter()
                .filter(|item| !contains(select_column_span(item), offset))
                .any(|item| {
                    select_column_names(item, &statement)
                        .is_some_and(|names| names.iter().any(|out| out.eq_ignore_ascii_case(name)))
                });
        if output_by_another_item {
            break;
        }
    }
    output_by_another_item.then(|| {
        format!(
            "the case turned FEATURE_LATERAL_COLUMN_REFERENCES on, which BigQuery lacks, and our \
             refusal sits on `{referenced}`, which another item of an enclosing select list \
             outputs and no FROM item in between provides. BigQuery does not resolve such a \
             lateral reference: every such lateral_column_alias.test case, dry-run verbatim \
             against \
             bigquerytest-503519 on 2026-11-07, answered byte for byte what the port answered, \
             e.g. `SELECT x.field1 AS b, b+rand() AS c FROM (SELECT STRUCT(1 AS field1) AS x) \
             GROUP BY x.field1, b` with `Unrecognized name: b at [1:23]`",
        )
    })
}

fn contains(span: bigquerysql::Span, offset: usize) -> bool {
    span.start <= offset && offset < span.end
}

fn select_column_span(item: &bigquerysql::ast::SelectColumn) -> bigquerysql::Span {
    use bigquerysql::ast::SelectColumn;
    match item {
        SelectColumn::Expr { span, .. }
        | SelectColumn::Star { span }
        | SelectColumn::StarWithModifiers { span, .. }
        | SelectColumn::DotStar { span, .. }
        | SelectColumn::DotStarWithModifiers { span, .. } => *span,
    }
}

/// The names one select-list item outputs, or `None` where its text does not settle them: an
/// explicit alias, the last name of a path, and for a `.*` over a STRUCT constructor, or over
/// a name some select list aliases one to, that constructor's field aliases.
fn select_column_names<'a>(
    item: &'a bigquerysql::ast::SelectColumn,
    statement: &'a bigquerysql::ast::Statement,
) -> Option<Vec<&'a str>> {
    use bigquerysql::ast::{Expr, Identifier, SelectColumn};
    match item {
        SelectColumn::Expr {
            alias: Some(alias), ..
        } => Some(vec![alias.name.as_str()]),
        SelectColumn::Expr {
            expr, alias: None, ..
        } => Some(match expr {
            Expr::Path(path) => path
                .names
                .last()
                .map(Identifier::as_str)
                .into_iter()
                .collect(),
            Expr::DotIdentifier { name, .. } => vec![name.as_str()],
            _ => Vec::new(),
        }),
        SelectColumn::DotStar { expr, .. } | SelectColumn::DotStarWithModifiers { expr, .. } => {
            struct_field_aliases(expr, statement)
        }
        SelectColumn::Star { .. } | SelectColumn::StarWithModifiers { .. } => None,
    }
}

fn struct_field_aliases<'a>(
    expr: &'a bigquerysql::ast::Expr,
    statement: &'a bigquerysql::ast::Statement,
) -> Option<Vec<&'a str>> {
    use bigquerysql::ast::visit::Node;
    use bigquerysql::ast::{Expr, SelectColumn};
    let constructor = match expr {
        Expr::StructConstructorWithKeyword { .. } => expr,
        Expr::Path(path) => {
            let [name] = path.names.as_slice() else {
                return None;
            };
            Node::Statement(statement)
                .descendants()
                .find_map(|node| match node {
                    Node::SelectColumn(SelectColumn::Expr {
                        expr: constructor @ Expr::StructConstructorWithKeyword { .. },
                        alias: Some(alias),
                        ..
                    }) if alias.name.as_str().eq_ignore_ascii_case(name.as_str()) => {
                        Some(constructor)
                    }
                    _ => None,
                })?
        }
        _ => return None,
    };
    let Expr::StructConstructorWithKeyword { args, .. } = constructor else {
        return None;
    };
    args.iter()
        .map(|arg| arg.alias.as_ref().map(|alias| alias.name.as_str()))
        .collect()
}

/// The names a FROM clause makes visible, or `None` where its text does not settle them: an
/// item's alias, and the columns of a subquery or of a WITH entry it names.
fn names_a_from_clause_provides<'a>(
    from: Option<&'a bigquerysql::ast::FromClause>,
    statement: &'a bigquerysql::ast::Statement,
) -> Option<Vec<&'a str>> {
    let Some(from) = from else {
        return Some(Vec::new());
    };
    let mut names = Vec::new();
    table_expression_names(&from.table, statement, &mut names)?;
    Some(names)
}

fn table_expression_names<'a>(
    table: &'a bigquerysql::ast::TableExpr,
    statement: &'a bigquerysql::ast::Statement,
    names: &mut Vec<&'a str>,
) -> Option<()> {
    use bigquerysql::ast::visit::Node;
    use bigquerysql::ast::{TableExpr, TablePathBase, WithClauseEntry};
    match table {
        TableExpr::Subquery(subquery) => {
            names.extend(subquery.alias.as_ref().map(|alias| alias.name.as_str()));
            names.extend(query_output_names(&subquery.query, statement)?);
        }
        TableExpr::Path(path) => {
            let TablePathBase::Path(written) = &path.base else {
                return None;
            };
            let [name] = written.names.as_slice() else {
                return None;
            };
            let entry = Node::Statement(statement)
                .descendants()
                .find_map(|node| match node {
                    Node::WithClause(with) => with.entries.iter().find_map(|entry| match entry {
                        WithClauseEntry::Query(aliased)
                            if aliased.name.as_str().eq_ignore_ascii_case(name.as_str()) =>
                        {
                            Some(aliased)
                        }
                        _ => None,
                    }),
                    _ => None,
                })?;
            names.push(
                path.alias
                    .as_ref()
                    .map_or(name.as_str(), |alias| alias.name.as_str()),
            );
            names.extend(query_output_names(&entry.query, statement)?);
        }
        TableExpr::Join(join) => {
            table_expression_names(&join.left, statement, names)?;
            table_expression_names(&join.right, statement, names)?;
        }
        TableExpr::ParenthesizedJoin(join) => table_expression_names(&join.join, statement, names)?,
        TableExpr::Tvf(_)
        | TableExpr::GraphTable(_)
        | TableExpr::GroupRows(_)
        | TableExpr::PipeJoinLhsPlaceholder(_) => return None,
    }
    Some(())
}

fn query_output_names<'a>(
    query: &'a bigquerysql::ast::Query,
    statement: &'a bigquerysql::ast::Statement,
) -> Option<Vec<&'a str>> {
    use bigquerysql::ast::{QueryBody, QueryPrimary};
    if !query.pipe_operators.is_empty() {
        return None;
    }
    let primary = match &query.body {
        QueryBody::Primary(primary) => primary,
        QueryBody::SetOperation(operation) => operation.inputs.first()?,
        _ => return None,
    };
    match primary {
        QueryPrimary::Select(select) => {
            let mut names = Vec::new();
            for item in &select.select_list {
                names.extend(select_column_names(item, statement)?);
            }
            Some(names)
        }
        QueryPrimary::Parenthesized(inner) => query_output_names(&inner.query, statement),
        _ => None,
    }
}

const STATEMENT_NOT_SUPPORTED: &str = "Statement not supported: ";

pub fn statement_kind_bigquery_does_not_analyze(evaluation: &Evaluation) -> Option<String> {
    let ours = our_refusal(evaluation, RefusalPosition::Positioned)?;
    let kind = ours.strip_prefix(STATEMENT_NOT_SUPPORTED)?;
    (!bigquerysql::dialect::analyzes_statement_kind(kind)).then(|| {
        format!(
            "we answered with the service's own `Statement not supported: {kind}`, the sentence \
             upstream raises for a kind left out of SupportsStatementKind — a set BigQuery \
             narrows and every corpus configuration widens",
        )
    })
}

pub fn aggregate_shape_bigquery_refuses(evaluation: &Evaluation) -> Option<String> {
    if evaluation.expected.starts_with("ERROR: ") {
        return None;
    }
    let ours = our_refusal(evaluation, RefusalPosition::Unpositioned)?;
    let supported_refusal = if ours == "WHERE clause is not supported inside Window function call" {
        true
    } else {
        let rest = ours.strip_prefix("Function ")?;
        let function = [
                " has empty aggregate function list. This is not supported in multi-level aggregation.",
                " has both having expression and group by list. This is not supported in multi-level aggregation.",
            ]
            .into_iter()
            .find_map(|suffix| rest.strip_suffix(suffix))?;
        bigquerysql::resolved::BuiltinFunction::lookup_by_name_or_alias(function).is_some_and(
            |function| function.kind() == bigquerysql::resolved::FunctionKind::Aggregate,
        )
    };
    supported_refusal.then(|| {
        format!(
            "we answered with the service's own aggregate-shape refusal — {ours} — measured \
             by dry runs and execution against bigquerytest-503519 on 2026-10-24 and pinned \
             in functions/aggregate/where-modifier.yml and multi-level-aggregation.yml; \
             upstream resolves these shapes, but BigQuery refuses them after resolution",
        )
    })
}

pub fn multilevel_rewrite_bigquery_refuses(evaluation: &Evaluation) -> Option<String> {
    if evaluation.expected.starts_with("ERROR: ") {
        return None;
    }
    let ours = our_refusal(evaluation, RefusalPosition::Unpositioned)?;
    let measured = match ours {
        "Multi-level aggregation not supported in ARRAY_AGG without IGNORE NULLS behavior"
        | "Multi-level aggregation not supported in STRING_AGG with ORDER BY"
        | "Multil-level aggregation cannot be used together with GROUPING SETS/ROLLUP/CUBE." => {
            true
        }
        sentence => {
            let function = sentence
                .strip_prefix(
                    "In multi-level aggregation, we only support at most two levels of aggregation \
                     and the input to the inner aggregate function call should only contain scalar \
                     expressions. Aggregate function ",
                )?
                .strip_suffix(" violates this requirement.")?;
            bigquerysql::resolved::BuiltinFunction::lookup_by_name_or_alias(function).is_some_and(
                |function| function.kind() == bigquerysql::resolved::FunctionKind::Aggregate,
            )
        }
    };
    measured.then(|| {
        format!(
            "we answered with the service's own multi-level aggregate rewrite refusal — {ours} — \
             verified by dry runs and execution against bigquerytest-503519 on 2026-10-24; \
             the measured aggregate probes pin these restrictions, which upstream's \
             successful resolved tree does not enforce",
        )
    })
}

pub fn braced_constructor_bigquery_refuses(case: &Case, evaluation: &Evaluation) -> Option<String> {
    use bigquerysql::ast::{Expr, visit::Node};

    if evaluation.expected.starts_with("ERROR: ") {
        return None;
    }
    let (ours, position) = split_position(evaluation.actual.trim_end());
    if ours != "ERROR: Braced constructors are not supported" {
        return None;
    }
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let mut measured_constructor_at_position = false;
    for expr in Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_expr)
    {
        match expr {
            // The service rejects MAP at its type and arbitrary expression suffixes at the
            // opening brace. Our broader constructor error must not excuse either gap.
            Expr::TypedBracedConstructor { .. } | Expr::BracedConstructorExtendedExpr { .. } => {
                return None;
            }
            Expr::BracedConstructor(_)
            | Expr::BracedNewConstructor { .. }
            | Expr::StructBracedConstructor { .. }
            | Expr::UpdateConstructor { .. } => {
                measured_constructor_at_position |= case.is_at(expr.span().start, position);
            }
            _ => {}
        }
    }
    measured_constructor_at_position.then(|| {
        "we answered with the service's own braced-constructor refusal at the constructor's \
         start, measured by dry runs against bigquerytest-503519 on 2026-10-24 for untyped, \
         STRUCT, typed STRUCT, NEW-proto, and UPDATE constructors; MAP constructors and \
         arbitrary expression suffixes are excluded because their service errors differ"
            .to_string()
    })
}

pub fn map_expression_type_bigquery_refuses(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    use bigquerysql::ast::{Expr, Type, TypeKind, visit::Node};

    fn first_map_type(ty: &Type) -> Option<&Type> {
        match &ty.kind {
            TypeKind::Map { key, value } => first_map_type(key)
                .or_else(|| first_map_type(value))
                .or(Some(ty)),
            TypeKind::Array(element) | TypeKind::Range(element) => first_map_type(element),
            TypeKind::Struct(fields) => fields.iter().find_map(|field| first_map_type(&field.ty)),
            TypeKind::Simple(_) | TypeKind::Function { .. } => None,
        }
    }

    if evaluation.expected.starts_with("ERROR: ") {
        return None;
    }
    let (ours, position) = split_position(evaluation.actual.trim_end());
    if ours != "ERROR: MAP datatype is not supported" {
        return None;
    }
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    Node::Statement(&statement)
        .descendants()
        .filter_map(Node::as_expr)
        .filter_map(|expr| match expr {
            Expr::Cast { type_name, .. } => first_map_type(type_name),
            Expr::TypedBracedConstructor { ty, .. } => first_map_type(ty),
            _ => None,
        })
        .any(|ty| case.is_at(ty.span.start, position))
        .then(|| {
            "we answered with the service's MAP type refusal at the first MAP type reached \
             after resolving child types in CAST or a typed braced expression, measured by \
             dry runs against bigquerytest-503519 on 2026-10-24; child-type failures and \
             earlier query errors remain visible, as do originally-error recordings"
                .to_string()
        })
}

pub fn plain_create_index_bigquery_refuses(case: &Case, evaluation: &Evaluation) -> Option<String> {
    let (ours, position) = split_position(evaluation.actual.trim_end());
    if ours != "ERROR: CREATE INDEX is not supported" {
        return None;
    }
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let bigquerysql::ast::StatementKind::CreateIndex(index) = &statement.kind else {
        return None;
    };
    if index.index_type != bigquerysql::ast::IndexType::Default {
        return None;
    }
    case.is_at(index.span.start, position).then(|| {
        "we answered with the service's plain CREATE INDEX refusal at the statement's start, \
         measured by dry runs against bigquerytest-503519 on 2026-10-24 before catalog, \
         expression, and conflicting-modifier checks, including exact corpus inputs whose \
         upstream recordings reject those later checks; SEARCH, VECTOR, AI, and hinted \
         index forms and earlier syntax errors are excluded"
            .to_string()
    })
}

pub fn plain_index_refusal_precedes_duplicate_option_context(
    case: &Case,
    evaluation: &Evaluation,
) -> bool {
    case.config.unreproducible_options.len() == 1
        && case
            .config
            .unreproducible_options
            .contains("disallow_duplicate_options")
        && plain_create_index_bigquery_refuses(case, evaluation).is_some()
}

fn query_has_no_clauses(query: &bigquerysql::ast::Query) -> bool {
    query.with_clause.is_none()
        && query.order_by.is_none()
        && query.limit_offset.is_none()
        && query.pipe_operators.is_empty()
}

fn select_has_no_clauses(select: &bigquerysql::ast::Select) -> bool {
    select.from.is_none() && select_has_no_clauses_except_from(select)
}

fn select_has_no_clauses_except_from(select: &bigquerysql::ast::Select) -> bool {
    select.hint.is_none()
        && !select.distinct
        && select.with_modifier.is_none()
        && select.select_as.is_none()
        && select.where_clause.is_none()
        && select.group_by.is_none()
        && select.having.is_none()
        && select.qualify.is_none()
        && select.window_clause.is_none()
}

fn bare_select(query: &bigquerysql::ast::Query) -> Option<&bigquerysql::ast::Select> {
    use bigquerysql::ast::{QueryBody, QueryPrimary};

    let QueryBody::Primary(QueryPrimary::Select(select)) = &query.body else {
        return None;
    };
    (query_has_no_clauses(query) && select_has_no_clauses(select)).then_some(select)
}

fn query_in_a_measured_quantified_expression(query: &bigquerysql::ast::Query) -> bool {
    use bigquerysql::ast::{AllOrDistinct, QueryBody, QueryPrimary, SetOpType};

    if bare_select(query).is_some() {
        return true;
    }
    let QueryBody::SetOperation(operation) = &query.body else {
        return false;
    };
    query_has_no_clauses(query)
        && operation.metadata.iter().all(|metadata| {
            metadata.op == SetOpType::Union
                && metadata.all_or_distinct == AllOrDistinct::All
                && metadata.hint.is_none()
                && metadata.column_match.is_none()
                && metadata.column_propagation.is_none()
                && metadata.column_list.is_none()
        })
        && operation.inputs.iter().all(
            |input| matches!(input, QueryPrimary::Select(select) if select_has_no_clauses(select)),
        )
}

fn single_bare_selected_expression(
    statement: &bigquerysql::ast::Statement,
) -> Option<&bigquerysql::ast::Expr> {
    use bigquerysql::ast::{SelectColumn, StatementKind, visit::Node};

    if Node::Statement(statement)
        .descendants()
        .filter_map(|node| match node {
            Node::Query(query) => Some(query),
            _ => None,
        })
        .any(|query| !query_in_a_measured_quantified_expression(query))
    {
        return None;
    }
    let StatementKind::Query(statement) = &statement.kind else {
        return None;
    };
    let select = bare_select(&statement.query)?;
    let [
        SelectColumn::Expr {
            expr, alias: None, ..
        },
    ] = select.select_list.as_slice()
    else {
        return None;
    };
    Some(expr.unparenthesized())
}

pub fn quantified_comparison_bigquery_refuses(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    use bigquerysql::ast::{AnySomeAll, BinaryOp, Expr, QuantifiedOp};

    let (ours, position) = split_position(evaluation.actual.trim_end());
    if !ours.starts_with("ERROR: Quantified comparisons (") {
        return None;
    }
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let Expr::Quantified {
        op: QuantifiedOp::Compare(op),
        quantifier,
        op_loc,
        ..
    } = single_bare_selected_expression(&statement)?
    else {
        return None;
    };
    let operator = match op {
        BinaryOp::Eq
        | BinaryOp::NotEq
        | BinaryOp::NotEqAngle
        | BinaryOp::Lt
        | BinaryOp::LtEq
        | BinaryOp::Gt
        | BinaryOp::GtEq => op.symbol(),
        _ => return None,
    };
    let quantifier = match quantifier {
        AnySomeAll::Any => "ANY",
        AnySomeAll::Some => "SOME",
        AnySomeAll::All => "ALL",
    };
    (ours == format!("ERROR: Quantified comparisons ({operator} {quantifier}) are not supported")
        && case.is_at(op_loc.start, position))
    .then(|| {
        "we answered with the service's quantified-comparison refusal for a single outer \
         expression in a bare SELECT, with its exact operator, quantifier, and position; \
         parse probes and exact corpus dry runs against bigquerytest-503519 on 2026-10-24 \
         establish that this analysis gate precedes both operands, including nested \
         comparisons and later recorded errors; other query shapes are excluded"
            .to_string()
    })
}

fn like_subquery_refusal_matches(
    case: &Case,
    evaluation: &Evaluation,
    quantifier: bigquerysql::ast::AnySomeAll,
    query: &bigquerysql::ast::Query,
) -> bool {
    use bigquerysql::ast::AnySomeAll;

    let (ours, position) = split_position(evaluation.actual.trim_end());
    let Some(position) = position else {
        return false;
    };
    let quantifier = match quantifier {
        AnySomeAll::Any => "ANY",
        AnySomeAll::Some => "SOME",
        AnySomeAll::All => "ALL",
    };
    ours == format!(
        "ERROR: The LIKE ANY|SOME|ALL operator does not support subquery expression \
             as patterns. Patterns must be string or bytes; did you mean LIKE \
             {quantifier} (pattern1, pattern2, ...)?"
    ) && case.is_at(query.span.start, position)
}

pub fn like_subquery_bigquery_refuses(case: &Case, evaluation: &Evaluation) -> Option<String> {
    use bigquerysql::ast::{Expr, PredicateRhs, QuantifiedOp};

    let (ours, _) = split_position(evaluation.actual.trim_end());
    if !ours.starts_with("ERROR: The LIKE ANY|SOME|ALL operator does not support subquery") {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let Expr::Quantified {
        op: QuantifiedOp::Like { .. },
        quantifier,
        rhs: PredicateRhs::Subquery(query),
        ..
    } = single_bare_selected_expression(&statement)?
    else {
        return None;
    };
    like_subquery_refusal_matches(case, evaluation, *quantifier, query).then(|| {
        "we answered with the service's LIKE subquery refusal for a single outer expression \
         in a bare SELECT, with its exact quantifier and subquery position; parse probes \
         and exact corpus dry runs against bigquerytest-503519 on 2026-10-24 establish \
         that this analysis gate precedes both operands, including nested quantifiers \
         and later recorded errors; catalog-dependent and other query shapes are excluded"
            .to_string()
    })
}

fn is_plain_fixture_table(from: &bigquerysql::ast::FromClause, expected: &str) -> bool {
    use bigquerysql::ast::{TableExpr, TablePathBase};

    let TableExpr::Path(table) = &from.table else {
        return false;
    };
    let TablePathBase::Path(path) = &table.base else {
        return false;
    };
    matches!(path.names.as_slice(), [name] if name.name == expected)
        && table.hint.is_none()
        && table.alias.is_none()
        && table.with_offset.is_none()
        && table.for_system_time.is_none()
        && table.pivot.is_none()
        && table.postfix.is_empty()
}

fn is_fixture_drop(operator: &bigquerysql::ast::PipeOperator, names: &[&str]) -> bool {
    use bigquerysql::ast::{IdentifierOrUnpack, PipeOperatorKind};

    let PipeOperatorKind::Drop(drop) = &operator.kind else {
        return false;
    };
    drop.items.len() == names.len()
        && drop.items.iter().zip(names).all(|(item, expected)| {
            matches!(item, IdentifierOrUnpack::Identifier(name) if name.name.eq_ignore_ascii_case(expected))
        })
}

fn is_measured_like_fixture_query(
    query: &bigquerysql::ast::Query,
    quantifier: bigquerysql::ast::AnySomeAll,
) -> bool {
    use bigquerysql::ast::{
        AnySomeAll, Expr, PipeOperatorKind, QueryBody, QueryPrimary, SelectColumn,
    };

    if query.with_clause.is_some() || query.order_by.is_some() || query.limit_offset.is_some() {
        return false;
    }
    match &query.body {
        QueryBody::Primary(QueryPrimary::Select(select)) => {
            let [
                SelectColumn::Expr {
                    expr: Expr::Path(column),
                    alias: None,
                    order: None,
                    ..
                },
            ] = select.select_list.as_slice()
            else {
                return false;
            };
            quantifier == AnySomeAll::All
                && query.pipe_operators.is_empty()
                && select_has_no_clauses_except_from(select)
                && matches!(column.names.as_slice(), [name] if name.name.eq_ignore_ascii_case("string_ci"))
                && select
                    .from
                    .as_ref()
                    .is_some_and(|from| is_plain_fixture_table(from, "CollatedTable"))
        }
        QueryBody::From(from) if quantifier == AnySomeAll::Any => {
            match query.pipe_operators.as_slice() {
                [drop] => {
                    is_plain_fixture_table(&from.from_clause, "query_table")
                        && is_fixture_drop(
                            drop,
                            &["id", "query_embedding", "embedding", "float_embedding"],
                        )
                }
                [extend, drop] => {
                    let PipeOperatorKind::Extend(select) = &extend.kind else {
                        return false;
                    };
                    let [
                        SelectColumn::Expr {
                            expr: Expr::StringLiteral { .. },
                            alias: Some(alias),
                            order: None,
                            ..
                        },
                    ] = select.select_list.as_slice()
                    else {
                        return false;
                    };
                    is_plain_fixture_table(&from.from_clause, "EnumTable")
                        && select_has_no_clauses(select)
                        && alias.name.name.eq_ignore_ascii_case("pattern")
                        && is_fixture_drop(drop, &["key", "TestEnum", "AnotherTestEnum"])
                }
                _ => false,
            }
        }
        _ => false,
    }
}

pub fn like_fixture_subquery_bigquery_refuses(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    use bigquerysql::ast::{Expr, PredicateRhs, QuantifiedOp, SelectColumn, StatementKind};

    if !evaluation
        .actual
        .starts_with("ERROR: The LIKE ANY|SOME|ALL operator does not support subquery")
    {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let StatementKind::Query(statement) = &statement.kind else {
        return None;
    };
    let select = bare_select(&statement.query)?;
    let [
        SelectColumn::Expr {
            expr,
            alias: None,
            order: None,
            ..
        },
    ] = select.select_list.as_slice()
    else {
        return None;
    };
    let Expr::Quantified {
        left,
        op: QuantifiedOp::Like { .. },
        quantifier,
        hint: None,
        rhs: PredicateRhs::Subquery(query),
        ..
    } = expr.unparenthesized()
    else {
        return None;
    };
    (matches!(left.unparenthesized(), Expr::StringLiteral { .. })
        && is_measured_like_fixture_query(query, *quantifier)
        && like_subquery_refusal_matches(case, evaluation, *quantifier, query))
    .then(|| {
        "we answered with the service's exact LIKE subquery refusal for a measured known-fixture \
         query shape; exact corpus dry runs with a run-owned default dataset against \
         bigquerytest-503519 on 2026-10-24 used CollatedTable's source-matched string_ci \
         column/collation or table-existence controls for the pipe queries; missing-column \
         controls prove that the refused subquery's dropped FLOAT32/ENUM columns are never \
         inspected, while table lookup still precedes the gate; other resource and query \
         shapes remain excluded"
            .to_string()
    })
}

pub fn like_fixture_refusal_precedes_pruning_context(case: &Case, evaluation: &Evaluation) -> bool {
    // Pruning runs only after successful resolution (resolver_stmt.cc's
    // FinishResolveStatement); it cannot affect these measured early refusals.
    case.config.unreproducible_options.len() == 1
        && case
            .config
            .unreproducible_options
            .contains("prune_unused_columns")
        && like_fixture_subquery_bigquery_refuses(case, evaluation).is_some()
}

pub fn report_format_bigquery_refuses(evaluation: &Evaluation) -> Option<String> {
    let (ours, our_at) = split_position(evaluation.actual.trim_end());
    let ours = ours.strip_prefix("ERROR: ")?;
    if our_at.is_none()
        || !bigquerysql::dialect::is_report_format_refusal(ours)
        || a_kind_external_has_no_signatures_over(&evaluation.actual).is_some()
    {
        return None;
    }
    let (recorded, recorded_at) = split_position(evaluation.expected.trim_end());
    if let Some(recorded) = recorded.strip_prefix("ERROR: ")
        && (recorded_at != our_at || recorded.lines().next() != ours.lines().next())
    {
        return None;
    }
    Some(
        "we answered with the service's own refusal of the report_format argument, measured \
         as dry runs against bigquerytest-503519 on 2026-10-21: no differential privacy \
         aggregate of BigQuery's has a signature taking it, so a recorded tree resolved a \
         report signature BigQuery lacks, and a recorded error refuses the same call at the \
         same place, listing the signatures the case's configuration registers"
            .to_string(),
    )
}

pub fn differential_privacy_function_bigquery_lacks(evaluation: &Evaluation) -> Option<String> {
    let (ours, our_at) = split_position(evaluation.actual.trim_end());
    let ours = ours.strip_prefix("ERROR: ")?;
    let (recorded, recorded_at) = split_position(evaluation.expected.trim_end());
    let recorded_ahead =
        recorded.starts_with("ERROR: ") && line_and_column(recorded_at) < line_and_column(our_at);
    (our_at.is_some()
        && !recorded_ahead
        && bigquerysql::dialect::is_unregistered_differential_privacy_function(ours))
    .then(|| {
        format!(
            "we answered with the service's own refusal — {ours} — measured as dry runs against \
             bigquerytest-503519 on 2026-10-21: BigQuery registers no differential privacy form \
             of this aggregate, so the call fails its lookup before its arguments are read, \
             where upstream resolves the form and records a tree or a refusal no earlier in the \
             statement",
        )
    })
}

pub(crate) fn line_and_column(position: Option<&str>) -> Option<(u32, u32)> {
    let (line, column) = position?.split_once(':')?;
    Some((line.parse().ok()?, column.parse().ok()?))
}

pub fn procedure_option_bigquery_refuses(case: &Case, evaluation: &Evaluation) -> Option<String> {
    let declares_a_procedure = case
        .sql
        .trim_start()
        .get(.."CREATE PROCEDURE".len())
        .is_some_and(|head| head.eq_ignore_ascii_case("CREATE PROCEDURE"));
    if !declares_a_procedure {
        return None;
    }
    let ours = our_refusal(evaluation, RefusalPosition::Positioned)?;
    (ours.starts_with("Unknown option: ") || ours == "Parameters are not supported").then(|| {
        format!(
            "we answered with the service's own refusal of a procedure option — {ours} — \
             BigQuery admits only its own procedure options and resolves their values without \
             query parameters, rules upstream has at no configuration, so the recorded tree is \
             one BigQuery never builds",
        )
    })
}

const GRANTEE_EXPR_LIST_HEAD: &str = "+-grantee_expr_list=";
const GRANTEE_EXPR_LIST_ITEMS: [&str; 2] = [
    "| +-Literal(type=STRING, value=",
    "  +-Literal(type=STRING, value=",
];
const GRANTEE_LIST_HEAD: &str = "+-grantee_list=";

pub fn grantee_list_shape_under_a_feature_bigquery_has(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let feature = LanguageFeature::ParametersInGranteeList;
    if !feature.enabled() || case.config.features.contains(&feature) {
        return None;
    }
    let (recorded_names, without_the_recorded_list) =
        grantee_strings_and_the_rest(&evaluation.expected, GRANTEE_LIST_HEAD)?;
    let (our_names, without_our_list) =
        grantee_strings_and_the_rest(&evaluation.actual, GRANTEE_EXPR_LIST_HEAD)?;
    if recorded_names != our_names || without_the_recorded_list != without_our_list {
        return None;
    }
    Some(format!(
        "the two trees differ only in which grantee field carries {}, which is what \
         FEATURE_{} decides, and BigQuery has that feature",
        our_names.join(", "),
        feature.upstream_name(),
    ))
}

fn grantee_strings_and_the_rest(dump: &str, head: &str) -> Option<(Vec<String>, Vec<String>)> {
    let lines: Vec<&str> = dump.lines().collect();
    let at = lines.iter().position(|line| line.starts_with(head))?;
    let (names, consumed) = if head == GRANTEE_LIST_HEAD {
        let inside = lines[at]
            .strip_prefix(head)?
            .strip_prefix('[')?
            .strip_suffix(']')?;
        let names: Option<Vec<String>> = inside.split(", ").map(unquoted_identifier).collect();
        (names?, 1)
    } else {
        let mut names = Vec::new();
        while let Some(rest) = lines.get(at + 1 + names.len()).and_then(|line| {
            GRANTEE_EXPR_LIST_ITEMS
                .iter()
                .find_map(|item| line.strip_prefix(item))
        }) {
            names.push(unquoted_string_literal(rest.strip_suffix(')')?)?);
        }
        let consumed = names.len() + 1;
        (names, consumed)
    };
    if names.is_empty() {
        return None;
    }
    let mut rest: Vec<String> = lines[..at].iter().map(|l| (*l).to_string()).collect();
    rest.extend(lines[at + consumed..].iter().map(|l| (*l).to_string()));
    Some((names, rest))
}

fn unquoted_identifier(written: &str) -> Option<String> {
    let bare = written.strip_prefix('`').and_then(|r| r.strip_suffix('`'));
    let name = bare.unwrap_or(written);
    (!name.is_empty() && !name.contains('\\')).then(|| name.to_string())
}

fn unquoted_string_literal(written: &str) -> Option<String> {
    let inner = written.strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains('\\')).then(|| inner.to_string())
}

pub fn features_bigquery_lacks(case: &Case) -> Vec<LanguageFeature> {
    case.config
        .features
        .iter()
        .copied()
        .filter(|f| !f.enabled())
        .collect()
}

fn features_bigquery_has_that_the_case_left_off(case: &Case) -> Vec<LanguageFeature> {
    crate::feature::enabled_features()
        .filter(|f| !case.config.features.contains(f))
        .collect()
}

pub fn recorded_gate_error_for_a_feature_bigquery_has(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let is_a_standalone_type = case.mode == crate::analyzer::corpus::Mode::Type;
    if evaluation.actual != crate::analyzer::outcome::RESOLVED_SUCCESSFULLY || is_a_standalone_type
    {
        return None;
    }
    let (recorded, _) = split_position(&evaluation.expected);
    let recorded = recorded.strip_prefix("ERROR: ")?;
    let sentence = recorded.strip_prefix("Syntax error: ").unwrap_or(recorded);
    let feature = features_bigquery_has_that_the_case_left_off(case)
        .into_iter()
        .find(|f| {
            let info = f.info();
            info.is_analyzer_gate_error(recorded)
                || info
                    .gate_errors
                    .iter()
                    .any(|gate| sentence.starts_with(gate))
        })?;
    Some(format!(
        "the case left FEATURE_{} off, which BigQuery has on, and the recording is the error \
         upstream raises only without it — so the service never answers this case with an error \
         at all, and what the port met is that acceptance",
        feature.upstream_name(),
    ))
}

const SQL_FUNCTION_BODY: &str = "in SQL function body";
const NON_AGGREGATE_SQL_FUNCTION_BODY: &str = "in SQL function body for non-AGGREGATE function";

pub fn recorded_body_clause_under_a_feature_bigquery_has(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if !features_bigquery_has_that_the_case_left_off(case)
        .contains(&LanguageFeature::CreateAggregateFunction)
    {
        return None;
    }
    let rewritten = evaluation
        .expected
        .replace(SQL_FUNCTION_BODY, NON_AGGREGATE_SQL_FUNCTION_BODY);
    (rewritten != evaluation.expected && rewritten == evaluation.actual).then(|| {
        "the case left FEATURE_CREATE_AGGREGATE_FUNCTION off, which BigQuery has on, and the \
         recording names the function body's clause in the spelling upstream uses only without \
         it — the service answers this sentence with `for non-AGGREGATE function` appended, \
         which is what the port met"
            .to_string()
    })
}

const GRAPH_PATH_CONCATENATION: &str = "\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n";

/// BigQuery verified (2026-12-09): `SELECT ["abc"] || [2]` lists, after upstream's three `||`
/// signatures, `Signature: GRAPH_PATH || ([GRAPH_PATH, ...])` and `Argument 1: expected
/// GRAPH_PATH, found ARRAY<STRING> [at 1:8]`. Upstream registers that signature only under
/// FEATURE_SQL_GRAPH_PATH_TYPE (builtin_function_internal_3.cc:1169-1175).
pub fn recorded_concat_listing_without_graph_paths(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if !features_bigquery_has_that_the_case_left_off(case)
        .contains(&LanguageFeature::SqlGraphPathType)
    {
        return None;
    }
    let (actual, at) = split_position(&evaluation.actual);
    let (listing, mismatch) = actual.split_once(GRAPH_PATH_CONCATENATION)?;
    let only_the_mismatch = mismatch.lines().all(|line| line.starts_with("    "));
    (only_the_mismatch && (listing, at) == split_position(&evaluation.expected)).then(|| {
        "the case left FEATURE_SQL_GRAPH_PATH_TYPE off, which BigQuery has on, and the recording \
         lists `||`'s signatures without the GRAPH_PATH one upstream registers only with it — \
         the service lists it last, which is what the port met"
            .to_string()
    })
}

const RESERVED_BY_THE_DRIVER_ONLY: [&str; 1] = ["align"];

pub fn is_an_override(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::ConfigurationBigQueryLacks
            | Reason::FeatureOffBigQueryHasIt
            | Reason::FeatureOnBigQueryLacksIt
            | Reason::ProductModeInternal
    )
}

pub fn is_a_comparison(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::SharedColumnIdSequence
            | Reason::WrongTree
            | Reason::NoTree
            | Reason::NoError
            | Reason::WrongErrorMessage
            | Reason::WrongErrorPosition
            | Reason::WrongError
    )
}

#[test]
fn the_reserved_keyword_rule_fires_on_the_operator_and_not_on_a_lookalike() {
    let fires = |sql: &str| {
        reserved_keyword_bigquery_lacks(&case_for(
            sql,
            Expected::Tree("QueryStmt".to_string()),
            ProductMode::External,
        ))
        .is_some()
    };

    assert!(fires(
        "SELECT * FROM TimeseriesTable ALIGN (\n  PERIOD INTERVAL 1 MINUTE\n)"
    ));
    assert!(
        fires("select * from t align (period interval 1 minute)"),
        "the corpus writes the operator in both cases",
    );
    assert!(
        !fires("select realigned from t"),
        "`uses_word` bounds the match on both sides, and a substring match would excuse a case \
         whose recording BigQuery *does* reproduce — the expensive direction, since the row \
         would leave the denominator",
    );
    assert!(!fires("select align_me from t"));
    assert!(!fires("select alignment.x from t"));
    assert!(
        !fires("select * from TimeseriesTable"),
        "the rule is the reason a case is out of reach, so a case that never writes the \
         keyword must reach its own comparison",
    );

    assert!(
        fires("select 1 -- ALIGN\n"),
        "the rule is deliberately textual, so a mention in a comment or a string literal fires \
         too. That leniency is bounded by measurement rather than by parsing: \
         `every_case_the_reserved_keyword_rule_fires_on_is_an_align_operator_case` holds the \
         whole corpus to the two files whose cases really do use the operator, and would fail \
         the day a third file merely mentions it",
    );

    assert_eq!(
        RESERVED_BY_THE_DRIVER_ONLY,
        ["align"],
        "one word, and adding a second is a claim about the live service: that BigQuery does \
         not reserve it. The parser tier asks a different question of the same corpus axis — \
         `parser::applicability` compares each case's own `reserved_keyword` directive with \
         `bigquerysql::dialect::reserves_keyword` — which this tier cannot do, the analyzer \
         corpus having no per-case directive to read",
    );
}

#[test]
fn every_case_the_reserved_keyword_rule_fires_on_is_an_align_operator_case() {
    let cases = crate::analyzer::corpus::read(&crate::analyzer::testdata_dir());
    let files: std::collections::BTreeSet<&str> = cases
        .iter()
        .filter(|case| reserved_keyword_bigquery_lacks(case).is_some())
        .map(|case| case.file.as_str())
        .collect();
    assert_eq!(
        files.into_iter().collect::<Vec<_>>(),
        ["align_operator.test", "pipe_align_operator.test"],
        "these cases are written `ignored`, which takes them out of the denominator, so what \
         the rule reaches is worth pinning by name. A third file here means either a new ALIGN \
         corpus file — fine, re-pin — or the textual match catching a mention that is not the \
         operator, which would silently shrink the population the score is over",
    );
}

#[test]
fn the_corpus_default_configuration_is_not_bigquerys() {
    let case_default = crate::analyzer::corpus::Config::default();
    assert!(
        case_default.features.iter().any(|f| !f.enabled()),
        "language_features=MAXIMUM was expected to enable something BigQuery lacks",
    );
}

#[cfg(test)]
fn case_for(sql: &str, expected: Expected, mode: ProductMode) -> Case {
    let config = crate::analyzer::corpus::Config {
        product_mode: mode,
        ..Default::default()
    };
    Case {
        config,
        ..Case::statement("test", sql, Some(expected))
    }
}

#[cfg(test)]
fn evaluation_of(expected: &Expected, actual: &str) -> Evaluation {
    Evaluation {
        reason: Some(Reason::NoTree),
        expected: expected.text().to_owned(),
        actual: actual.to_string(),
    }
}

/// Our answers each measured refusal is pinned by, written out rather than derived from
/// `MEASURED_REFUSALS` so that a row cannot widen without a probe going red: `+` fires and
/// `-` does not, over a recorded `QueryStmt` tree (`T`), a `CreatePropertyGraphStmt` tree
/// (`G`), another tree (`C`), a recorded error at 1:8 (`E`) or at 5:21 (`L`), upstream's
/// graph-wide dynamic-label refusal at 2:14 (`D`), the pipe WITH gate (`W`), an inner
/// recursive reference (`R`), a tree with a set operation beneath a privacy aggregation
/// (`P`), one with privacy aggregations beneath a set operation (`S`) or one with neither
/// beneath the other (`A`).
#[cfg(test)]
const MEASURED_REFUSAL_PROBES: &[&str] = &[
    "+E ERROR: CREATE APPROX VIEW is not supported",
    "-T ERROR: CREATE APPROX VIEW is not supported [at 1:1]",
    "-T ERROR: CREATE APPROX VIEW is not supported here",
    "+E ERROR: CREATE TEMP EXTERNAL TABLE is not supported [at 1:1]",
    "+T ERROR: CREATE TEMP PROCEDURE is not supported [at 2:3]",
    "-T ERROR: CREATE TEMP PROCEDURE is not supported",
    "-T ERROR: CREATE LOCALITY GROUP is not supported [at 1:1]",
    "+E ERROR: connection name \"c\" cannot be resolved: cannot determine project name or location.",
    "-T ERROR: connection name \"c\" cannot be resolved: cannot determine project name or location. [at 1:1]",
    "-T ERROR: connection name \"c\"d\" cannot be resolved: cannot determine project name or location.",
    "-T ERROR: connection name \"\" cannot be resolved: cannot determine project name or location.",
    "-T ERROR: connection name \"c\" cannot be resolved: no such connection",
    "+E ERROR: Unsupported target type INDEX in DROP statement [at 1:1]",
    "+T ERROR: Unsupported target type CONSTANT in DROP statement [at 1:1]",
    "+T ERROR: Unsupported target type DATABASE in DROP statement [at 3:5]",
    "+T ERROR: Unsupported target type SEQUENCE in DROP statement [at 1:1]",
    "+T ERROR: Unsupported target type APPROX VIEW in DROP statement [at 1:1]",
    "+T ERROR: Unsupported target type LIVE TABLE in DROP statement [at 1:1]",
    "+T ERROR: Unsupported target type PROPERTY GRAPH TYPE in DROP statement [at 1:1]",
    "-T ERROR: Unsupported target type SEQUENCE in DROP statement",
    "-T ERROR: Unsupported target type TABLE in DROP statement [at 1:1]",
    "+E ERROR: ANY TYPE parameter can only be used with procedure having OPTIONS(strict_mode=false): x [at 1:30]",
    "-T ERROR: ANY TYPE parameter can only be used with procedure having OPTIONS(strict_mode=false): x",
    "+E ERROR: ANY TYPE arguments are not supported for aggregate functions",
    "+T ERROR: User defined aggregate function does not support template argument",
    "-T ERROR: ANY TYPE arguments are not supported for aggregate functions [at 1:1]",
    "-T ERROR: ANY TYPE arguments are not supported for aggregate functions and more",
    "+T ERROR: Unsupported having modifier in the aggregate function count.",
    "+T ERROR: Unsupported having modifier in the aggregate function $count_star.",
    "+T ERROR: Unsupported having modifier in the aggregate function array_agg.",
    "+T ERROR: Unsupported having modifier in the aggregate function max.",
    "+T ERROR: Unsupported having modifier in the aggregate function string_agg.",
    "+T ERROR: WHERE clause not supported in ARRAY_AGG without IGNORE NULLS behavior",
    "-E ERROR: Unsupported having modifier in the aggregate function count.",
    "-T ERROR: Unsupported having modifier in the aggregate function count. [at 1:8]",
    "-T ERROR: Unsupported having modifier in the aggregate function any_value.",
    "-T ERROR: WHERE clause not supported in ARRAY_AGG without IGNORE NULLS behavior. Extra.",
    "+T ERROR: Unsupported sampling method RESERVOIR for TABLESAMPLE.",
    "+T ERROR: Unsupported sampling method BERNOULLI for TABLESAMPLE.",
    "+T ERROR: Unsupported sampling method RANDOM1 for TABLESAMPLE.",
    "+T ERROR: Unsupported sampling method SOME_RANDOM for TABLESAMPLE.",
    "+T ERROR: Units for SYSTEM sampling must be PERCENT.",
    "+T ERROR: REPEATABLE clause is unsupported.",
    "+T ERROR: WITH WEIGHT is unsupported with TABLESAMPLE.",
    "+T ERROR: TABLESAMPLE SYSTEM can only be applied directly to base tables.",
    "-E ERROR: REPEATABLE clause is unsupported.",
    "-T ERROR: REPEATABLE clause is unsupported. [at 1:8]",
    "-T ERROR: REPEATABLE clause is unsupported in this query.",
    "-T ERROR: Unsupported sampling method SYSTEM for TABLESAMPLE.",
    "+T ERROR: WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
    "+T ERROR: Only UNION ALL is supported for WITH RECURSIVE.",
    "+T ERROR: WITH is not allowed inside WITH RECURSIVE.",
    "-E ERROR: Only UNION ALL is supported for WITH RECURSIVE.",
    "-T ERROR: Only UNION ALL is supported for WITH RECURSIVE. [at 1:8]",
    "-T ERROR: Only UNION DISTINCT is supported for WITH RECURSIVE.",
    "+T ERROR: Collation 'binary' in collate function is not supported.",
    "+T ERROR: Collation 'en-us' in collate function is not supported.",
    "+T ERROR: Collation 'und:binary' in collate function is not supported.",
    "+T ERROR: Collation 'binary' is unsupported.",
    "+T ERROR: Collation 'und:cs' is unsupported.",
    "+T ERROR: Collation 'unicode:ci' is unsupported.",
    "-E ERROR: Collation 'binary' is unsupported.",
    "-T ERROR: Collation 'binary' is unsupported. [at 1:8]",
    "-T ERROR: Collation 'und:ci' is unsupported.",
    "-T ERROR: Collation 'unicode:ci' in collate function is not supported.",
    "+T ERROR: Parameterized types are not allowed in CAST expressions.",
    "-E ERROR: Parameterized types are not allowed in CAST expressions.",
    "-T ERROR: Parameterized types are not allowed in CAST expressions. [at 1:8]",
    "-T ERROR: Parameterized types are not allowed in CAST expressions. Extra sentence.",
    "+T ERROR: Struct constructors are not supported within group by keys of type STRUCT.",
    "-E ERROR: Struct constructors are not supported within group by keys of type STRUCT.",
    "-T ERROR: Struct constructors are not supported within group by keys of type STRUCT. [at 1:8]",
    "-T ERROR: Struct constructors are not supported within group by keys of type ARRAY.",
    "+E ERROR: Language \"python\" is unsupported",
    "+T ERROR: CREATE AGGREGATE FUNCTION with language js is not supported",
    "-T ERROR: Language \"python\" is unsupported [at 1:1]",
    "-T ERROR: Language \"python\" is unsupported here",
    "+E ERROR: Only 'js' or 'python' is supported as the 'language' for CREATE [TEMP] FUNCTION.",
    "+T ERROR: CREATE TEMP FUNCTION with language \"python\" is not supported",
    "-T ERROR: CREATE TEMP FUNCTION with language \"python\" is not supported [at 1:1]",
    "+E ERROR: Illegal field name: field 2 has no name",
    "-T ERROR: Illegal field name: field 2 has no name [at 1:1]",
    "+E ERROR: Field x: STRING(2) has maximum length 2 but got a value with length 3",
    "-T ERROR: Field x: STRING(2) has maximum length 2 but got a value with length 3 [at 1:1]",
    "-T ERROR: Field a has type BYTES, which is not supported for clustering.",
    "+T ERROR: Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: kappa",
    "+T ERROR: Differential Privacy Epsilon option must be a FLOAT64 literal.",
    "+T ERROR: Differential Privacy Epsilon option must be non-null and > 0.",
    "-E ERROR: Unsupported option for SELECT WITH DIFFERENTIAL_PRIVACY: kappa",
    "-T ERROR: Differential Privacy Epsilon option must be a FLOAT64 literal. [at 1:8]",
    "+T ERROR: Epsilon must be finite and positive, but is inf",
    "+T ERROR: Delta must be finite, positive, and no greater than 1 but is 2",
    "+T ERROR: Anonymization option kappa must be an integer between 1 and 82000",
    "+T ERROR: Differential privacy option EPSILON must be set and non-NULL.",
    "+T ERROR: Differential privacy option DELTA must be set and non-NULL.",
    "-E ERROR: Differential privacy option DELTA must be set and non-NULL.",
    "-T ERROR: Epsilon must be finite and positive, but is inf [at 1:8]",
    "+E ERROR: CREATE VIEW with PUBLIC or PRIVATE modifiers is not supported [at 1:1]",
    "-T ERROR: CREATE VIEW with PUBLIC or PRIVATE modifiers is not supported",
    "-T ERROR: CREATE VIEW with PUBLIC or PRIVATE modifiers is only supported inside modules [at 1:1]",
    "+E ERROR: Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, AGGREGATION_THRESHOLD but got: anonymization [at 1:8]",
    "-T ERROR: Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, AGGREGATION_THRESHOLD but got: anonymization",
    "-T ERROR: While resolving: Invalid identifier after SELECT WITH; expected DIFFERENTIAL_PRIVACY, AGGREGATION_THRESHOLD but got: x [at 1:8]",
    "+E ERROR: ALTER TABLE with constraint changes does not support IF EXISTS clause [at 1:1]",
    "+T ERROR: ALTER TABLE with schema changes does not support IF EXISTS clause [at 1:1]",
    "-T ERROR: ALTER TABLE with schema changes does not support IF EXISTS clause [at 1:2]",
    "-T ERROR: ALTER TABLE with schema changes does not support IF EXISTS clause",
    "+E ERROR: ALTER TABLE supports only one SET OPTIONS action",
    "+T ERROR: ALTER VIEW supports only one SET OPTIONS action",
    "+T ERROR: ALTER MATERIALIZED_VIEW supports only one SET OPTIONS action",
    "+T ERROR: ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action",
    "+T ERROR: ALTER EXTERNAL SCHEMA supports only one SET OPTIONS action",
    "+T ERROR: ALTER MODEL supports only one SET OPTIONS action",
    "+T ERROR: ALTER CONNECTION supports only one SET OPTIONS() clause, which can contain multiple option assignments",
    "+T ERROR: ALTER TABLE does not support mixing SET OPTIONS and RENAME TO actions",
    "-T ERROR: ALTER VIEW supports only one SET OPTIONS action [at 1:1]",
    "-T ERROR: ALTER MATERIALIZED VIEW supports only one SET OPTIONS action",
    "-T ERROR: ALTER TABLE does not support mixing SET OPTIONS and RENAME TO actions [at 1:1]",
    "-T ERROR: ALTER TABLE does not support IF EXISTS actions",
    "+E ERROR: object_type is required, but missing [at 1:7]",
    "+T ERROR: Invalid object type for GRANT: FOO [at 1:7]",
    "-T ERROR: object_type is required, but missing",
    "+E ERROR: EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
    "+T ERROR: INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
    "-P ERROR: EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
    "-P ERROR: INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
    "+S ERROR: EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported.",
    "+A ERROR: INTERSECT ALL is not supported. Only INTERSECT DISTINCT is supported.",
    "-T ERROR: EXCEPT ALL is not supported. Only EXCEPT DISTINCT is supported. [at 1:10]",
    "+T ERROR: Measure type rewriter expects argument to AGG function to be a direct column reference or a struct field access resolving to measure, or a row field access resolving to measure",
    "-T ERROR: Measure type rewriter expects argument to AGG function to be a direct column reference",
    "+T ERROR: Measure type rewriter does not support aggregating measures in a MATCH_RECOGNIZE scan",
    "+T ERROR: Measure type rewriter does not support WITH expressions emitting a measure type",
    "-T ERROR: Measure type rewriter does not support WITH expressions emitting a measure type [at 3:5]",
    "-E ERROR: Measure type rewriter does not support WITH expressions emitting a measure type",
    "+C ERROR: Measure type rewriter does not support WITH scans emitting duplicate measure columns",
    "+T ERROR: Measure type rewriter does not support scalar subqueries that emit measure columns",
    "-T ERROR: Measure type rewriter does not support LATERAL joins that emit measure columns",
    "+E ERROR: SIMPLE path mode not supported",
    "-T ERROR: SIMPLE path mode not supported [at 1:30]",
    "+E ERROR: Unsupported INSERT statement mode.",
    "+T ERROR: Unsupported INSERT statement.",
    "+T ERROR: Unsupported DELETE statement.",
    "+T ERROR: Unsupported UPDATE statement.",
    "-T ERROR: Unsupported DELETE statement. [at 1:1]",
    "-T ERROR: Unsupported DELETE statement. Extra sentence.",
    "-T ERROR: Unsupported MERGE statement.",
    "+E ERROR: TRUNCATE TABLE with WHERE clause is not supported. [at 1:1]",
    "-T ERROR: TRUNCATE TABLE with WHERE clause is not supported. [at 1:26]",
    "-T ERROR: TRUNCATE TABLE with WHERE clause is not supported.",
    "+E ERROR: Enforcement of primary keys is not supported",
    "+T ERROR: Enforcement of foreign keys is not supported yet",
    "-T ERROR: Enforcement of foreign keys is not supported",
    "-T ERROR: Enforcement of primary keys is not supported [at 1:1]",
    "+T ERROR: Invalid cast from GEOGRAPHY to JSON [at 1:13]",
    "+T ERROR: Invalid cast from ARRAY<GEOGRAPHY> to JSON [at 1:13]",
    "+T ERROR: Invalid cast from STRUCT<geo GEOGRAPHY> to JSON [at 1:13]",
    "-C ERROR: Invalid cast from GEOGRAPHY to JSON [at 1:13]",
    "-E ERROR: Invalid cast from GEOGRAPHY to JSON [at 1:13]",
    "-T ERROR: Invalid cast from GEOGRAPHY to JSON [at 1:14]",
    "-T ERROR: Invalid cast from GEOGRAPHY to STRING [at 1:13]",
    "+E ERROR: Entries in the CLUSTER BY clause must be column names",
    "+T ERROR: In the CLUSTER BY list, _partitiondate is not a regular column. Clustering by pseudo-columns is not supported",
    "+T ERROR: Use of INTERVAL type as a CLUSTER BY column is not supported",
    "+T ERROR: CLUSTER BY columns may only have simple types, but column a has type ARRAY<INT64>",
    "+T ERROR: Field can only appear once in clustering fields. Invalid field: a.",
    "+T ERROR: Same column cannot be used multiple times as clustering column: 'a'",
    "+T ERROR: PARTITION BY expression must be DATE(<timestamp_column>), a DATE column",
    "+T ERROR: Only a single PARTITION BY expression is supported but found 2",
    "-T ERROR: Entries in the CLUSTER BY clause must be column names [at 1:7]",
    "-T ERROR: Entries in the CLUSTER BY clause must be column names or paths",
    "-T ERROR: PARTITION BY expression must be groupable, but type is ARRAY [at 4:46]",
    "-T ERROR: 5 clustering fields specified, exceeding the limit of 4.",
    "-T Unsupported: Enforcement of primary keys is not supported",
    "+G ERROR: Inlined edge definition is not supported [at 5:5]",
    "+G ERROR: Dynamic label is not supported [at 5:21]",
    "+L ERROR: Dynamic label is not supported [at 5:21]",
    "+L ERROR: Dynamic properties are not supported [at 4:26]",
    "+L ERROR: Inlined edge definition is not supported [at 5:5]",
    "+D ERROR: Dynamic label is not supported [at 5:21]",
    "-G ERROR: Inlined edge definition is not supported",
    "-T ERROR: Dynamic label is not supported [at 5:21]",
    "-C ERROR: Dynamic label is not supported [at 5:21]",
    "-G ERROR: Dynamic label is not supported on inlined edges [at 8:22]",
    "-G ERROR: Dynamic properties are not supported on inlined edges [at 9:27]",
    "-E ERROR: Dynamic properties are not supported [at 4:26]",
    "-E ERROR: Inlined edge definition is not supported [at 5:5]",
    "-L ERROR: Dynamic label is not supported [at 5:22]",
    "-L ERROR: Inlined edge definition is not supported [at 6:1]",
    "-L ERROR: Dynamic label is not supported",
    "-D ERROR: Dynamic properties are not supported [at 4:26]",
    "-D ERROR: Inlined edge definition is not supported [at 5:5]",
    "+T ERROR: WITH RECURSIVE is not supported in pipe syntax.",
    "+W ERROR: WITH RECURSIVE is not supported in pipe syntax.",
    "-E ERROR: WITH RECURSIVE is not supported in pipe syntax.",
    "-C ERROR: WITH RECURSIVE is not supported in pipe syntax.",
    "-T ERROR: WITH RECURSIVE is not supported in pipe syntax. [at 2:1]",
    "-T ERROR: WITH RECURSIVE is not supported in pipe syntax",
    "+R ERROR: WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
    "+E ERROR: WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
    "-W ERROR: WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
    "-R ERROR: WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements. [at 1:8]",
    "-R ERROR: WITH RECURSIVE is not supported in pipe syntax.",
];

#[test]
fn each_measured_refusal_fires_on_its_probes_and_on_none_of_their_near_misses() {
    let recording = |code: char| match code {
        'T' => Expected::Tree("QueryStmt\n+-query=".to_string()),
        'C' => Expected::Tree("CreateTableStmt\n+-name_path=t".to_string()),
        'G' => Expected::Tree("CreatePropertyGraphStmt\n+-name_path=g".to_string()),
        'L' => {
            Expected::error("ERROR: Duplicate column 'id' in the referenced column list [at 5:21]")
        }
        'D' => Expected::error(
            "ERROR: Cannot define more than one node table when using dynamic labels [at 2:14]",
        ),
        'E' => Expected::error("ERROR: Unrecognized name: missing [at 1:8]"),
        'W' => Expected::error("ERROR: Pipe WITH not supported [at 2:1]"),
        'R' => Expected::error(
            "ERROR: Table 't1' must not be recursively referenced from inside an inner recursive \
             query [at 5:43]",
        ),
        'P' => Expected::Tree(
            "QueryStmt\n+-query=\n  +-ProjectScan\n    +-input_scan=\n      \
             +-DifferentialPrivacyAggregateScan\n        +-input_scan=\n        \
             | +-SetOperationScan"
                .to_string(),
        ),
        'A' => Expected::Tree(
            "QueryStmt\n+-query=\n  +-ProjectScan\n    +-input_scan=\n      \
             +-DifferentialPrivacyAggregateScan\n        +-input_scan=\n        \
             | +-TableScan(table=SimpleTypesWithAnonymizationUid)"
                .to_string(),
        ),
        'S' => Expected::Tree(
            "QueryStmt\n+-query=\n  +-SetOperationScan\n    +-input_item_list=\n      \
             +-SetOperationItem\n        +-scan=\n          +-ProjectScan\n            \
             +-input_scan=\n              +-DifferentialPrivacyAggregateScan\n        \
             +-output_column_list=[$aggregate.count#1]\n      +-SetOperationItem\n        \
             +-scan=\n          +-SetOperationScan"
                .to_string(),
        ),
        other => panic!("no recording is coded {other:?}"),
    };
    let mut fired = Vec::new();
    for probe in MEASURED_REFUSAL_PROBES {
        let (code, ours) = probe.split_at(3);
        let mut code = code.chars();
        let (Some(sign), Some(recorded)) = (code.next(), code.next()) else {
            panic!("{probe}");
        };
        let evaluation = evaluation_of(&recording(recorded), ours);
        let answered = measured_refusal(&evaluation)
            .or_else(|| connection_name_bigquery_cannot_place(&evaluation));
        assert_eq!(answered.is_some(), sign == '+', "{probe}");
        if sign == '+' {
            fired.push(
                our_refusal_with_position(&evaluation)
                    .expect("an error")
                    .0
                    .to_owned(),
            );
        }
    }
    for refusal in MEASURED_REFUSALS {
        assert!(!refusal.evidence.is_empty());
        for parts in refusal.patterns {
            assert!(
                fired.iter().any(|ours| matches_pattern(parts, ours)),
                "{parts:?} has no probe it fires on",
            );
        }
    }
}

#[test]
fn absent_map_builtins_require_the_map_feature_and_an_exact_missing_name() {
    let recorded = Expected::Tree("QueryStmt\n".to_owned());
    let mut case = case_for(
        "SELECT MAP_FROM_ARRAY([(1, 'a')])",
        recorded.clone(),
        ProductMode::External,
    );
    case.config.features.insert(LanguageFeature::MapType);
    let fires = |case: &Case, actual: &str| {
        gate_error_for_a_feature_bigquery_lacks(case, &evaluation_of(&recorded, actual)).is_some()
    };
    for actual in [
        "ERROR: Function not found: MAP_FROM_ARRAY [at 1:8]",
        "ERROR: Function not found: map_from_array [at 1:8]",
    ] {
        assert!(fires(&case, actual), "{actual}");
    }
    for actual in [
        "ERROR: Function not found: MAP_FROM_ARRAY",
        "ERROR: Function not found: MAP_FROM_ARRAY_CUSTOM [at 1:8]",
        "ERROR: Function not found: ARRAY_LENGTH [at 1:8]",
        "ERROR: Unrecognized name: missing [at 1:24]",
        "ERROR: No matching signature for function MAP_FROM_ARRAY [at 1:8]",
    ] {
        assert!(!fires(&case, actual), "{actual}");
    }
    case.config.features.remove(&LanguageFeature::MapType);
    assert!(!fires(
        &case,
        "ERROR: Function not found: MAP_FROM_ARRAY [at 1:8]"
    ));
}

#[test]
fn a_missing_name_matches_in_any_case_with_its_measured_suggestion_exactly() {
    let recorded = Expected::Tree("QueryStmt\n".to_owned());
    let fires = |features: &[LanguageFeature], actual: &str| {
        let case = case_with_only(features, recorded.clone());
        missing_name_of_a_feature_bigquery_lacks(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    let lambda = [LanguageFeature::InlineLambdaArgument];
    for actual in [
        "ERROR: Function not found: apply [at 1:8]",
        "ERROR: Function not found: APPLY [at 2:14]",
        "ERROR: Function not found: Array_Filter [at 1:8]",
    ] {
        assert!(fires(&lambda, actual), "{actual}");
        assert!(!fires(&[], actual), "{actual} without the feature");
    }
    for actual in [
        "ERROR: Function not found: apply",
        "ERROR: Function not found: apply; Did you mean upper? [at 1:8]",
        "ERROR: Function not found: applyx [at 1:8]",
        "ERROR: Function not found: SAFE.apply [at 1:8]",
        "ERROR: Table-valued function not found: apply [at 1:15]",
        "ERROR: No matching signature for function APPLY [at 1:8]",
        "ERROR: Lambda is not supported [at 1:14]",
    ] {
        assert!(!fires(&lambda, actual), "{actual}");
    }
    let find = [LanguageFeature::ArrayFindFunctions];
    for actual in [
        "ERROR: Function not found: array_find; Did you mean array_first? [at 1:8]",
        "ERROR: Function not found: ARRAY_FIND; Did you mean SAFE.array_first? [at 1:8]",
    ] {
        assert!(fires(&find, actual), "{actual}");
    }
    for actual in [
        "ERROR: Function not found: ARRAY_FIND [at 1:8]",
        "ERROR: Function not found: ARRAY_FIND; Did you mean array_min? [at 1:8]",
    ] {
        assert!(!fires(&find, actual), "{actual}");
    }
    assert!(
        !fires(
            &[LanguageFeature::ArrayAggregationFunctions],
            "ERROR: Function not found: ARRAY_MIN [at 1:8]"
        ),
        "ARRAY_MIN is not registered behind ARRAY_AGGREGATION_FUNCTIONS",
    );
}

#[test]
fn a_missing_name_needs_the_recording_to_refuse_no_earlier_than_ours() {
    let lambda = [LanguageFeature::InlineLambdaArgument];
    let ours = "ERROR: Function not found: ARRAY_FILTER [at 2:8]";
    let fires = |recorded: Expected| {
        let case = case_with_only(&lambda, recorded.clone());
        missing_name_of_a_feature_bigquery_lacks(&case, &evaluation_of(&recorded, ours)).is_some()
    };
    assert!(fires(Expected::Tree("QueryStmt\n".to_owned())));
    for recorded in [
        "ERROR: Function ARRAY_FILTER does not support SAFE error mode [at 2:8]",
        "ERROR: Query parameter 'lambda' not found [at 2:21]",
        "ERROR: No matching signature for function ARRAY_FILTER\n  Argument types: INT64 [at 3:1]",
    ] {
        assert!(fires(Expected::error(recorded)), "{recorded}");
    }
    for recorded in [
        "ERROR: Unrecognized name: nosuch [at 2:7]",
        "ERROR: Unrecognized name: nosuch [at 1:30]",
        "ERROR: Statement not supported: QueryStatement",
    ] {
        assert!(!fires(Expected::error(recorded)), "{recorded}");
    }
}

#[test]
fn an_anon_aggregate_is_missing_unless_bigquery_refuses_its_model_first() {
    let recorded = Expected::Tree("CreateModelStmt\n".to_owned());
    let ours = "ERROR: Function not found: anon_count [at 2:8]";
    let fires = |sql: &str| {
        let case = Case {
            sql: sql.to_owned(),
            ..case_with_only(&[LanguageFeature::Anonymization], recorded.clone())
        };
        missing_name_of_a_feature_bigquery_lacks(&case, &evaluation_of(&recorded, ours)).is_some()
    };
    assert!(fires(
        "CREATE TABLE t AS\nSELECT anon_count(*) AS anon_count\nFROM KeyValue"
    ));
    assert!(
        fires(
            "CREATE MODEL m OPTIONS(model_type='linear_reg') AS\nSELECT anon_count(*) AS \
             label\nFROM KeyValue"
        ),
        "real_bigquery on 2026-11-07: `CREATE MODEL sq_scratch.fr2_never_model \
         OPTIONS(model_type='linear_reg') AS SELECT anon_count(*) AS label FROM (SELECT 1 AS x)` \
         answers `Function not found: anon_count at [1:84]`",
    );
    assert!(
        !fires("CREATE MODEL m AS\nSELECT anon_count(*) AS anon_count\nFROM KeyValue"),
        "real_bigquery on 2026-11-07: `CREATE MODEL sq_scratch.fr2_never_model AS SELECT nosuch \
         FROM (SELECT 1 AS x)` answers the unpositioned `training options cannot be empty` \
         before the query resolves",
    );
    for (sql, real_bigquery) in [
        (
            "CREATE MODEL m OPTIONS() AS\nSELECT anon_count(*) AS label\nFROM KeyValue",
            "`training options cannot be empty`",
        ),
        (
            "CREATE MODEL m OPTIONS(input_label_cols=['label']) AS\nSELECT anon_count(*) AS \
             label\nFROM KeyValue",
            "`Option MODEL_TYPE must be specified in the model training.`",
        ),
        (
            "CREATE MODEL m OPTIONS(model_type='nosuch') AS\nSELECT anon_count(*) AS label\nFROM \
             KeyValue",
            "`'nosuch' is not a valid value; failed to set 'model_type' in OPTIONS() at [1:49]`",
        ),
    ] {
        assert!(
            !fires(sql),
            "real_bigquery on 2026-11-08 answers the analogue over sq_scratch with \
             {real_bigquery} before the query resolves: {sql}",
        );
    }
}

#[test]
fn a_name_a_disable_feature_removes_is_missing_where_the_case_left_it_off() {
    let recorded = Expected::Tree("QueryStmt\n".to_owned());
    let fires = |features: &[LanguageFeature], actual: &str| {
        let case = case_with_only(features, recorded.clone());
        missing_name_of_a_feature_bigquery_has(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    let disabled = LanguageFeature::DisableArrayMinAndMax;
    assert!(
        disabled.enabled(),
        "BigQuery lacks ARRAY_MIN, so it runs with the feature on"
    );
    for actual in [
        "ERROR: Function not found: ARRAY_MIN [at 1:8]",
        "ERROR: Function not found: array_max [at 1:8]",
    ] {
        assert!(fires(&[], actual), "{actual}");
        assert!(
            !fires(&[disabled], actual),
            "{actual} recorded with the feature on"
        );
    }
    for actual in [
        "ERROR: Function not found: ARRAY_MIN; Did you mean array_agg? [at 1:8]",
        "ERROR: Function not found: ARRAY_SUM [at 1:8]",
        "ERROR: Function not found: ARRAY_MIN",
    ] {
        assert!(!fires(&[], actual), "{actual}");
    }
}

#[test]
fn absent_vector_type_and_builtins_require_their_feature_and_exact_refusal() {
    let recorded = Expected::Tree("QueryStmt\n".to_owned());
    let mut case = case_for(
        "SELECT ENCODE_VECTOR([1.0, 2.0])",
        recorded.clone(),
        ProductMode::External,
    );
    case.config.features.insert(LanguageFeature::VectorType);
    let fires = |case: &Case, actual: &str| {
        vector_configuration_bigquery_lacks(case, &evaluation_of(&recorded, actual)).is_some()
    };
    for sentence in [
        "Type not found: VECTOR",
        "Function not found: ENCODE_VECTOR",
        "Function not found: DECODE_VECTOR",
        "Function not found: VECTOR_DIMENSION_COUNT",
        "Function not found: VECTOR_ENCODING",
    ] {
        let actual = format!("ERROR: {sentence} [at 1:8]");
        assert!(fires(&case, &actual), "{sentence}");
        case.config.features.remove(&LanguageFeature::VectorType);
        assert!(!fires(&case, &actual), "{sentence}");
        case.config.features.insert(LanguageFeature::VectorType);
    }
    for actual in [
        "ERROR: Type not found: VECTOR",
        "ERROR: Function not found: ENCODE_VECTOR",
        "ERROR: Type not found: VECTOR_CUSTOM [at 1:8]",
        "ERROR: Type not found: catalog.VECTOR [at 1:8]",
        "ERROR: Function not found: ENCODE_VECTOR_CUSTOM [at 1:8]",
        "ERROR: Function not found: COSINE_DISTANCE [at 1:8]",
        "ERROR: Function not found: EUCLIDEAN_DISTANCE [at 1:8]",
        "ERROR: Function not found: VECTOR_SEARCH [at 1:8]",
        "ERROR: Unrecognized name: missing [at 1:22]",
        "ERROR: No matching signature for function ENCODE_VECTOR [at 1:8]",
    ] {
        assert!(!fires(&case, actual), "{actual}");
    }
}

#[test]
fn a_recorded_gate_error_is_excused_only_where_the_port_accepted() {
    let feature = LanguageFeature::AnalyticFunctions;
    assert!(
        feature.enabled(),
        "this test needs a feature BigQuery has on, whose off-branch sentence is recorded",
    );
    let recorded = format!(
        "ERROR: {} [at 1:8]",
        feature
            .info()
            .analyzer_gate_errors
            .first()
            .expect("ANALYTIC_FUNCTIONS carries the sentence its off branch raises"),
    );
    let expected = Expected::error(recorded);
    let fires = |left_off: bool, actual: &str| {
        let mut case = case_for(
            "select sum(x) over () from t",
            expected.clone(),
            ProductMode::External,
        );
        if left_off {
            case.config.features.remove(&feature);
        } else {
            case.config.features.insert(feature);
        }
        recorded_gate_error_for_a_feature_bigquery_has(&case, &evaluation_of(&expected, actual))
            .is_some()
    };

    assert!(
        fires(true, crate::analyzer::outcome::RESOLVED_SUCCESSFULLY),
        "the case left a feature BigQuery has off, upstream recorded its off-branch error, and \
         the port accepted — which is what BigQuery does with the feature on",
    );
    assert!(
        !fires(false, crate::analyzer::outcome::RESOLVED_SUCCESSFULLY),
        "a case that enabled the feature is recorded under BigQuery's own configuration, so its \
         recording is BigQuery's to reproduce and nothing is excused",
    );
    assert!(
        !fires(true, "ERROR: Unrecognized name: x [at 1:12]"),
        "the recording being wrong for BigQuery does not make an unrelated sentence of ours \
         right: only acceptance is met here, so any error we raise leaves the case failing",
    );
}

#[test]
fn a_recorded_gate_error_of_a_standalone_type_is_left_to_the_type_configuration_rule() {
    let recorded = Expected::error("ERROR: Type not found: time [at 1:1]");
    let mut case = Case {
        sql: "time".to_string(),
        ..case_with_only(&[], recorded.clone())
    };
    let accepted = evaluation_of(&recorded, crate::analyzer::outcome::RESOLVED_SUCCESSFULLY);
    assert!(recorded_gate_error_for_a_feature_bigquery_has(&case, &accepted).is_some());
    case.mode = crate::analyzer::corpus::Mode::Type;
    assert!(
        recorded_gate_error_for_a_feature_bigquery_has(&case, &accepted).is_none(),
        "a standalone type has no BigQuery query surface to accept it, so \
         type_configuration::recorded_type_gate_bigquery_does_not_expose ignores it instead",
    );
    assert!(
        crate::analyzer::type_configuration::recorded_type_gate_bigquery_does_not_expose(&case)
            .is_some(),
    );
}

#[test]
fn an_error_only_a_lacking_feature_raises_is_excused_only_where_the_port_accepted() {
    let feature = LanguageFeature::EnforceConditionalEvaluation;
    assert!(
        !feature.enabled(),
        "this test needs a feature BigQuery lacks, whose on-branch sentence is recorded",
    );
    let recorded = format!(
        "ERROR: {} [at 2:33]",
        feature
            .info()
            .analyzer_errors_it_raises
            .first()
            .expect("ENFORCE_CONDITIONAL_EVALUATION carries the sentence its on branch raises"),
    );
    let expected = Expected::error(recorded);
    let fires = |turned_on: bool, actual: &str| {
        let mut case = case_for(
            "select * from t match_recognize(order by x measures 1 as m pattern (a) define a as true)",
            expected.clone(),
            ProductMode::External,
        );
        if turned_on {
            case.config.features.insert(feature);
        } else {
            case.config.features.remove(&feature);
        }
        recorded_error_of_a_feature_bigquery_lacks(&case, &evaluation_of(&expected, actual))
            .is_some()
    };

    assert!(
        fires(true, crate::analyzer::outcome::RESOLVED_SUCCESSFULLY),
        "the case turned on a feature BigQuery lacks, upstream recorded its on-branch error, and \
         the port accepted — which is what BigQuery does without the feature",
    );
    assert!(
        !fires(false, crate::analyzer::outcome::RESOLVED_SUCCESSFULLY),
        "a recording taken with the feature off is BigQuery's own configuration, so nothing \
         is excused",
    );
    assert!(
        !fires(true, "ERROR: Unrecognized name: x [at 1:12]"),
        "only acceptance is what BigQuery answers here, so any error we raise leaves the case \
         failing",
    );
}

#[test]
fn the_missing_type_name_witness_reads_our_own_answer() {
    let tree = Expected::Tree("QueryStmt".to_string());
    let fires = |actual: &str, mode: ProductMode| {
        let case = case_for("select cast(1 as int32)", tree.clone(), mode);
        product_mode_bigquery_lacks(&case, &evaluation_of(&tree, actual)).is_some()
    };

    assert!(fires(
        "ERROR: Type not found: int32 [at 1:18]",
        ProductMode::Internal
    ));
    assert!(fires(
        "ERROR: Type not found: INT32 [at 1:18]",
        ProductMode::Internal
    ));
    assert!(!fires(
        "ERROR: Type not found: int32 [at 1:18]",
        ProductMode::External
    ));
    assert!(!fires(
        "ERROR: Type not found: foo [at 1:18]",
        ProductMode::Internal
    ));
    assert!(!fires(
        "ERROR: Type not found: UUID [at 1:18]",
        ProductMode::Internal
    ));
    assert!(!fires(
        "ERROR: Invalid cast from INT64 to int32 [at 1:8]",
        ProductMode::Internal
    ));
}

#[test]
fn an_integer_literal_above_int64_max_is_excused_unless_the_recording_refuses_earlier() {
    let tree = Expected::Tree("QueryStmt".to_string());
    let later = Expected::error("ERROR: Invalid integer literal: -9223372036854775809 [at 1:29]");
    let earlier = Expected::error("ERROR: No matching signature for operator + [at 1:8]");
    let fires = |expected: &Expected, actual: &str, mode: ProductMode| {
        let case = case_for("SELECT 9223372036854775808", expected.clone(), mode);
        product_mode_bigquery_lacks(&case, &evaluation_of(expected, actual)).is_some()
    };
    let ours = "ERROR: Invalid integer literal: 9223372036854775808 [at 1:12]";

    assert!(fires(&tree, ours, ProductMode::Internal));
    assert!(fires(&later, ours, ProductMode::Internal));
    assert!(fires(
        &tree,
        "ERROR: Invalid integer literal: 18446744073709551615 [at 1:12]",
        ProductMode::Internal,
    ));
    assert!(!fires(&earlier, ours, ProductMode::Internal));
    assert!(!fires(&tree, ours, ProductMode::External));
    assert!(!fires(
        &tree,
        "ERROR: Invalid integer literal: 9223372036854775807 [at 1:12]",
        ProductMode::Internal,
    ));
    assert!(!fires(
        &tree,
        "ERROR: Invalid integer literal: 18446744073709551616 [at 1:12]",
        ProductMode::Internal,
    ));
    assert!(!fires(
        &tree,
        "ERROR: Invalid integer literal: 9223372036854775808",
        ProductMode::Internal,
    ));
}

#[test]
fn an_integer_literal_a_unary_minus_negates_is_never_excused() {
    let tree = Expected::Tree("QueryStmt".to_string());
    let fires = |sql: &str, actual: &str| {
        let case = case_for(sql, tree.clone(), ProductMode::Internal);
        product_mode_bigquery_lacks(&case, &evaluation_of(&tree, actual)).is_some()
    };

    assert!(!fires(
        "SELECT -9223372036854775808",
        "ERROR: Invalid integer literal: 9223372036854775808 [at 1:9]",
    ));
    assert!(
        !fires(
            "SELECT - /* c */ 9223372036854775808",
            "ERROR: Invalid integer literal: 9223372036854775808 [at 1:18]",
        ),
        "real_bigquery on 2026-11-08: `SELECT - 9223372036854775808` is accepted",
    );
    assert!(
        !fires(
            "SELECT -0x8000000000000000",
            "ERROR: Invalid hex integer literal: 0x8000000000000000 [at 1:9]",
        ),
        "real_bigquery on 2026-11-08: `SELECT -0x8000000000000000` is accepted",
    );
    assert!(
        fires(
            "SELECT -(9223372036854775808)",
            "ERROR: Invalid integer literal: 9223372036854775808 [at 1:10]",
        ),
        "real_bigquery on 2026-11-08: `SELECT -(9223372036854775808)` answers `Invalid integer \
         literal: 9223372036854775808 at [1:10]`",
    );
    assert!(fires(
        "SELECT 0x8000000000000000, -0x8000000000000000",
        "ERROR: Invalid hex integer literal: 0x8000000000000000 [at 1:8]",
    ));
    assert!(
        fires(
            "SELECT 1, -1, 0xFFFFFFFFFFFFFFFF",
            "ERROR: Invalid hex integer literal: 0xFFFFFFFFFFFFFFFF [at 1:15]",
        ),
        "real_bigquery on 2026-11-08: `SELECT 0xFFFFFFFFFFFFFFFF` answers `Invalid hex integer \
         literal: 0xFFFFFFFFFFFFFFFF at [1:8]`",
    );
    assert!(!fires(
        "SELECT 0x7FFFFFFFFFFFFFFF",
        "ERROR: Invalid hex integer literal: 0x7FFFFFFFFFFFFFFF [at 1:8]",
    ));
}

#[test]
fn the_type_spelling_witness_needs_equality_and_an_error_expectation() {
    let error = |line: &str| Expected::Error {
        line: line.to_string(),
        message: line.split(" [at ").next().unwrap_or(line).to_string(),
        position: None,
    };

    let recorded = error("ERROR: Invalid cast from DOUBLE to TIMESTAMP [at 1:13]");
    let case = case_for(
        "select cast(1.5 as TIMESTAMP)",
        recorded.clone(),
        ProductMode::Internal,
    );
    assert!(
        product_mode_bigquery_lacks(
            &case,
            &evaluation_of(
                &recorded,
                "ERROR: Invalid cast from FLOAT64 to TIMESTAMP [at 1:13]"
            ),
        )
        .is_some()
    );

    assert!(
        product_mode_bigquery_lacks(
            &case,
            &evaluation_of(
                &recorded,
                "ERROR: Invalid cast from FLOAT64 to TIMESTAMP [at 1:99]"
            ),
        )
        .is_none()
    );
    assert!(
        product_mode_bigquery_lacks(&case, &evaluation_of(&recorded, "ERROR: something else"))
            .is_none()
    );

    let as_tree = Expected::Tree("Literal(type=DOUBLE)".to_string());
    let tree_case = case_for("select 1.0", as_tree.clone(), ProductMode::Internal);
    assert!(
        product_mode_bigquery_lacks(
            &tree_case,
            &evaluation_of(&as_tree, "Literal(type=FLOAT64)")
        )
        .is_none()
    );
}

#[test]
fn the_measure_output_hint_is_excused_only_as_the_one_sentence_upstream_appends() {
    let evaluation = |actual: &str, expected: &str| Evaluation {
        reason: Some(Reason::WrongErrorMessage),
        actual: actual.to_owned(),
        expected: expected.to_owned(),
    };
    let case = |sql: &str| case_for(sql, Expected::Tree(String::new()), ProductMode::External);
    let view = case("CREATE VIEW v AS\nSELECT measure_sum_price FROM MeasureTable_SingleKey");
    let ours = "ERROR: Returning expressions of type MEASURE is not allowed [at 2:1]";
    let recorded = "ERROR: Returning expressions of type MEASURE is not allowed. Use AGG to \
                    aggregate MEASURE types. [at 2:1]";
    assert!(measure_output_hint_bigquery_omits(&view, &evaluation(ours, recorded)).is_some());
    for sql in [
        "CREATE TEMP TABLE FUNCTION f()\nAS\nSELECT measure_sum_quantity FROM MeasureTable_SingleKey",
        "CREATE TEMPORARY TABLE FUNCTION f()\nAS\nSELECT measure_sum_quantity FROM MeasureTable_SingleKey",
    ] {
        assert!(
            measure_output_hint_bigquery_omits(&case(sql), &evaluation(ours, recorded)).is_none(),
            "BigQuery answers `CREATE TEMPORARY TABLE FUNCTION statements are not currently \
             supported.` for {sql}",
        );
    }
    for (actual, expected) in [
        (ours, ours),
        (recorded, recorded),
        (ours, &*recorded.replace("2:1", "1:1")),
        (
            &*ours.replace(" [at 2:1]", ""),
            &*recorded.replace(" [at 2:1]", ""),
        ),
        (
            "ERROR: Returning expressions of type GRAPH_ELEMENT is not allowed [at 2:1]",
            "ERROR: Returning expressions of type GRAPH_ELEMENT is not allowed. Use AGG to \
             aggregate MEASURE types. [at 2:1]",
        ),
    ] {
        assert!(
            measure_output_hint_bigquery_omits(&view, &evaluation(actual, expected)).is_none(),
            "{actual} / {expected}"
        );
    }
}

#[test]
fn the_keyset_witness_requires_both_exact_positioned_diagnostics() {
    let actual = "ERROR: First argument (key type) in function KEYS.NEW_KEYSET must be one of \
                  'AEAD_AES_GCM_256', 'DETERMINISTIC_AEAD_AES_SIV_CMAC_256', \
                  but is 'invalid key type' [at 1:8]";
    let expected = "ERROR: First argument (key type) in function KEYS.NEW_KEYSET must be one of \
                    'AEAD_AES_GCM_256', 'DETERMINISTIC_AEAD_AES_SIV_CMAC_256', 'FPE_FF1', \
                    but is 'invalid key type' [at 1:8]";
    let evaluation = Evaluation {
        reason: Some(Reason::WrongErrorMessage),
        actual: actual.to_owned(),
        expected: expected.to_owned(),
    };
    assert!(keyset_type_list_bigquery_lacks(&evaluation).is_some());
    for changed in [
        expected.to_owned(),
        actual.replace("1:8", "1:9"),
        actual.replace("invalid key type", "some other input"),
    ] {
        assert!(
            keyset_type_list_bigquery_lacks(&Evaluation {
                reason: evaluation.reason,
                actual: changed,
                expected: evaluation.expected.clone(),
            })
            .is_none()
        );
    }
    for changed in [actual.to_owned(), expected.replace("1:8", "1:9")] {
        assert!(
            keyset_type_list_bigquery_lacks(&Evaluation {
                reason: evaluation.reason,
                expected: changed,
                actual: evaluation.actual.clone(),
            })
            .is_none()
        );
    }
}

#[test]
fn the_unpivot_correlation_rule_requires_both_sentences_at_one_position() {
    let actual =
        "ERROR: Correlated column references in UNPIVOT IN clause is not allowed [at 2:61]";
    let expected =
        "ERROR: Correlated column references in UNPIVOT IN clause are not allowed [at 2:61]";
    let fires = |actual: &str, expected: &str| {
        unpivot_correlation_wording_bigquery_keeps(&Evaluation {
            reason: Some(Reason::WrongErrorMessage),
            actual: actual.to_owned(),
            expected: expected.to_owned(),
        })
        .is_some()
    };
    assert!(fires(actual, expected));
    for changed in [
        expected.to_owned(),
        actual.replace("2:61", "2:62"),
        actual.replace(" [at 2:61]", ""),
        actual.replace("UNPIVOT", "PIVOT"),
    ] {
        assert!(!fires(&changed, expected), "{changed}");
    }
    for changed in [
        actual.to_owned(),
        expected.replace("2:61", "2:62"),
        expected.replace(" [at 2:61]", ""),
    ] {
        assert!(!fires(actual, &changed), "{changed}");
    }
    assert!(!fires(
        &actual.replace(" [at 2:61]", ""),
        &expected.replace(" [at 2:61]", "")
    ));
}

#[test]
fn the_generic_object_type_rule_asks_the_front_ends_own_two_sets() {
    let tree = Expected::Tree("CreateEntityStmt".to_string());
    let fires = |actual: &str| generic_object_type_bigquery_lacks(&evaluation_of(&tree, actual));

    let told = fires("ERROR: SEMANTIC_MODEL is not a supported object type [at 1:8]")
        .expect("SEMANTIC_MODEL is in neither of the front end's two sets");
    assert!(told.contains("`SEMANTIC_MODEL`"), "{told}");
    assert!(
        fires("ERROR: CHILD_OF_REPLICA is not a supported nested object type [at 3:7]").is_some()
    );
    assert!(
        fires("ERROR: `CHILD_OF_REPLICA` is not a supported nested object type [at 3:7]").is_some(),
        "the nested sentence spells its name through `to_identifier_literal`, so a name needing \
         quotes arrives backticked and must still find its set",
    );
    assert!(
        fires("ERROR: SEMANTIC_MODEL is not a supported object type").is_none(),
        "the service positions it — it is the parser's own answer — so an unpositioned spelling \
         is a different layer",
    );

    for known in bigquerysql::dialect::GENERIC_ENTITY_TYPES {
        assert!(
            fires(&format!(
                "ERROR: {known} is not a supported object type [at 1:8]"
            ))
            .is_none(),
            "{known} is in BigQuery's own fixed set, so this port never raises the sentence over \
             it — and were the two sets ever to disagree, excusing the case would assert the \
             opposite of what the front end does",
        );
    }
    for known in bigquerysql::dialect::GENERIC_SUB_ENTITY_TYPES {
        assert!(
            fires(&format!(
                "ERROR: {known} is not a supported nested object type [at 1:8]"
            ))
            .is_none(),
            "{known} is in BigQuery's own fixed sub-entity set",
        );
    }
    assert!(
        generic_object_type_bigquery_lacks(&evaluation_of(
            &Expected::Error {
                line: "ERROR: SEMANTIC_MODEL is not a supported object type [at 1:8]".to_string(),
                message: "SEMANTIC_MODEL is not a supported object type".to_string(),
                position: Some("1:8".to_string()),
            },
            "CreateEntityStmt",
        ))
        .is_none(),
        "the rule reads our answer, never the recording",
    );
}

#[cfg(test)]
fn a_module_case(recorded: &str) -> Case {
    let expected = Expected::error(recorded);
    let mut case = case_for(
        "create public view v as select 1",
        expected,
        ProductMode::External,
    );
    case.config.statement_context_is_module = true;
    case
}

#[test]
fn the_module_refusal_rule_needs_the_context_the_recording_and_our_acceptance() {
    let fires = |recorded: &str, module: bool, actual: &str| {
        let mut case = a_module_case(recorded);
        case.config.statement_context_is_module = module;
        let expected = case.expected.clone().expect("a recorded error");
        recorded_module_context_refusal(&case, &evaluation_of(&expected, actual)).is_some()
    };
    let resolved = crate::analyzer::outcome::RESOLVED_SUCCESSFULLY;

    for recorded in [
        "ERROR: Statement not supported inside modules: CreateMaterializedViewStatement [at 1:1]",
        "ERROR: Modules do not support CREATE OR REPLACE for CREATE FUNCTION [at 1:1]",
        "ERROR: Modules do not support IF NOT EXISTS for CREATE TABLE FUNCTION [at 1:1]",
        "ERROR: CREATE VIEW requires the PUBLIC or PRIVATE modifier when used inside a module \
         [at 1:1]",
    ] {
        assert!(fires(recorded, true, resolved), "{recorded}");
        assert!(
            !fires(recorded, false, resolved),
            "{recorded} — a case not taken under CONTEXT_MODULE cannot be excused by the \
             context, whatever its recording happens to read",
        );
        assert!(
            !fires(recorded, true, "ERROR: Unrecognized name: k [at 1:12]"),
            "{recorded} — only acceptance is met here, so any error of ours leaves the case \
             failing",
        );
    }

    assert!(
        !fires("ERROR: Unrecognized name: k [at 1:12]", true, resolved),
        "a recording that is not one of upstream's module-only refusals is a real failure: \
         BigQuery raises `Unrecognized name` under every context, so our accepting it is wrong",
    );
    assert!(
        !fires(
            "ERROR: CREATE VIEW statement is not supported inside modules [at 1:1]",
            true,
            resolved,
        ),
        "an unlisted module-only sentence is not excused either — the list is what carries the \
         upstream citation, and widening it is a claim to argue rather than a substring to \
         stretch to",
    );
}

#[test]
fn every_listed_module_refusal_excuses_a_case() {
    let catalog = crate::reference::catalog::sample_catalog();
    let cases = crate::analyzer::corpus::read(&crate::analyzer::testdata_dir());
    let mut unused: Vec<&str> = Vec::new();
    for refusal in REFUSALS_UPSTREAM_RAISES_ONLY_INSIDE_A_MODULE {
        let reached = cases.iter().any(|case| {
            let evaluation = crate::analyzer::outcome::evaluate(case, &catalog, None);
            recorded_module_context_refusal(case, &evaluation)
                .is_some_and(|why| why.contains(refusal.upstream))
        });
        if !reached {
            unused.push(refusal.sentence);
        }
    }
    assert!(
        unused.is_empty(),
        "a row here excuses a corpus case or it claims nothing, and a row claiming nothing reads \
         as accounted-for debt while accounting for none. Nine further CONTEXT_MODULE guards \
         exist upstream and are deliberately unlisted for exactly this reason — every case \
         recording one is a statement this port refuses before it could accept, so listing them \
         would move nothing. Delete these, or name the case each reaches:\n  {}",
        unused.join("\n  "),
    );
}

#[test]
fn the_statement_kind_witness_reads_our_own_answer_and_needs_a_listed_kind() {
    let tree = Expected::Tree("AlterRowAccessPolicyStmt".to_string());
    let fires =
        |actual: &str| statement_kind_bigquery_does_not_analyze(&evaluation_of(&tree, actual));

    for kind in bigquerysql::dialect::UNANALYZED_STATEMENT_KINDS {
        let ours = format!("ERROR: Statement not supported: {kind} [at 1:1]");
        assert!(fires(&ours).is_some(), "{ours}");
        assert!(fires(&format!("{ours}\n")).is_some(), "{ours}");
    }
    assert!(
        fires("ERROR: Statement not supported: AlterRowAccessPolicyStatement [at 3:5]").is_some(),
        "the position is the statement's, so a case that does not start at 1:1 is the same gate",
    );
    assert!(
        fires("ERROR: Statement not supported: AlterTableStatement [at 1:1]").is_none(),
        "upstream raises this sentence for every kind its own options leave out, so only the \
         kinds this port refuses on BigQuery's behalf are excused by it",
    );
    assert!(
        fires("ERROR: Statement not supported: AlterRowAccessPolicyStatement").is_none(),
        "an unpositioned sentence is not the resolver gate this rule attributes",
    );
    assert!(fires("ERROR: Unrecognized name: k [at 1:1]").is_none());
    assert!(
        statement_kind_bigquery_does_not_analyze(&evaluation_of(
            &Expected::Error {
                line: "ERROR: Statement not supported: AlterRowAccessPolicyStatement [at 1:1]"
                    .to_string(),
                message: "Statement not supported: AlterRowAccessPolicyStatement".to_string(),
                position: Some("1:1".to_string()),
            },
            "AlterRowAccessPolicyStmt",
        ))
        .is_none(),
        "the rule reads our answer, never the recording",
    );
}

#[test]
fn the_report_format_rule_reads_our_positioned_answer_and_a_recording_of_the_same_call() {
    let call = "ERROR: No matching signature for aggregate operator COUNT(*) in \
                DIFFERENTIAL_PRIVACY context for argument types: STRUCT<INT64, STRING>, STRING";
    let ours = format!(
        "{call}\n  Signature: COUNT(*, [contribution_bounds_per_group => STRUCT<INT64, INT64>]) \
         -> INT64\n    Named argument `report_format` does not exist in signature [at 1:34]"
    );
    let upstream_listing = |at: &str| {
        Expected::error(format!(
            "{call}\n  Signature: COUNT(*, report_format => DIFFERENTIAL_PRIVACY_REPORT_FORMAT\
             /*with value \"JSON\"*/, [contribution_bounds_per_group => STRUCT<INT64, INT64>]) \
             -> JSON\n    Named argument `contribution_bounds_per_group`: Unable to coerce type \
             STRUCT<INT64, STRING> to expected type STRUCT<INT64, INT64> [at {at}]"
        ))
    };
    let fires = |expected: &Expected, actual: &str| {
        report_format_bigquery_refuses(&evaluation_of(expected, actual)).is_some()
    };
    let tree = Expected::Tree("QueryStmt".to_string());

    assert!(fires(&tree, &ours));
    assert!(
        fires(&upstream_listing("1:34"), &ours),
        "upstream refuses the same call at the same place, listing the report signatures \
         BigQuery lacks",
    );
    assert!(
        !fires(&upstream_listing("1:35"), &ours),
        "a recording placed elsewhere refuses something else first",
    );
    assert!(
        !fires(
            &Expected::error("ERROR: Unrecognized name: x [at 1:34]"),
            &ours
        ),
        "a recording of another refusal is BigQuery's to reproduce",
    );
    assert!(
        !fires(&tree, ours.trim_end_matches(" [at 1:34]")),
        "BigQuery positions the refusal on the call",
    );
    assert!(!fires(
        &tree,
        &ours.replace("`report_format`", "`contribution_bounds_per_row`")
    ));
    for kind in KINDS_EXTERNAL_HAS_NO_SIGNATURES_OVER {
        assert!(
            !fires(
                &tree,
                &ours.replace(
                    "argument types: STRUCT<INT64, STRING>, STRING",
                    &format!("argument types: {kind}, STRING"),
                )
            ),
            "BigQuery cannot print an argument of type {kind}",
        );
    }
}

#[test]
fn the_differential_privacy_function_rule_reads_our_positioned_lookup_refusal() {
    let tree = Expected::Tree("QueryStmt".to_string());
    let fires = |actual: &str| {
        differential_privacy_function_bigquery_lacks(&evaluation_of(&tree, actual)).is_some()
    };
    let ours = "ERROR: Function not found: `$differential_privacy_approx_quantiles` [at 2:5]";
    assert!(fires(ours));
    let after_a_recorded = |line: &str| {
        let recorded = Expected::error(line);
        differential_privacy_function_bigquery_lacks(&evaluation_of(&recorded, ours)).is_some()
    };
    for at in ["2:5", "2:21", "3:1"] {
        assert!(after_a_recorded(&format!(
            "ERROR: Argument * can only be used in COUNT(*) [at {at}]"
        )));
    }
    for at in ["1:40", "2:4"] {
        assert!(
            !after_a_recorded(&format!("ERROR: Unrecognized name: x [at {at}]")),
            "a refusal recorded ahead of the call may be BigQuery's answer too",
        );
    }
    assert!(!after_a_recorded("ERROR: Unrecognized name: x"));
    assert!(
        !fires("ERROR: Function not found: `$differential_privacy_approx_quantiles`"),
        "BigQuery positions the lookup refusal on the call",
    );
    assert!(
        !fires("ERROR: Function not found: `$differential_privacy_sum` [at 1:34]"),
        "BigQuery registers a differential privacy SUM",
    );
}

#[test]
fn the_grantee_shape_witness_needs_the_same_grantees_and_the_same_rest() {
    let recorded = |list: &str| {
        Expected::Tree(format!(
            "CreateRowAccessPolicyStmt\n+-target_name_path=KeyValue\n{list}\n+-predicate_str=\"1\""
        ))
    };
    let ours = |list: &str| {
        format!(
            "CreateRowAccessPolicyStmt\n+-target_name_path=KeyValue\n{list}\n+-predicate_str=\"1\""
        )
    };
    let fires = |list: &str, actual_list: &str| {
        grantee_list_shape_under_a_feature_bigquery_has(
            &case_with_only(&[], recorded(list)),
            &evaluation_of(&recorded(list), &ours(actual_list)),
        )
        .is_some()
    };

    let one_expr = "+-grantee_expr_list=\n| +-Literal(type=STRING, value=\"foo@google.com\")";
    assert!(fires("+-grantee_list=[`foo@google.com`]", one_expr));
    assert!(fires(
        "+-grantee_list=[`foo@google.com`, `mdbuser/bar`]",
        "+-grantee_expr_list=\n| +-Literal(type=STRING, value=\"foo@google.com\")\n\
         | +-Literal(type=STRING, value=\"mdbuser/bar\")",
    ));

    assert!(
        !fires("+-grantee_list=[`bar@google.com`]", one_expr),
        "a different grantee is a different tree, not the feature",
    );
    assert!(
        !fires("+-grantee_list=[`foo@google.com`, `mdbuser/bar`]", one_expr),
        "a dropped grantee is a different tree, not the feature",
    );
    assert!(
        grantee_list_shape_under_a_feature_bigquery_has(
            &case_with_only(&[], recorded("+-grantee_list=[`foo@google.com`]")),
            &evaluation_of(
                &recorded("+-grantee_list=[`foo@google.com`]"),
                &ours(one_expr).replace("target_name_path=KeyValue", "target_name_path=Other"),
            ),
        )
        .is_none(),
        "the rest of the tree has to match line for line",
    );
    assert!(
        grantee_list_shape_under_a_feature_bigquery_has(
            &case_with_only(
                &[LanguageFeature::ParametersInGranteeList],
                recorded("+-grantee_list=[`foo@google.com`]"),
            ),
            &evaluation_of(
                &recorded("+-grantee_list=[`foo@google.com`]"),
                &ours(one_expr),
            ),
        )
        .is_none(),
        "a case that switched the feature on is not excused by it being off",
    );
}

#[test]
fn measured_aggregate_shape_refusals_replace_upstream_success_trees() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("QueryStmt".to_string());
    for (sql, measured) in [
        (
            "SELECT COUNT(* WHERE x > 0) OVER () FROM UNNEST([1]) AS x",
            "WHERE clause is not supported inside Window function call",
        ),
        (
            "SELECT AVG(x GROUP BY x) FROM UNNEST([1, 2, 3, 4]) AS x",
            "Function avg has empty aggregate function list. This is not supported in multi-level aggregation.",
        ),
        (
            "SELECT AVG(SUM(x) GROUP BY MOD(x, 2) HAVING SUM(x) > 2) FROM UNNEST([1, 2, 3, 4]) AS x",
            "Function avg has both having expression and group by list. This is not supported in multi-level aggregation.",
        ),
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(error.message(), measured, "{sql}");
        assert!(error.position().is_none(), "{sql}: {error}");
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }

    bigquerysql::analyze(
        "SELECT SUM(SUM(x) GROUP BY MOD(x, 2)) FROM UNNEST([1, 2, 3, 4]) AS x",
        &catalog,
    )
    .unwrap();
    let error = bigquerysql::analyze(
        "SELECT SUM(x WHERE 1) OVER () FROM UNNEST([1]) AS x",
        &catalog,
    )
    .unwrap_err();
    assert_eq!(
        error.bigquery_string(),
        "WHERE modifier should return type BOOL, but returns INT64 at [1:20]",
    );
    assert!(
        aggregate_shape_bigquery_refuses(&evaluation_of(&recorded, &error.upstream_string()))
            .is_none(),
    );
}

#[test]
fn aggregate_shape_overrides_require_complete_unpositioned_builtin_refusals() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let fires = |actual: &str| {
        aggregate_shape_bigquery_refuses(&evaluation_of(&recorded, actual)).is_some()
    };
    let sentence = "ERROR: Function sum has empty aggregate function list. This is not supported in multi-level aggregation.";
    assert!(fires(sentence));
    assert!(fires(&format!("{sentence}\n")));
    assert!(!fires(&format!("{sentence} [at 1:8]")));
    assert!(!fires(&format!("{sentence} Extra sentence.")));
    assert!(!fires(
        &sentence.replace("Function sum", "Function missing")
    ));
    assert!(!fires(&sentence.replace("Function sum", "Function abs")));
    assert!(!fires(&sentence.replace("Function sum", "Function ")));
    assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
    assert!(!fires(
        "ERROR: WHERE clause is not supported inside Window function call [at 1:8]"
    ));
    assert!(!fires(
        "ERROR: WHERE clause is not supported inside Window function call suffix"
    ));

    let recorded_error = Expected::Error {
        line: "ERROR: Unrecognized name: missing [at 1:8]".to_string(),
        message: "Unrecognized name: missing".to_string(),
        position: Some("1:8".to_string()),
    };
    assert!(
        aggregate_shape_bigquery_refuses(&evaluation_of(&recorded_error, sentence)).is_none(),
        "a recorded analysis error can precede the product restriction",
    );
}

#[test]
fn measured_multilevel_rewrite_refusals_replace_upstream_success_trees() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("QueryStmt".to_string());
    for (sql, measured) in [
        (
            "SELECT ARRAY_AGG(SUM(x) GROUP BY MOD(x,2) ORDER BY SUM(x) DESC LIMIT 1) FROM UNNEST([1,2]) x",
            "Multi-level aggregation not supported in ARRAY_AGG without IGNORE NULLS behavior",
        ),
        (
            "SELECT STRING_AGG(ANY_VALUE(x) GROUP BY x ORDER BY x) FROM UNNEST(['a','b']) x",
            "Multi-level aggregation not supported in STRING_AGG with ORDER BY",
        ),
        (
            "SELECT SUM(SUM(SUM(x) GROUP BY x) GROUP BY MOD(x, 2)) FROM UNNEST([1, 2, 3, 4]) AS x",
            "In multi-level aggregation, we only support at most two levels of aggregation and the input to the inner aggregate function call should only contain scalar expressions. Aggregate function sum violates this requirement.",
        ),
        (
            "SELECT SUM(SUM((SELECT x)) GROUP BY MOD(x, 2)) FROM UNNEST([1, 2]) AS x",
            "In multi-level aggregation, we only support at most two levels of aggregation and the input to the inner aggregate function call should only contain scalar expressions. Aggregate function sum violates this requirement.",
        ),
        (
            "SELECT SUM(SUM(x) GROUP BY x) FROM UNNEST([1, 2]) AS x GROUP BY ROLLUP(MOD(x, 2))",
            "Multil-level aggregation cannot be used together with GROUPING SETS/ROLLUP/CUBE.",
        ),
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(error.message(), measured, "{sql}");
        assert!(error.position().is_none(), "{sql}: {error}");
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    bigquerysql::analyze(
        "SELECT ARRAY_AGG(SUM(x) IGNORE NULLS GROUP BY MOD(x, 2)) FROM UNNEST([1, 2]) AS x",
        &catalog,
    )
    .unwrap();
}

#[test]
fn multilevel_rewrite_overrides_refuse_unmeasured_sentences_and_recorded_errors() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let fires = |actual: &str| {
        multilevel_rewrite_bigquery_refuses(&evaluation_of(&recorded, actual)).is_some()
    };
    for sentence in [
        "ERROR: Multi-level aggregation not supported in ARRAY_AGG without IGNORE NULLS behavior",
        "ERROR: Multi-level aggregation not supported in STRING_AGG with ORDER BY",
        "ERROR: Multil-level aggregation cannot be used together with GROUPING SETS/ROLLUP/CUBE.",
        "ERROR: In multi-level aggregation, we only support at most two levels of aggregation and the input to the inner aggregate function call should only contain scalar expressions. Aggregate function sum violates this requirement.",
    ] {
        assert!(fires(sentence), "{sentence}");
        assert!(!fires(&format!("{sentence} [at 1:8]")), "{sentence}");
        assert!(!fires(&format!("{sentence} Extra sentence.")), "{sentence}");
        assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
        assert!(!fires(&sentence.replace("aggregation", "AGGREGATION")));
        let recorded_error = Expected::Error {
            line: "ERROR: Unrecognized name: missing [at 1:8]".to_string(),
            message: "Unrecognized name: missing".to_string(),
            position: Some("1:8".to_string()),
        };
        assert!(
            multilevel_rewrite_bigquery_refuses(&evaluation_of(&recorded_error, sentence))
                .is_none(),
        );
    }
    for name in ["missing", "abs", ""] {
        assert!(!fires(&format!(
            "ERROR: In multi-level aggregation, we only support at most two levels of aggregation \
             and the input to the inner aggregate function call should only contain scalar \
             expressions. Aggregate function {name} violates this requirement.",
        )));
    }
    assert!(!fires(
        "ERROR: Multi-level aggregation not supported in ARRAY_AGG with ORDER BY"
    ));
    assert!(!fires(
        "ERROR: Multi-level aggregation not supported in STRING_AGG with LIMIT"
    ));
}

#[test]
fn measured_braced_constructor_refusals_match_the_constructor_position() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("QueryStmt".to_string());
    for (sql, position) in [
        ("SELECT {x: 1}", "1:8"),
        ("SELECT STRUCT {x: 1}", "1:8"),
        ("SELECT STRUCT<x INT64> {x: 1}", "1:8"),
        ("SELECT STRUCT<m MAP<STRING, INT64>> {m: NULL}", "1:8"),
        ("SELECT NEW UnknownProto {x: 1}", "1:8"),
        ("SELECT UPDATE(STRUCT(1 AS x)){x: 2}", "1:8"),
        ("SELECT STRUCT {x: missing}", "1:8"),
        ("SELECT 1 + STRUCT {x: 1}.x", "1:12"),
        ("SELECT\n  STRUCT {x: 1}", "2:3"),
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(
            error.bigquery_string(),
            format!("Braced constructors are not supported at [{position}]"),
            "{sql}",
        );
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    bigquerysql::analyze("SELECT STRUCT(1 AS x)", &catalog).unwrap();
    let sql = "SELECT missing, STRUCT {x: 1}";
    let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
    assert_eq!(
        error.bigquery_string(),
        "Unrecognized name: missing at [1:8]"
    );
    let case = case_for(sql, recorded.clone(), ProductMode::External);
    assert!(
        braced_constructor_bigquery_refuses(
            &case,
            &evaluation_of(&recorded, &error.upstream_string()),
        )
        .is_none(),
    );
}

#[test]
fn braced_constructor_overrides_exclude_different_service_errors_and_recorded_failures() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let sentence = "ERROR: Braced constructors are not supported [at 1:8]";
    for sql in [
        "SELECT NEW MAP<STRING, INT64> {'a': 1}",
        "SELECT (STRUCT(1 AS x)){x: 2}",
        "SELECT STRUCT {x: 1}, (STRUCT(2 AS y)){y: 3}",
        "SELECT 1",
        "SELECT {",
    ] {
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            braced_constructor_bigquery_refuses(&case, &evaluation_of(&recorded, sentence))
                .is_none(),
            "{sql}",
        );
    }
    let case = case_for(
        "SELECT STRUCT {x: 1}",
        recorded.clone(),
        ProductMode::External,
    );
    let fires = |actual: &str| {
        braced_constructor_bigquery_refuses(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    assert!(fires(sentence));
    assert!(!fires("ERROR: Braced constructors are not supported"));
    assert!(!fires(&sentence.replace("1:8", "1:9")));
    assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
    assert!(!fires(&format!("{sentence} Extra sentence.")));
    let recorded_error = Expected::Error {
        line: "ERROR: Unrecognized name: missing [at 1:8]".to_string(),
        message: "Unrecognized name: missing".to_string(),
        position: Some("1:8".to_string()),
    };
    assert!(
        braced_constructor_bigquery_refuses(&case, &evaluation_of(&recorded_error, sentence))
            .is_none(),
    );
}

#[test]
fn measured_map_expression_type_refusals_match_the_first_resolved_map_type() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("QueryStmt".to_string());
    for (sql, position) in [
        ("SELECT CAST(NULL AS MAP<STRING, STRING>)", "1:21"),
        ("SELECT SAFE_CAST(NULL AS MAP<STRING, INT64>)", "1:26"),
        ("SELECT CAST(missing AS MAP<STRING, INT64>)", "1:24"),
        ("SELECT CAST(NULL AS MAP<STRING(10), INT64>)", "1:21"),
        ("SELECT CAST(NULL AS MAP<STRING, INT64>(10))", "1:21"),
        ("SELECT CAST(NULL AS ARRAY<MAP<STRING, INT64>>)", "1:27"),
        ("SELECT CAST(NULL AS STRUCT<m MAP<STRING, INT64>>)", "1:30"),
        (
            "SELECT CAST(NULL AS MAP<STRING, MAP<STRING, INT64>>)",
            "1:33",
        ),
        ("SELECT NEW MAP<INT64, STRING> {a: 1}", "1:12"),
        ("SELECT NEW MAP<MAP<STRING, INT64>, INT64> {}", "1:16"),
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(
            error.bigquery_string(),
            format!("MAP datatype is not supported at [{position}]"),
            "{sql}",
        );
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    for sql in [
        "SELECT missing, NEW MAP<STRING, INT64> {}",
        "SELECT NEW MAP<STRING, INT64> {} FROM UNNEST(missing)",
        "SELECT NEW MAP<MissingType, STRING(10)> {}",
        "SELECT NEW MAP<STRING(10), MissingType> {}",
        "SELECT CAST(NULL AS MAP<STRING(0), MissingType>)",
        "SELECT CAST(NULL AS MAP<STRING(10), MissingType>)",
        "SELECT CAST(NULL AS MAP<MissingType, INT64> COLLATE 'und:ci')",
        "SELECT CAST(NULL AS MAP<STRING COLLATE 'und:ci', INT64>)",
        "SELECT STRUCT<m MAP<STRING, INT64>> {m: NULL}",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            map_expression_type_bigquery_refuses(
                &case,
                &evaluation_of(&recorded, &error.upstream_string()),
            )
            .is_none(),
            "{sql}: {error}",
        );
    }
    bigquerysql::analyze("SELECT CAST(NULL AS STRUCT<m ARRAY<INT64>>)", &catalog).unwrap();
}

#[test]
fn map_type_overrides_require_expression_context_exact_position_and_recorded_success() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let case = case_for(
        "SELECT CAST(NULL AS MAP<STRING, MAP<STRING, INT64>>)",
        recorded.clone(),
        ProductMode::External,
    );
    let sentence = "ERROR: MAP datatype is not supported [at 1:33]";
    let fires = |actual: &str| {
        map_expression_type_bigquery_refuses(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    assert!(fires(sentence));
    assert!(!fires("ERROR: MAP datatype is not supported"));
    assert!(!fires(&sentence.replace("1:33", "1:34")));
    assert!(!fires(&sentence.replace("1:33", "1:21")));
    assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
    assert!(!fires(&format!("{sentence} Extra sentence.")));
    let recorded_error = Expected::Error {
        line: "ERROR: MAP key type ARRAY is not groupable [at 1:21]".to_string(),
        message: "MAP key type ARRAY is not groupable".to_string(),
        position: Some("1:21".to_string()),
    };
    assert!(
        map_expression_type_bigquery_refuses(&case, &evaluation_of(&recorded_error, sentence),)
            .is_none(),
    );
    for (sql, position) in [
        ("SELECT STRUCT<m MAP<STRING, INT64>> {m: NULL}", "1:17"),
        ("SELECT ARRAY<MAP<STRING, INT64>>[]", "1:14"),
        ("CREATE TABLE t(m MAP<STRING, INT64>)", "1:18"),
        ("SELECT CAST(NULL AS STRING)", "1:21"),
        ("SELECT CAST(NULL AS MAP<STRING,", "1:21"),
    ] {
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let actual = format!("ERROR: MAP datatype is not supported [at {position}]");
        assert!(
            map_expression_type_bigquery_refuses(&case, &evaluation_of(&recorded, &actual))
                .is_none(),
            "{sql}",
        );
    }
}

#[test]
fn measured_plain_create_index_refusals_precede_catalog_and_clause_errors() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("CreateIndexStmt".to_string());
    for (prefix, suffix) in [
        ("CREATE", "(x)"),
        ("CREATE UNIQUE", "(x)"),
        ("CREATE OR REPLACE", "(x)"),
        ("CREATE", "(missing + 1)"),
        ("CREATE", "(x) STORING(missing)"),
        ("CREATE", "(x) OPTIONS(unknown=missing)"),
        ("CREATE", "(ALL COLUMNS)"),
        ("CREATE", "(x) PARTITION BY missing"),
    ] {
        let sql = format!(
            "{prefix} INDEX sq_completion_plain20261024 ON \
             sq_scratch.sq_completion_missing20261024{suffix}"
        );
        let error = bigquerysql::analyze(&sql, &catalog).unwrap_err();
        assert_eq!(
            error.bigquery_string(),
            "CREATE INDEX is not supported at [1:1]",
            "{sql}",
        );
        let case = case_for(&sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    for (sql, position) in [
        (
            "CREATE INDEX IF NOT EXISTS sq_completion_plain20261024 ON \
             sq_scratch.sq_completion_missing20261024(x)",
            "1:1",
        ),
        (
            "CREATE OR REPLACE INDEX IF NOT EXISTS sq_completion_plain20261024 ON \
             sq_scratch.sq_completion_missing20261024(x)",
            "1:1",
        ),
        (
            "-- index position\n  CREATE INDEX sq_completion_position20261024 ON \
             sq_scratch.sq_completion_missing20261024(x)",
            "2:3",
        ),
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(
            error.bigquery_string(),
            format!("CREATE INDEX is not supported at [{position}]"),
            "{sql}",
        );
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
}

#[test]
fn plain_create_index_overrides_exclude_other_index_forms_and_unmatched_diagnostics() {
    let recorded = Expected::Tree("CreateIndexStmt".to_string());
    let sentence = "ERROR: CREATE INDEX is not supported [at 1:1]";
    let case = case_for(
        "CREATE INDEX i ON t(x)",
        recorded.clone(),
        ProductMode::External,
    );
    let fires = |actual: &str| {
        plain_create_index_bigquery_refuses(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    assert!(fires(sentence));
    assert!(!fires("ERROR: CREATE INDEX is not supported"));
    assert!(!fires(&sentence.replace("1:1", "1:2")));
    assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
    assert!(!fires(&format!("{sentence} Extra sentence.")));
    for sql in [
        "CREATE SEARCH INDEX i ON t(ALL COLUMNS)",
        "CREATE VECTOR INDEX i ON t(x) OPTIONS(index_type='IVF')",
        "CREATE AI INDEX i ON t(x)",
        "@{unknown=1} CREATE INDEX i ON t(x)",
        "DROP INDEX i ON t",
        "CREATE TABLE t(x INT64)",
        "CREATE INDEX i ON",
    ] {
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            plain_create_index_bigquery_refuses(&case, &evaluation_of(&recorded, sentence))
                .is_none(),
            "{sql}",
        );
    }
}

#[test]
fn measured_plain_index_refusals_replace_later_recorded_errors_but_preserve_syntax_errors() {
    let catalog = bigquerysql::SimpleCatalog::new();
    for (sql, message, position) in [
        (
            "CREATE  INDEX i1 ON KeyValue(ALL COLUMNS);\n",
            "'ALL COLUMNS' is not a supported index key expression for CREATE INDEX statement",
            "1:29",
        ),
        (
            "CREATE  INDEX i1 ON KeyValue(Value) PARTITION BY Key;\n",
            "PARTITION BY is not supported for CREATE INDEX.",
            "1:37",
        ),
        (
            "create index i1 on NoSuchTable(a);\n",
            "Table not found: NoSuchTable",
            "1:20",
        ),
        (
            "create index i1 on KeyValue(Key, Key);\n",
            "Column Key found multiple times in i1",
            "1:34",
        ),
    ] {
        let recorded = Expected::Error {
            line: format!("ERROR: {message} [at {position}]"),
            message: message.to_string(),
            position: Some(position.to_string()),
        };
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert_eq!(
            error.bigquery_string(),
            "CREATE INDEX is not supported at [1:1]",
            "{sql}",
        );
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    let recorded = Expected::Error {
        line: "ERROR: CREATE INDEX is not supported [at 1:1]".to_string(),
        message: "CREATE INDEX is not supported".to_string(),
        position: Some("1:1".to_string()),
    };
    for sql in [
        "CREATE INDEX sq_completion_syntax20261024 ON \
         sq_scratch.sq_completion_missing20261024(x +)",
        "CREATE INDEX sq_completion_syntax20261024 ON \
         sq_scratch.sq_completion_missing20261024",
        "CREATE INDEX sq_completion_syntax20261024 ON \
         sq_scratch.sq_completion_missing20261024(x) OPTIONS(bad=)",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert!(matches!(error, bigquerysql::Error::Parse { .. }), "{sql}");
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            plain_create_index_bigquery_refuses(
                &case,
                &evaluation_of(&recorded, &error.upstream_string()),
            )
            .is_none(),
            "{sql}",
        );
    }
}

#[test]
fn measured_quantified_comparison_refusals_are_analysis_errors_for_each_operator_and_quantifier() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("QueryStmt".to_string());
    for operator in ["=", "!=", "<>", "<", "<=", ">", ">="] {
        for quantifier in ["ANY", "SOME", "ALL"] {
            let sql = format!("SELECT 1 {operator} {quantifier} (1, 2)");
            let error = bigquerysql::analyze(&sql, &catalog).unwrap_err();
            assert!(matches!(
                error,
                bigquerysql::Error::Analysis {
                    kind: bigquerysql::AnalysisKind::FeatureNotEnabled,
                    ..
                }
            ));
            assert_eq!(
                error.bigquery_string(),
                format!(
                    "Quantified comparisons ({operator} {quantifier}) are not supported at [1:10]"
                ),
            );
            let case = case_for(&sql, recorded.clone(), ProductMode::External);
            let evaluation = evaluation_of(&recorded, &error.upstream_string());
            let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
            assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
        }
    }
    for quantifier in ["ANY", "SOME", "ALL"] {
        for rhs in ["UNNEST([1, 2])", "(SELECT 1)"] {
            let sql = format!("SELECT 1 = {quantifier} {rhs}");
            let error = bigquerysql::analyze(&sql, &catalog).unwrap_err();
            let case = case_for(&sql, recorded.clone(), ProductMode::External);
            assert!(
                quantified_comparison_bigquery_refuses(
                    &case,
                    &evaluation_of(&recorded, &error.upstream_string()),
                )
                .is_some(),
                "{sql}",
            );
        }
    }
}

#[test]
fn quantified_comparison_gates_precede_operands_but_preserve_earlier_query_errors() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Error {
        line: "ERROR: Later argument type error [at 1:20]".to_string(),
        message: "Later argument type error".to_string(),
        position: Some("1:20".to_string()),
    };
    for sql in [
        "SELECT missing = ANY (1)",
        "SELECT unknown_function() = ANY (1)",
        "SELECT 1 = ANY (missing)",
        "SELECT 1 = ANY (SELECT missing)",
        "SELECT 1 = ANY (SELECT 1, 2)",
        "select 1 = any @{hint=1} (select 2)\n",
        "SELECT (1 = ANY (1)) = ALL (TRUE)",
        "SELECT 1 = ANY (1 = ALL (1))",
        "select 1 > any ((select 1 union all select 2), 3)\n",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
    }
    for sql in [
        "SELECT missing, 1 = ANY (2)",
        "SELECT 1 = ANY (2) FROM UNNEST(missing)",
        "SELECT unknown_function(1 = ANY (1))",
        "SELECT 1 = ANY (1,)",
        "SELECT 1 = ANY ()",
        "SELECT 'a' LIKE ANY (SELECT 'a')",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            quantified_comparison_bigquery_refuses(
                &case,
                &evaluation_of(&recorded, &error.upstream_string()),
            )
            .is_none(),
            "{sql}: {error}",
        );
    }
    for sql in [
        "SELECT 1 IN (1, 2)",
        "SELECT 'a' LIKE ANY ('a', 'b')",
        "SELECT 'a' LIKE SOME UNNEST(['a', 'b'])",
        "SELECT 'a' LIKE ALL ('a', '%')",
        "SELECT 1 = 1",
    ] {
        bigquerysql::analyze(sql, &catalog).unwrap();
    }
}

#[test]
fn quantified_comparison_overrides_match_the_outer_operator_and_exact_quantifier() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let case = case_for(
        "SELECT (1 = ANY (1)) = ALL (TRUE)",
        recorded.clone(),
        ProductMode::External,
    );
    let sentence = "ERROR: Quantified comparisons (= ALL) are not supported [at 1:22]";
    let fires = |actual: &str| {
        quantified_comparison_bigquery_refuses(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    assert!(fires(sentence));
    assert!(!fires(
        "ERROR: Quantified comparisons (= ANY) are not supported [at 1:11]"
    ));
    assert!(!fires(&sentence.replace("1:22", "1:23")));
    assert!(!fires(&sentence.replace(" [at 1:22]", "")));
    assert!(!fires(&sentence.replace("ALL", "ANY")));
    assert!(!fires(&sentence.replace("= ALL", "!= ALL")));
    assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
    assert!(!fires(&format!("{sentence} Extra sentence.")));
    for sql in [
        "SELECT 'a' LIKE ANY ('a')",
        "SELECT 1 IN (1, 2)",
        "SELECT 1 = 1",
        "SELECT 1 = ANY (",
    ] {
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            quantified_comparison_bigquery_refuses(&case, &evaluation_of(&recorded, sentence))
                .is_none(),
            "{sql}",
        );
    }
}

#[test]
fn quantified_comparison_overrides_reject_fabricated_refusals_in_other_resolution_contexts() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let accepted: Vec<_> = [
        (
            "SELECT unknown_function(1 = ANY (1))",
            "ERROR: Quantified comparisons (= ANY) are not supported [at 1:27]",
        ),
        (
            "SELECT 1 = ANY (1), 2 = ALL (2)",
            "ERROR: Quantified comparisons (= ALL) are not supported [at 1:23]",
        ),
        (
            "SELECT 1 = ANY (1), 2 = ALL (2)",
            "ERROR: Quantified comparisons (= ANY) are not supported [at 1:10]",
        ),
        (
            "SELECT (1 = ANY (1)) LIKE ANY (SELECT 'a')",
            "ERROR: Quantified comparisons (= ANY) are not supported [at 1:11]",
        ),
        (
            "SELECT 1 = ANY (2) FROM UNNEST(missing)",
            "ERROR: Quantified comparisons (= ANY) are not supported [at 1:10]",
        ),
        (
            "SELECT 1 = ANY (SELECT x FROM MissingQuantifiedTable20261024)",
            "ERROR: Quantified comparisons (= ANY) are not supported [at 1:10]",
        ),
        (
            "SELECT 1 > ANY ((SELECT x FROM MissingQuantifiedTable20261024 UNION ALL SELECT 2), 3)",
            "ERROR: Quantified comparisons (> ANY) are not supported [at 1:10]",
        ),
        (
            "SELECT 1 > ANY ((SELECT 1 UNION DISTINCT SELECT 2), 3)",
            "ERROR: Quantified comparisons (> ANY) are not supported [at 1:10]",
        ),
    ]
    .into_iter()
    .filter(|(sql, actual)| {
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        quantified_comparison_bigquery_refuses(&case, &evaluation_of(&recorded, actual)).is_some()
    })
    .collect();
    assert!(accepted.is_empty(), "unexpectedly excused: {accepted:?}");
}

#[test]
fn measured_like_subquery_refusals_are_analysis_errors_for_every_quantifier_and_negation() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Tree("QueryStmt".to_string());
    for quantifier in ["ANY", "SOME", "ALL"] {
        for negation in ["", "NOT "] {
            let sql = format!("SELECT 'a' {negation}LIKE {quantifier} (SELECT 'a')");
            let column = if quantifier == "SOME" { 23 } else { 22 }
                + if negation.is_empty() { 0 } else { 4 };
            let error = bigquerysql::analyze(&sql, &catalog).unwrap_err();
            assert!(matches!(
                error,
                bigquerysql::Error::Analysis {
                    kind: bigquerysql::AnalysisKind::FeatureNotEnabled,
                    ..
                }
            ));
            assert_eq!(
                error.bigquery_string(),
                format!(
                    "The LIKE ANY|SOME|ALL operator does not support subquery expression \
                     as patterns. Patterns must be string or bytes; did you mean LIKE \
                     {quantifier} (pattern1, pattern2, ...)? at [1:{column}]"
                ),
            );
            let case = case_for(&sql, recorded.clone(), ProductMode::External);
            let evaluation = evaluation_of(&recorded, &error.upstream_string());
            let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
            assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
        }
    }
}

#[test]
fn like_subquery_overrides_preserve_mixed_quantifier_priority_and_supported_pattern_lists() {
    let catalog = bigquerysql::SimpleCatalog::new();
    let recorded = Expected::Error {
        line: "ERROR: Later argument type error [at 1:20]".to_string(),
        message: "Later argument type error".to_string(),
        position: Some("1:20".to_string()),
    };
    for sql in [
        "SELECT missing LIKE ANY (SELECT 'a')",
        "SELECT unknown_function() NOT LIKE SOME (SELECT 'a')",
        "SELECT 'a' LIKE ALL (SELECT missing)",
        "SELECT (1 = ANY (1)) LIKE ANY (SELECT 'a')",
        "SELECT 'a' LIKE ANY (SELECT 1 = ANY (1))",
        "SELECT 'a' LIKE ANY (SELECT 'a' LIKE ALL (SELECT 'a'))",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        assert!(
            like_subquery_bigquery_refuses(&case, &evaluation).is_some(),
            "{sql}"
        );
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks, "{sql}");
        assert!(
            quantified_comparison_bigquery_refuses(&case, &evaluation).is_none(),
            "{sql}"
        );
    }
    for sql in [
        "SELECT ('a' LIKE ANY (SELECT 'a')) = ANY (TRUE)",
        "SELECT 1 = ANY (SELECT 'a' LIKE ANY (SELECT 'a'))",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        assert!(
            like_subquery_bigquery_refuses(&case, &evaluation).is_none(),
            "{sql}"
        );
        assert!(
            quantified_comparison_bigquery_refuses(&case, &evaluation).is_some(),
            "{sql}"
        );
    }
    for sql in [
        "SELECT missing, 'a' LIKE ANY (SELECT 'a')",
        "SELECT 'a' LIKE ANY (SELECT 'a') FROM UNNEST(missing)",
        "SELECT 'a' LIKE ANY (SELECT)",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            like_subquery_bigquery_refuses(
                &case,
                &evaluation_of(&recorded, &error.upstream_string()),
            )
            .is_none(),
            "{sql}"
        );
    }
    for sql in [
        "SELECT 'a' LIKE ANY ((SELECT 'a'))",
        "SELECT 'a' LIKE ANY ((SELECT 'a'), 'b')",
        "SELECT 'a' LIKE ANY UNNEST(['a', 'b'])",
        "SELECT 'a' LIKE ANY ('a', 'b')",
    ] {
        bigquerysql::analyze(sql, &catalog).unwrap();
    }
}

#[test]
fn like_subquery_overrides_require_the_exact_sentence_quantifier_and_subquery_position() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    let case = case_for(
        "SELECT 'a' LIKE ANY (SELECT 'a')",
        recorded.clone(),
        ProductMode::External,
    );
    let sentence = "ERROR: The LIKE ANY|SOME|ALL operator does not support subquery expression \
                    as patterns. Patterns must be string or bytes; did you mean LIKE \
                    ANY (pattern1, pattern2, ...)? [at 1:22]";
    let fires = |actual: &str| {
        like_subquery_bigquery_refuses(&case, &evaluation_of(&recorded, actual)).is_some()
    };
    assert!(fires(sentence));
    assert!(!fires(&sentence.replace("1:22", "1:12")));
    assert!(!fires(&sentence.replace("1:22", "1:23")));
    assert!(!fires(&sentence.replace(" [at 1:22]", "")));
    assert!(!fires(&sentence.replace("mean LIKE ANY", "mean LIKE ALL")));
    assert!(!fires(&sentence.replace("ERROR: ", "Unsupported: ")));
    assert!(!fires(&format!("{sentence} Extra sentence.")));
    for sql in [
        "SELECT 'a' LIKE ANY ((SELECT 'a'))",
        "SELECT 'a' LIKE ANY UNNEST(['a'])",
        "SELECT 'a' LIKE ANY ('a')",
        "SELECT 1 = ANY (SELECT 1)",
        "SELECT 'a' LIKE ANY (SELECT)",
    ] {
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            like_subquery_bigquery_refuses(&case, &evaluation_of(&recorded, sentence)).is_none(),
            "{sql}"
        );
    }
}

#[test]
fn like_subquery_overrides_reject_fabricated_inner_later_and_catalog_dependent_refusals() {
    let recorded = Expected::Tree("QueryStmt".to_string());
    for (sql, column) in [
        ("SELECT unknown_function('a' LIKE ANY (SELECT 'a'))", 39),
        (
            "SELECT 'a' LIKE ANY (SELECT 'a'), 'b' LIKE ANY (SELECT 'b')",
            49,
        ),
        (
            "SELECT 'a' LIKE ANY (SELECT 'a'), 'b' LIKE ANY (SELECT 'b')",
            22,
        ),
        ("SELECT ('a' LIKE ANY (SELECT 'a')) = ANY (TRUE)", 23),
        ("SELECT 1 = ANY (SELECT 'a' LIKE ANY (SELECT 'a'))", 38),
        ("SELECT 'a' LIKE ANY (SELECT 'a' LIKE ALL (SELECT 'a'))", 43),
        ("SELECT 'a' LIKE ANY (SELECT 'a') FROM UNNEST(missing)", 22),
        (
            "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable)",
            27,
        ),
        ("SELECT 'abc' LIKE ANY (FROM query_table |> DROP id)", 24),
    ] {
        use bigquerysql::ast::{Expr, PredicateRhs, QuantifiedOp, visit::Node};
        let statement = bigquerysql::parse(sql).unwrap();
        assert!(
            Node::Statement(&statement)
                .descendants()
                .filter_map(Node::as_expr)
                .any(|expr| {
                    let Expr::Quantified {
                        op: QuantifiedOp::Like { .. },
                        rhs: PredicateRhs::Subquery(query),
                        ..
                    } = expr
                    else {
                        return false;
                    };
                    bigquerysql::Position::in_source(sql, query.span.start).column == column
                }),
            "fabricated error must identify an actual LIKE subquery: {sql}"
        );
        let actual = format!(
            "ERROR: The LIKE ANY|SOME|ALL operator does not support subquery expression \
             as patterns. Patterns must be string or bytes; did you mean LIKE \
             {} (pattern1, pattern2, ...)? [at 1:{column}]",
            if sql.contains("LIKE ALL") {
                "ALL"
            } else {
                "ANY"
            },
        );
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        assert!(
            like_subquery_bigquery_refuses(&case, &evaluation_of(&recorded, &actual)).is_none(),
            "{sql}"
        );
    }
}

#[test]
fn measured_like_fixture_refusals_precede_column_checks_without_claiming_complete_schemas() {
    use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::Collation};

    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "CollatedTable",
            vec![Column::new("string_ci", Type::String).with_collation(Collation::UndCi)],
        ))
        .with_table(SimpleTable::new(
            "query_table",
            vec![Column::new("string_query_col", Type::String)],
        ))
        .with_table(SimpleTable::new(
            "EnumTable",
            vec![Column::new(
                "unreferenced_table_existence_control",
                Type::Bool,
            )],
        ));
    let recorded = Expected::Tree("QueryStmt".to_string());
    for (sql, column) in [
        (
            "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable)",
            27,
        ),
        (
            "SELECT 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, float_embedding)",
            24,
        ),
        (
            "SELECT 'abc' LIKE ANY(FROM EnumTable |> EXTEND 'a%' AS pattern |> DROP key, TestEnum, AnotherTestEnum)",
            23,
        ),
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert!(matches!(
            error,
            bigquerysql::Error::Analysis {
                kind: bigquerysql::AnalysisKind::FeatureNotEnabled,
                ..
            }
        ));
        assert!(
            error
                .bigquery_string()
                .ends_with(&format!(" at [1:{column}]")),
            "{error}"
        );
        let case = case_for(sql, recorded.clone(), ProductMode::External);
        let evaluation = evaluation_of(&recorded, &error.upstream_string());
        assert!(
            like_subquery_bigquery_refuses(&case, &evaluation).is_none(),
            "existing bare rule stays closed"
        );
        assert!(
            like_fixture_subquery_bigquery_refuses(&case, &evaluation).is_some(),
            "{sql}"
        );
        let (reason, _) = super::comparison_reclassification(&case, &evaluation).unwrap();
        assert_eq!(reason, Reason::ConfigurationBigQueryLacks);
        let wrong_position = error
            .upstream_string()
            .replace(&format!("1:{column}"), "1:1");
        assert!(
            like_fixture_subquery_bigquery_refuses(
                &case,
                &evaluation_of(&recorded, &wrong_position)
            )
            .is_none()
        );
    }
    for sql in [
        "FROM query_table |> DROP id, query_embedding, embedding, float_embedding",
        "FROM EnumTable |> EXTEND 'a%' AS pattern |> DROP key, TestEnum, AnotherTestEnum",
    ] {
        let error = bigquerysql::analyze(sql, &catalog).unwrap_err();
        assert!(
            error
                .bigquery_string()
                .starts_with("Column name in pipe DROP not found"),
            "{error}"
        );
    }
}

#[test]
fn like_fixture_overrides_keep_resource_identity_and_earlier_query_errors_visible() {
    use bigquerysql::ast::{Expr, PredicateRhs, QuantifiedOp, visit::Node};

    let recorded = Expected::Tree("QueryStmt".to_string());
    for sql in [
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM MissingLikeTable20261024)",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM elsewhere.CollatedTable)",
        "SELECT 'google' LIKE ALL (SELECT missing FROM CollatedTable)",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable AS c)",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable WHERE missing)",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable LIMIT 1)",
        "SELECT 'google' LIKE SOME (SELECT string_ci FROM CollatedTable)",
        "SELECT unknown_function() LIKE ALL (SELECT string_ci FROM CollatedTable)",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable) AS result",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable) FROM UNNEST(missing)",
        "SELECT missing, 'google' LIKE ALL (SELECT string_ci FROM CollatedTable)",
        "SELECT 'google' LIKE ALL (SELECT string_ci FROM CollatedTable), 'google' LIKE ALL (SELECT string_ci FROM CollatedTable)",
        "SELECT 'abc' LIKE ANY (FROM MissingLikeTable20261024 |> DROP id, query_embedding, embedding, float_embedding)",
        "SELECT 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, missing)",
        "SELECT 'abc' LIKE ANY (FROM query_table |> DROP id, query_embedding, embedding, float_embedding |> LIMIT 1)",
        "SELECT 'abc' LIKE ANY (FROM query_table AS q |> DROP id, query_embedding, embedding, float_embedding)",
        "SELECT 'abc' LIKE ANY (FROM EnumTable |> EXTEND 'a%' AS other |> DROP key, TestEnum, AnotherTestEnum)",
        "SELECT 'abc' LIKE ANY (FROM EnumTable |> EXTEND (SELECT x FROM MissingLikeTable20261024) AS pattern |> DROP key, TestEnum, AnotherTestEnum)",
        "SELECT 'abc' LIKE ANY (FROM EnumTable |> EXTEND 'a%' AS pattern |> DROP key, TestEnum, MissingEnum)",
    ] {
        let statement = bigquerysql::parse(sql).unwrap();
        let mut candidates = 0;
        for expr in Node::Statement(&statement)
            .descendants()
            .filter_map(Node::as_expr)
        {
            let Expr::Quantified {
                op: QuantifiedOp::Like { .. },
                quantifier,
                rhs: PredicateRhs::Subquery(query),
                ..
            } = expr
            else {
                continue;
            };
            candidates += 1;
            let at = bigquerysql::Position::in_source(sql, query.span.start);
            let quantifier = match quantifier {
                bigquerysql::ast::AnySomeAll::Any => "ANY",
                bigquerysql::ast::AnySomeAll::Some => "SOME",
                bigquerysql::ast::AnySomeAll::All => "ALL",
            };
            let actual = format!(
                "ERROR: The LIKE ANY|SOME|ALL operator does not support subquery expression as patterns. Patterns must be string or bytes; did you mean LIKE {quantifier} (pattern1, pattern2, ...)? [at {}:{}]",
                at.line, at.column
            );
            let case = case_for(sql, recorded.clone(), ProductMode::External);
            assert!(
                like_fixture_subquery_bigquery_refuses(&case, &evaluation_of(&recorded, &actual))
                    .is_none(),
                "fabricated error at a real descendant must remain visible: {sql}"
            );
        }
        assert!(
            candidates > 0,
            "negative control must have an actual LIKE subquery: {sql}"
        );
    }
}

#[test]
fn the_function_body_clause_rule_needs_the_feature_off_and_the_rest_of_the_sentence_identical() {
    let recorded = |line: &str| Expected::Error {
        line: line.to_string(),
        message: line.to_string(),
        position: None,
    };
    let off = "ERROR: Aggregate function COUNT(*) not allowed in SQL function body [at 1:30]";
    let on = "ERROR: Aggregate function COUNT(*) not allowed in SQL function body for \
              non-AGGREGATE function [at 1:30]";
    assert!(
        recorded_body_clause_under_a_feature_bigquery_has(
            &case_with_only(&[], recorded(off)),
            &evaluation_of(&recorded(off), on),
        )
        .is_some(),
    );
    assert!(
        recorded_body_clause_under_a_feature_bigquery_has(
            &case_with_only(&[LanguageFeature::CreateAggregateFunction], recorded(off)),
            &evaluation_of(&recorded(off), on),
        )
        .is_none(),
        "a case that switched the feature on records the sentence the service answers, so \
         nothing is substituted for it",
    );
    assert!(
        recorded_body_clause_under_a_feature_bigquery_has(
            &case_with_only(&[], recorded(off)),
            &evaluation_of(&recorded(off), &on.replace("1:30", "1:31")),
        )
        .is_none(),
        "the position is part of the sentence: only the clause name may differ",
    );
    let unrelated = "ERROR: Unrecognized name: y [at 1:30]";
    assert!(
        recorded_body_clause_under_a_feature_bigquery_has(
            &case_with_only(&[], recorded(unrelated)),
            &evaluation_of(&recorded(unrelated), unrelated),
        )
        .is_none(),
        "a recording that never names the clause is not this rule's to excuse",
    );
}

#[test]
fn the_graph_path_listing_rule_needs_the_feature_off_and_only_that_signature_added() {
    let recorded = |line: &str| Expected::Error {
        line: line.to_string(),
        message: line.to_string(),
        position: None,
    };
    let listing = "ERROR: No matching signature for operator ||\n  Argument types: INT64, BYTES\n  \
                   Signature: BYTES || ([BYTES, ...])\n    Argument 1: Unable to coerce type INT64 \
                   to expected type BYTES";
    let off = format!("{listing} [at 1:8]");
    let on = format!(
        "{listing}\n  Signature: GRAPH_PATH || ([GRAPH_PATH, ...])\n    Argument 1: expected \
         GRAPH_PATH, found INT64 [at 1:8]"
    );
    let fires = |features: &[LanguageFeature], actual: &str| {
        recorded_concat_listing_without_graph_paths(
            &case_with_only(features, recorded(&off)),
            &evaluation_of(&recorded(&off), actual),
        )
        .is_some()
    };
    assert!(fires(&[], &on));
    assert!(
        !fires(&[LanguageFeature::SqlGraphPathType], &on),
        "a case that switched the feature on records the listing the service answers",
    );
    assert!(
        !fires(&[], &on.replace("1:8]", "1:9]")),
        "the position is part of the sentence",
    );
    assert!(
        !fires(&[], &on.replace("BYTES || ([BYTES", "STRING || ([STRING")),
        "only the GRAPH_PATH signature may differ",
    );
    assert!(
        !fires(&[], &format!("{on}\n  Signature: OTHER")),
        "nothing may follow the GRAPH_PATH signature's own mismatch",
    );
}

#[cfg(test)]
fn case_with_only(features: &[LanguageFeature], expected: Expected) -> Case {
    let config = crate::analyzer::corpus::Config {
        features: features.iter().copied().collect(),
        ..Default::default()
    };
    Case {
        config,
        ..case_for("", expected, ProductMode::Internal)
    }
}

#[test]
fn recorded_gate_sentences_never_excuse_inputs_bigquery_refuses_for_another_reason() {
    let catalog = crate::reference::catalog::sample_catalog();
    for (sql, recorded, real_bigquery) in [
        (
            "select cast(123 as time)\n",
            "ERROR: Type not found: time [at 1:20]",
            "ERROR: Invalid cast from INT64 to TIME [at 1:13]",
        ),
        (
            "select cast(NUMERIC '0' as bool);\n",
            "ERROR: NUMERIC literals are not supported [at 1:13]",
            "ERROR: Invalid cast from NUMERIC to BOOL [at 1:13]",
        ),
        (
            "SELECT NUMERIC 'abc'\n",
            "ERROR: NUMERIC literals are not supported [at 1:8]",
            "ERROR: Invalid NUMERIC literal: \"abc\" [at 1:8]",
        ),
        (
            "SELECT BIGNUMERIC 'abc'\n",
            "ERROR: BIGNUMERIC literals are not supported [at 1:8]",
            "ERROR: Invalid BIGNUMERIC literal: \"abc\" [at 1:8]",
        ),
        (
            "SELECT DECIMAL ''\n",
            "ERROR: DECIMAL literals are not supported [at 1:8]",
            "ERROR: Invalid DECIMAL literal: \"\" [at 1:8]",
        ),
        (
            "SELECT BIGDECIMAL ''\n",
            "ERROR: BIGDECIMAL literals are not supported [at 1:8]",
            "ERROR: Invalid BIGDECIMAL literal: \"\" [at 1:8]",
        ),
        (
            "select interval concat(\"1\", \"2\") month\n",
            "ERROR: Unexpected INTERVAL expression [at 1:8]",
            "ERROR: Invalid interval literal. Expected INTERVAL keyword to be followed by an \
             INT64 expression or STRING literal [at 1:17]",
        ),
        (
            "select saFE.Concav('abc')\n",
            "ERROR: Function calls with SAFE are not supported [at 1:8]",
            "ERROR: Function not found: Concav; Did you mean saFE.concat? [at 1:8]",
        ),
        (
            "select safe.apply(sqrt(-10), x->sqrt(x))\n",
            "ERROR: Function calls with SAFE are not supported [at 1:8]",
            "ERROR: Function not found: apply [at 1:8]",
        ),
        (
            "select safe.`if`(true, 1, 2)\n",
            "ERROR: Function calls with SAFE are not supported [at 1:8]",
            "ERROR: SAFE with function if is not supported.",
        ),
    ] {
        let expected = Expected::error(recorded);
        let case = Case {
            sql: sql.to_string(),
            ..case_with_only(&[], expected.clone())
        };
        let evaluation = crate::analyzer::outcome::evaluate(&case, &catalog, None);
        assert_eq!(
            evaluation.actual, real_bigquery,
            "{sql}: the corpus records a feature-off gate sentence here, but real_bigquery \
             refuses the input for another reason; our refusal is what keeps the gate rule \
             from substituting an acceptance",
        );
        assert!(
            recorded_gate_error_for_a_feature_bigquery_has(&case, &evaluation).is_none(),
            "{sql}",
        );
        assert!(
            recorded_gate_error_for_a_feature_bigquery_has(
                &case,
                &evaluation_of(&expected, crate::analyzer::outcome::RESOLVED_SUCCESSFULLY),
            )
            .is_some(),
            "{sql}: the gate rule would excuse an acceptance here, which is why our refusal is \
             pinned",
        );
    }
}

#[test]
fn a_lateral_reference_is_excused_only_on_a_select_list_name_under_the_feature() {
    let feature = LanguageFeature::LateralColumnReferences;
    assert!(
        !feature.enabled(),
        "this rule excuses only cases that turned on a feature BigQuery lacks",
    );
    let tree = Expected::Tree("QueryStmt\n+-output_column_list=".to_string());
    let fires = |sql: &str, actual: &str, turned_on: bool| {
        let mut case = case_with_only(&[], tree.clone());
        case.sql = sql.to_string();
        if turned_on {
            case.config.features.insert(feature);
        }
        lateral_reference_bigquery_lacks(&case, &evaluation_of(&tree, actual)).is_some()
    };
    let explicit = "SELECT x.field1 AS b, b+rand() AS c FROM (SELECT STRUCT(1 AS field1) AS x) \
                    GROUP BY x.field1, b";
    let implicit = "SELECT x.field1, SUM(field1)\nFROM (SELECT STRUCT(1 AS field1, 2 AS field2) \
                    AS x)\nGROUP BY x\n";
    let expanded = "SELECT x2.*\nFROM\n  (SELECT STRUCT(1 AS field1, 2 AS field2) AS x2)\nWHERE \
                    field1=1\n";
    let retyped = "SELECT\n  (SELECT AS STRUCT\n    s.*,\n    rand() AS s\n   FROM (SELECT 1 AS \
                   x, 2 AS y) AS inner_t\n   WHERE s < x\n  )\nFROM (SELECT STRUCT(1 AS x, 2 AS \
                   y) AS s) AS outer_t\n";
    let mismatch = "ERROR: No matching signature for operator < for argument types: STRUCT<x \
                    INT64, y INT64>, INT64 [at 6:10]";

    assert!(fires(
        explicit,
        "ERROR: Unrecognized name: b [at 1:23]",
        true
    ));
    assert!(fires(
        implicit,
        "ERROR: Unrecognized name: field1 [at 1:22]",
        true
    ));
    assert!(fires(
        expanded,
        "ERROR: Unrecognized name: field1 [at 4:7]",
        true
    ));
    assert!(fires(retyped, mismatch, true));

    assert!(
        !fires(explicit, "ERROR: Unrecognized name: b [at 1:23]", false),
        "with the feature off the recording is BigQuery's configuration, so nothing is excused",
    );
    assert!(
        !fires(explicit, "ERROR: Unrecognized name: b", true),
        "an unpositioned refusal does not sit on the reference",
    );
    assert!(
        !fires(explicit, "ERROR: Unrecognized name: b [at 1:22]", true),
        "the position must be the reference's own",
    );
    for x in ["1:8", "1:85"] {
        assert!(
            !fires(
                explicit,
                &format!("ERROR: Unrecognized name: x [at {x}]"),
                true
            ),
            "x at {x} names the FROM subquery's column, which no select-list item outputs",
        );
    }
    assert!(
        !fires(explicit, "ERROR: Column b is ambiguous [at 1:23]", true),
        "only the two sentences a missing lateral reference was measured to produce",
    );
    assert!(
        !fires(
            "SELECT a + 1 AS b, b + 1 AS a FROM (SELECT 1 AS a, 10 AS b)",
            "ERROR: Unrecognized name: b [at 1:20]",
            true,
        ),
        "the FROM subquery provides b, so the reference is not lateral; BigQuery accepts this",
    );
    assert!(
        !fires(
            "SELECT b FROM (SELECT 1 AS b)",
            "ERROR: Unrecognized name: b [at 1:8]",
            true,
        ),
        "a column's own name is not a lateral reference; BigQuery accepts this",
    );
    assert!(
        !fires(
            "SELECT a FROM (SELECT 1 AS a) WHERE a < 1.5",
            "ERROR: No matching signature for operator < for argument types: INT64, DOUBLE \
             [at 1:37]",
            true,
        ),
        "the WHERE clause reads the FROM column a; BigQuery accepts this",
    );
    assert!(
        fires(
            "SELECT a AS b, (SELECT b) AS c FROM (SELECT 1 AS a)",
            "ERROR: Unrecognized name: b [at 1:24]",
            true,
        ),
        "a subquery in the select list reaches the enclosing select list's alias laterally",
    );
    assert!(
        !fires(
            "SELECT a AS b, (SELECT b FROM (SELECT 1 AS b)) AS c FROM (SELECT 1 AS a)",
            "ERROR: Unrecognized name: b [at 1:24]",
            true,
        ),
        "the subquery's own FROM provides b, so the reference is not lateral",
    );
    assert!(
        !fires(
            "SELECT a AS b FROM (SELECT 1 AS a) GROUP BY b HAVING b > 0 ORDER BY b",
            "ERROR: Unrecognized name: b [at 1:54]",
            true,
        ),
        "HAVING reads select-list aliases without the feature, so a refusal there is not lateral",
    );
    assert!(
        !fires(
            "SELECT x2.field1\nFROM\n  (SELECT STRUCT(1 AS field1, 2 AS field2) AS x2)\nWHERE \
             field2=1\n",
            "ERROR: Unrecognized name: field2 [at 4:7]",
            true,
        ),
        "a struct field is a select-list output only where the select list expands a `.*`",
    );
    assert!(
        !fires(
            "SELECT k + 1 AS j, j + 1 FROM KeyValue t",
            "ERROR: Unrecognized name: j [at 1:20]",
            true,
        ),
        "whether a table provides j is not in the text, so the rule declines",
    );
}
