#![forbid(unsafe_code)]

use bigquerysql as fe;
use bigquerysql::{
    AnalysisKind, AnalyzeOptions, ErrorKind, QueryParameters, Type, types::StructField,
};
use bigquerysql_compliance::harness::report::diff_block;
use bigquerysql_compliance::reference::dump::upstream_debug_string;
use bigquerysql_compliance::reference::googlesql_frontend::{
    self, Client, QueryParameter, feature_enum_names,
};
use bigquerysql_compliance::reference::{catalog, parameters};
use fe::dialect::ErrorExt as _;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

fn cases_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/upstream_analyze/cases.txt")
}

/// Exclude parameters with types unavailable under `PRODUCT_EXTERNAL` and
/// `FEATURE_DISABLE_FLOAT32`; they would reject the request before SQL analysis.
const PARAMETERS_THE_REQUESTED_LANGUAGE_REFUSES: &[(&str, &str)] = &[
    ("test_param_int32", "INT32"),
    ("test_param_uint32", "UINT32"),
    ("test_param_uint64", "UINT64"),
    ("test_param_float", "FLOAT32"),
    ("test_param_struct", "STRUCT<a INT32, b STRING>"),
    ("test_param_array", "ARRAY<INT32>"),
    ("test_param_array_float", "ARRAY<FLOAT32>"),
];

fn declared_environment() -> Vec<(&'static str, Type)> {
    parameters::declared()
        .into_iter()
        .filter(|(name, _)| {
            !PARAMETERS_THE_REQUESTED_LANGUAGE_REFUSES
                .iter()
                .any(|(refused, _)| refused == name)
        })
        .collect()
}

fn declared_parameters() -> QueryParameters {
    QueryParameters::named(declared_environment())
}

fn features() -> Vec<String> {
    feature_enum_names(&bigquerysql_compliance::feature::upstream_feature_spec())
}

fn query_parameters() -> Vec<QueryParameter> {
    declared_environment()
        .into_iter()
        .map(|(name, ty)| QueryParameter {
            name: name.to_string(),
            type_proto_json: type_proto(&ty),
        })
        .collect()
}

fn type_proto(ty: &Type) -> String {
    let simple = |kind: &str| format!("{{\"typeKind\":\"{kind}\"}}");
    match ty {
        Type::Bool => simple("TYPE_BOOL"),
        Type::Int32 => simple("TYPE_INT32"),
        Type::Int64 => simple("TYPE_INT64"),
        Type::Uint32 => simple("TYPE_UINT32"),
        Type::Uint64 => simple("TYPE_UINT64"),
        Type::Float32 => simple("TYPE_FLOAT"),
        Type::Float64 => simple("TYPE_DOUBLE"),
        Type::String => simple("TYPE_STRING"),
        Type::Bytes => simple("TYPE_BYTES"),
        Type::Date => simple("TYPE_DATE"),
        Type::Timestamp => simple("TYPE_TIMESTAMP"),
        Type::Numeric => simple("TYPE_NUMERIC"),
        Type::BigNumeric => simple("TYPE_BIGNUMERIC"),
        Type::Json => simple("TYPE_JSON"),
        Type::Array(element) => format!(
            "{{\"typeKind\":\"TYPE_ARRAY\",\"arrayType\":{{\"elementType\":{}}}}}",
            type_proto(element)
        ),
        Type::Struct(fields) => {
            let fields = fields
                .iter()
                .map(|StructField { name, ty }| {
                    let named = name.as_deref().map_or_default(|n| {
                        format!("\"fieldName\":{},", googlesql_frontend::json::quote(n))
                    });
                    format!("{{{named}\"fieldType\":{}}}", type_proto(ty))
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("{{\"typeKind\":\"TYPE_STRUCT\",\"structType\":{{\"field\":[{fields}]}}}}")
        }
        other => panic!("{other:?} has no TypeProto spelling here.",),
    }
}

#[test]
fn the_parameter_environment_is_every_standard_parameter_the_requested_language_admits() {
    let declared = parameters::declared();
    let sent = query_parameters();
    assert_eq!(
        sent.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        declared_environment()
            .iter()
            .map(|(n, _)| *n)
            .collect::<Vec<_>>(),
        "local and reference parameter lists must match",
    );
    for (name, why) in PARAMETERS_THE_REQUESTED_LANGUAGE_REFUSES {
        assert!(
            declared.iter().any(|(n, _)| n == name),
            "{name} is not one of upstream's standard query parameters",
        );
        assert!(
            !sent.iter().any(|p| p.name == *name),
            "{name} is both declared and listed as refused ({why})",
        );
    }
    assert_eq!(
        declared.len(),
        sent.len() + PARAMETERS_THE_REQUESTED_LANGUAGE_REFUSES.len(),
        "a standard parameter is neither declared nor listed as refused.",
    );
    assert_eq!(
        type_proto(&Type::Struct(
            vec![
                StructField {
                    name: Some("a".to_string()),
                    ty: Type::Int32,
                },
                StructField {
                    name: None,
                    ty: Type::Array(std::sync::Arc::new(Type::String)),
                },
            ]
            .into()
        )),
        "{\"typeKind\":\"TYPE_STRUCT\",\"structType\":{\"field\":[\
         {\"fieldName\":\"a\",\"fieldType\":{\"typeKind\":\"TYPE_INT32\"}},\
         {\"fieldType\":{\"typeKind\":\"TYPE_ARRAY\",\"arrayType\":\
         {\"elementType\":{\"typeKind\":\"TYPE_STRING\"}}}}]}}",
        "an anonymous struct field carries no `fieldName` at all rather than an empty one",
    );
}

struct Answer {
    text: String,
    kind: Kind,
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Tree,
    Rejected,
    Unsupported,
    ProductRestriction,
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Verdict {
    Match,
    MatchRejected,
    IdsDiffer,
    TreeDiffers,
    ErrorDiffers,
    Unsupported,
    UnsupportedButRejected,
    SpuriousAccept,
    SpuriousReject,
    ProductRestriction,
}

impl Verdict {
    /// Every verdict; `from_known_tag` refuses a tag missing from it.
    const ALL: [Verdict; 10] = [
        Verdict::Match,
        Verdict::MatchRejected,
        Verdict::IdsDiffer,
        Verdict::TreeDiffers,
        Verdict::ErrorDiffers,
        Verdict::Unsupported,
        Verdict::UnsupportedButRejected,
        Verdict::SpuriousAccept,
        Verdict::SpuriousReject,
        Verdict::ProductRestriction,
    ];

    fn known_tag(self) -> Option<&'static str> {
        match self {
            Verdict::Match | Verdict::MatchRejected => None,
            Verdict::IdsDiffer => Some("IDS-DIFFER"),
            Verdict::TreeDiffers => Some("TREE-DIFFERS"),
            Verdict::ErrorDiffers => Some("ERROR-DIFFERS"),
            Verdict::Unsupported => Some("UNSUPPORTED"),
            Verdict::UnsupportedButRejected => Some("UNSUPPORTED-REJECTED"),
            Verdict::SpuriousAccept => Some("SPURIOUS-ACCEPT"),
            Verdict::SpuriousReject => Some("SPURIOUS-REJECT"),
            Verdict::ProductRestriction => Some("PRODUCT-RESTRICTION"),
        }
    }

    fn from_known_tag(tag: &str) -> Option<Verdict> {
        Verdict::ALL
            .iter()
            .copied()
            .find(|v| v.known_tag() == Some(tag))
    }

    fn every_known_tag() -> String {
        Verdict::ALL
            .iter()
            .filter_map(|v| v.known_tag())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn label(self) -> &'static str {
        match self {
            Verdict::Match => "MATCH",
            Verdict::MatchRejected => "SAME REJECTION (agreed message, no tree compared)",
            Verdict::IdsDiffer => "DIFF (column ids only)",
            Verdict::TreeDiffers => "DIFF (resolved tree)",
            Verdict::ErrorDiffers => "DIFF (analysis error)",
            Verdict::Unsupported => "UNSUPPORTED (upstream resolves it)",
            Verdict::UnsupportedButRejected => {
                "UNSUPPORTED, BUT UPSTREAM REJECTS IT (should be an analysis error)"
            }
            Verdict::SpuriousAccept => "SPURIOUS ACCEPT (upstream rejects it)",
            Verdict::SpuriousReject => "SPURIOUS REJECT (upstream resolves it)",
            Verdict::ProductRestriction => {
                "PRODUCT RESTRICTION (upstream resolves it, the service refuses it)"
            }
        }
    }
}

fn classify(ours: &Answer, theirs: &Answer) -> Verdict {
    match (ours.kind, theirs.kind) {
        (Kind::Tree, Kind::Tree) if ours.text == theirs.text => Verdict::Match,
        (Kind::Tree, Kind::Tree)
            if canonical_column_ids(&ours.text) == canonical_column_ids(&theirs.text) =>
        {
            Verdict::IdsDiffer
        }
        (Kind::Tree, Kind::Tree) => Verdict::TreeDiffers,
        (Kind::Rejected, Kind::Rejected) if ours.text == theirs.text => Verdict::MatchRejected,
        (Kind::Rejected, Kind::Rejected) => Verdict::ErrorDiffers,
        (Kind::Unsupported, Kind::Tree) => Verdict::Unsupported,
        (Kind::Unsupported, Kind::Rejected) => Verdict::UnsupportedButRejected,
        (Kind::Tree, Kind::Rejected) => Verdict::SpuriousAccept,
        (Kind::Rejected, Kind::Tree) => Verdict::SpuriousReject,
        (Kind::ProductRestriction, Kind::Tree) => Verdict::ProductRestriction,
        (Kind::ProductRestriction, Kind::Rejected) if ours.text == theirs.text => {
            Verdict::MatchRejected
        }
        (Kind::ProductRestriction, Kind::Rejected) => Verdict::ErrorDiffers,
        (_, Kind::Unsupported) => unreachable!("upstream has no Unsupported"),
        (_, Kind::ProductRestriction) => {
            unreachable!("upstream has no post-resolver product validator")
        }
    }
}

/// The dump with every column id renumbered in order of first appearance. Two
/// trees are equal under it exactly when one id-for-id substitution turns one into
/// the other: which ids an analyzer spent is forgiven, which column a reference
/// names is not, and neither is any other difference in the tree.
fn canonical_column_ids(text: &str) -> String {
    let mut renumbered: BTreeMap<&str, usize> = BTreeMap::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('#') {
        let (head, tail) = rest.split_at(at + 1);
        out.push_str(head);
        let digits = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        if digits > 0 {
            let next = renumbered.len() + 1;
            let id = *renumbered.entry(&tail[..digits]).or_insert(next);
            out.push_str(&id.to_string());
        }
        rest = &tail[digits..];
    }
    out.push_str(rest);
    out
}

struct Known {
    predicts: Verdict,
    reason: String,
}

impl Known {
    fn attribution(&self) -> String {
        format!(
            "  [{} {}]",
            self.predicts.known_tag().expect("a predictable verdict"),
            self.reason
        )
    }
}

struct Case {
    sql: String,
    known: Option<Known>,
}

fn read_known(line: &str, rest: &str) -> Known {
    let (item, _) = rest
        .split_once(": ")
        .unwrap_or_else(|| panic!("{}", known_syntax(line)));
    let (tag, reason) = item
        .trim()
        .split_once(' ')
        .unwrap_or_else(|| panic!("{}", known_syntax(line)));
    Known {
        predicts: Verdict::from_known_tag(tag).unwrap_or_else(|| panic!("{}", known_syntax(line))),
        reason: reason.trim().to_string(),
    }
}

fn known_syntax(line: &str) -> String {
    format!(
        "a KNOWN line reads `KNOWN <VERDICT> <reason>: <sql>`, and this one does not: {line}\n\
         The verdict is one of {} — the one the row predicts, so that a divergence which \
         changes shape is as loud as one that closes. The reason is prose, and `: ` is what \
         separates it from the SQL, so the reason may not contain a colon at all.",
        Verdict::every_known_tag(),
    )
}

fn read_cases(text: &str) -> Vec<Case> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| match line.strip_prefix("KNOWN ") {
            Some(rest) => Case {
                sql: rest
                    .split_once(": ")
                    .unwrap_or_else(|| panic!("{}", known_syntax(line)))
                    .1
                    .trim()
                    .to_string(),
                known: Some(read_known(line, rest)),
            },
            None => Case {
                sql: line.to_string(),
                known: None,
            },
        })
        .collect()
}

fn our_answer(catalog: &dyn bigquerysql::Catalog, options: &AnalyzeOptions, sql: &str) -> Answer {
    match fe::analyze_with(sql, catalog, options) {
        Ok(analysis) => Answer {
            text: upstream_debug_string(analysis.statement())
                .trim_end()
                .to_string(),
            kind: Kind::Tree,
        },
        Err(e) => Answer {
            text: e.upstream_string(),
            kind: match e.kind() {
                ErrorKind::Unsupported => Kind::Unsupported,
                ErrorKind::Analysis(
                    AnalysisKind::ProductRestriction
                    | AnalysisKind::ScriptStepRestriction
                    | AnalysisKind::InvalidColumnDefault,
                ) => Kind::ProductRestriction,
                _ => Kind::Rejected,
            },
        },
    }
}

fn their_answer(client: &mut Client, sql: &str, features: &[String]) -> Answer {
    match client.analyze_with_sample_catalog(sql, &query_parameters(), features) {
        googlesql_frontend::Answer::Dump(text) => Answer {
            text,
            kind: Kind::Tree,
        },
        googlesql_frontend::Answer::Rejected(text) => Answer {
            text,
            kind: Kind::Rejected,
        },
    }
}

#[derive(Default)]
struct Normalizations {
    occurrences: Counts,
    cases: Counts,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
struct Counts {
    float_literal_id: usize,
}

impl Normalizations {
    fn note_case(&mut self, before: Counts) {
        let now = self.occurrences;
        self.cases.float_literal_id += usize::from(now.float_literal_id != before.float_literal_id);
    }
}

fn normalize(text: &str, counts: &mut Counts) -> String {
    let mut out = String::with_capacity(text.len());
    for (n, line) in text.lines().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        out.push_str(&normalize_line(line, counts));
    }
    out
}

fn normalize_line(line: &str, counts: &mut Counts) -> String {
    let mut line = line.to_string();
    while let Some(at) = line.find(", float_literal_id=") {
        let end = line[at + 1..]
            .find([')', ','])
            .map_or(line.len(), |e| at + 1 + e);
        line.replace_range(at..end, "");
        counts.float_literal_id += 1;
    }
    line
}

#[test]
#[ignore = "spawns `googlesql-frontend`: run with `-- --ignored --nocapture`"]
fn resolved_trees_match_the_reference_implementation() {
    let (cases, source) = match std::env::var("UPSTREAM_ANALYZE_SQL") {
        Ok(sql) => (
            vec![Case { sql, known: None }],
            "UPSTREAM_ANALYZE_SQL".to_string(),
        ),
        Err(_) => {
            let path = std::env::var("UPSTREAM_ANALYZE_CASES")
                .map_or_else(|_| cases_path(), PathBuf::from);
            let text = if path == *Path::new("-") {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s).expect("read stdin");
                s
            } else {
                std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
            };
            (read_cases(&text), path.display().to_string())
        }
    };
    assert!(!cases.is_empty(), "no cases to run, from {source}");
    let show = cases.len() == 1;

    let catalog = catalog::sample_catalog();
    let options = AnalyzeOptions::default().with_query_parameters(declared_parameters());
    let mut client = Client::spawn();
    let features = features();
    let mut counts: BTreeMap<Verdict, usize> = BTreeMap::new();
    let mut normalizations = Normalizations::default();
    let mut unexpected: Vec<String> = Vec::new();
    let mut stale: Vec<String> = Vec::new();
    let mut mispredicted: Vec<String> = Vec::new();

    println!("{} case(s) from {source}\n", cases.len());
    for case in &cases {
        let before = normalizations.occurrences;
        let ours = our_answer(&catalog, &options, &case.sql);
        let theirs = their_answer(&mut client, &case.sql, &features);
        let ours = Answer {
            text: normalize(&ours.text, &mut normalizations.occurrences),
            kind: ours.kind,
        };
        assert_eq!(
            normalizations.occurrences, before,
            "`{}`: `normalize` rewrote our own output, which it must never do — it exists \
             to absorb what upstream's dumper prints and this one does not, which is \
             `float_literal_id` and nothing else.",
            case.sql
        );
        let theirs = Answer {
            text: normalize(&theirs.text, &mut normalizations.occurrences),
            kind: theirs.kind,
        };
        normalizations.note_case(before);
        let verdict = classify(&ours, &theirs);
        *counts.entry(verdict).or_default() += 1;

        match (&case.known, verdict) {
            (Some(known), Verdict::Match | Verdict::MatchRejected) => stale.push(format!(
                "`{}` predicts {} for `{}`, and there is none — the gap is closed, so drop the \
                 KNOWN prefix.",
                known.reason,
                known.predicts.label(),
                case.sql,
            )),
            (Some(known), v) if v != known.predicts => mispredicted.push(format!(
                "`{}` predicts {} for `{}`, which now answers {} instead. The row is not stale \
                 and it is not right either: its reason was written about one shape of \
                 divergence and the comparison has taken another, so whatever the row was \
                 pinning has stopped being pinned. Re-read the diff above and either reword the \
                 row for what it now measures or fix what moved",
                known.reason,
                known.predicts.label(),
                case.sql,
                v.label(),
            )),
            (Some(_), _) => {}
            (None, Verdict::Match | Verdict::MatchRejected | Verdict::ProductRestriction) => {}
            (None, _) => unexpected.push(case.sql.clone()),
        }

        if verdict != Verdict::Match || show {
            let attribution = case
                .known
                .as_ref()
                .map_or_else(String::new, Known::attribution);
            println!("=== {} — {}{attribution}", case.sql, verdict.label());
            print!("{}", diff_block(&ours.text, &theirs.text));
            println!("  (- ours, + googlesql)\n");
        }
    }

    println!("-- {} case(s) --", cases.len());
    for (verdict, n) in &counts {
        println!("{n:>5}  {}", verdict.label());
    }
    let (occurrences, in_cases) = (&normalizations.occurrences, &normalizations.cases);
    println!("-- normalized away, as occurrences in case(s) --");
    println!(
        "{:>5} in {:>4}  float_literal_id (upstream's dumper counts float literals; this one \
         keeps the IDs internally but omits them from its dump)",
        occurrences.float_literal_id, in_cases.float_literal_id,
    );

    assert!(
        stale.is_empty(),
        "stale KNOWN row(s) in the case list:\n{}",
        stale.join("\n")
    );
    assert!(
        mispredicted.is_empty(),
        "KNOWN row(s) whose divergence changed shape:\n{}",
        mispredicted.join("\n")
    );
    assert!(
        unexpected.is_empty(),
        "{} unexpected divergence(s). Fix each or record a KNOWN row with its reason. \
         Product restrictions and matching rejections are reported separately:\n{}",
        unexpected.len(),
        unexpected.join("\n")
    );
}

#[test]
fn normalize_strips_float_literal_ids_but_preserves_signatures_and_columns() {
    let mut counts = Counts::default();
    assert_eq!(
        normalize(
            "+-$col1#1 := Literal(type=DOUBLE, value=1.5, float_literal_id=1)",
            &mut counts
        ),
        "+-$col1#1 := Literal(type=DOUBLE, value=1.5)",
        "`float_literal_id` is a counter upstream's dumper prints and ours omits.",
    );
    let signature_markers =
        "+-FunctionCall(GoogleSQL:concat(STRING, repeated(2) STRING) -> STRING)";
    assert_eq!(
        normalize(signature_markers, &mut counts),
        signature_markers,
        "signature markers must be compared verbatim",
    );
    assert_eq!(
        counts,
        Counts {
            float_literal_id: 1
        }
    );

    let untouched = "QueryStmt\n+-output_column_list=\n| +-$query.a#2 AS a [INT64]";
    assert_eq!(normalize(untouched, &mut counts), untouched);
}

#[test]
fn only_a_consistent_column_renumbering_counts_as_ids_differing() {
    let tree = |text: &str| Answer {
        text: text.to_string(),
        kind: Kind::Tree,
    };
    let ours = [
        "QueryStmt",
        "+-output_column_list=",
        "| +-$analytic.r#3 AS r [INT64]",
        "+-query=",
        "  +-AnalyticScan",
        "    +-column_list=[KeyValue.Key#1, $analytic.r#3]",
        "    +-partition_by=",
        "    | +-ColumnRef(type=INT64, column=KeyValue.Key#1)",
        "    +-r#3 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)",
    ]
    .join("\n");
    let ours = ours.as_str();
    let theirs = ours.replace("#3", "#4");
    assert!(classify(&tree(ours), &tree(ours)) == Verdict::Match);
    assert!(classify(&tree(ours), &tree(&theirs)) == Verdict::IdsDiffer);

    let without_partitioning = theirs.replace(
        "    +-partition_by=\n    | +-ColumnRef(type=INT64, column=KeyValue.Key#1)\n",
        "",
    );
    assert_ne!(without_partitioning, theirs);
    assert!(classify(&tree(ours), &tree(&without_partitioning)) == Verdict::TreeDiffers);

    let names_another_column = theirs.replace("column=KeyValue.Key#1)", "column=KeyValue.Key#4)");
    assert_ne!(names_another_column, theirs);
    assert!(classify(&tree(ours), &tree(&names_another_column)) == Verdict::TreeDiffers);

    let other_type = theirs.replace("[INT64]", "[STRING]");
    assert!(classify(&tree(ours), &tree(&other_type)) == Verdict::TreeDiffers);
    assert_eq!(canonical_column_ids("a#12 b#7 a#12 #x"), "a#1 b#2 a#1 #x");
}

#[test]
fn the_case_list_parses_and_holds_each_statement_once() {
    let text = std::fs::read_to_string(cases_path()).expect("the committed case list");
    let cases = read_cases(&text);
    assert!(
        cases.len() > 30,
        "the case list is too thin to be worth running"
    );
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for case in &cases {
        assert!(
            !case.sql.ends_with(';'),
            "one statement per line, without a terminator: {}",
            case.sql
        );
        if let Err(error) = fe::parse(&case.sql)
            && matches!(error.kind(), ErrorKind::Lex | ErrorKind::Parse)
        {
            panic!(
                "invalid SQL in case list: `{}` — {}\n\
                 Check for `: ` inside a KNOWN reason; the first `: ` starts the SQL.",
                case.sql,
                error.upstream_string(),
            );
        }
        *seen.entry(case.sql.as_str()).or_default() += 1;
        if let Some(known) = &case.known {
            assert!(
                known.reason.len() > 8 && !known.reason.contains(':'),
                "expected `KNOWN {} <reason>: <sql>` with a descriptive, colon-free reason; \
                 got `{}`",
                known.predicts.known_tag().expect("a predictable verdict"),
                known.reason,
            );
        }
    }
    let repeated: Vec<&&str> = seen
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(sql, _)| sql)
        .collect();
    assert!(
        repeated.is_empty(),
        "{} duplicate statement(s) in the case list:\n{}",
        repeated.len(),
        repeated
            .iter()
            .map(|sql| format!("  {sql}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
}
