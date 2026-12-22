//! Asks `googlesql-frontend`, a command-line wrapper of GoogleSQL's parser and analyzer, and
//! compares its answers with ours.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use bigquerysql::dialect::{self, ErrorExt as _};
use bigquerysql::{AnalysisKind, AnalyzeOptions, Error, ErrorKind, QueryParameters, Type};
use serde_json::{Value, json};

use crate::corpus::format::Expected;
use crate::feature::upstream_feature_spec;
use crate::parser::corpus::Root;
use crate::reference::{catalog, dump::upstream_debug_string};

const EXE: &str = "googlesql-frontend";

/// The preset without features, which an empty list of features leaves in place.
const NO_FEATURES: &str = "LANGUAGE_FEATURES_DEFAULT";

/// What separates the trees of [`Root::Multiple`].
pub const STATEMENT_SEPARATOR: &str = "\n\n";

/// One process that answers a request per line.
#[derive(Debug)]
pub struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    features: Vec<String>,
    asked: usize,
}

impl Client {
    /// Runs the reference with BigQuery's features.
    pub fn spawn() -> Client {
        let features = upstream_feature_spec();
        let features = features.split(",+").skip(1);
        let features = features.map(|name| format!("FEATURE_{name}")).collect();
        Client::run(&mut Command::new(EXE), features)
    }

    pub fn run(command: &mut Command, features: Vec<String>) -> Client {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| {
                panic!(
                    "cannot run `{EXE}`: {e}. Install it on PATH from \
                     https://github.com/fornwall/googlesql-frontend."
                )
            });
        Client {
            stdin: child.stdin.take().expect("piped"),
            stdout: BufReader::new(child.stdout.take().expect("piped")),
            child,
            features,
            asked: 0,
        }
    }

    /// The parse tree of `sql` under BigQuery's language options.
    pub fn parse(&mut self, sql: &str, root: Root) -> Expected {
        let mut options = json!({"enabledLanguageFeatures": self.features});
        for (name, values) in language_options() {
            options[name] = json!(values);
        }
        let (kind, request) = match root {
            Root::Statement | Root::Script => (
                "request",
                json!({
                    "sqlStatement": sql,
                    "allowScript": root == Root::Script,
                    "options": options,
                }),
            ),
            Root::Expression | Root::Type | Root::Multiple => (
                "extendedRequest",
                json!({"sql": sql, "root": root.name().to_uppercase(), "options": options}),
            ),
        };
        let body = json!({
            "languageOptionsPreset": {"features": NO_FEATURES},
            (kind): request,
            "renderOptions": {"outputAscExplicitly": true},
        });
        self.ask("parse", sql, &body)
    }

    /// The resolved tree of `sql` over the sample catalog, which GoogleSQL builds for the same
    /// language options, with `parameters`.
    pub fn analyze(&mut self, sql: &str) -> Expected {
        let parameters: Vec<_> = parameters()
            .map(|(name, ty)| json!({"name": name, "type": type_proto(&ty)}))
            .collect();
        let body = json!({
            "namedCatalog": "CATALOG_SAMPLE",
            "languageOptionsPreset": {
                "features": NO_FEATURES,
                "allReservableKeywordsReserved": true,
                "allStatementKindsSupported": true,
            },
            "request": {
                "sqlStatement": sql,
                "options": {
                    "pruneUnusedColumns": true,
                    "defaultTimezone": "UTC",
                    "queryParameters": parameters,
                    "languageOptions": {
                        "productMode": "PRODUCT_EXTERNAL",
                        "enabledLanguageFeatures": self.features,
                    },
                },
            },
        });
        match self.ask("analyze", sql, &body) {
            Expected::Tree(tree) => Expected::Tree(without_float_literal_ids(&tree)),
            error @ Expected::Error(_) => error,
        }
    }

    fn ask(&mut self, operation: &str, sql: &str, body: &Value) -> Expected {
        self.asked += 1;
        let id = self.asked.to_string();
        let request = json!({
            "protocolVersion": 1,
            "id": id,
            "responseOptions": {"omitResponseProto": true},
            (operation): body,
        });
        let mut line = String::new();
        let sent = self.stdin.write_all(format!("{request}\n").as_bytes());
        let read = sent.and_then(|()| self.stdout.read_line(&mut line));
        assert!(
            read.is_ok() && line.ends_with('\n'),
            "`{EXE}` stopped before it answered `{sql}` ({read:?}): {line}"
        );
        let reply: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("`{EXE}` returned malformed JSON for `{sql}`: {e}\n{line}"));
        assert_eq!(reply["id"], *id, "the reply to another request: {line}");
        if let Some(error) = reply.get("error") {
            assert_eq!(error["origin"], "googlesql", "no error about SQL: {line}");
            let text = |name: &str| {
                let text = error[name].as_str();
                text.unwrap_or_else(|| panic!("no {name} in the error for `{sql}`: {line}"))
            };
            let status = match text("statusName") {
                "INVALID_ARGUMENT" => String::new(),
                status => format!("{status}: "),
            };
            let position = error.get("location").map_or_else(String::new, |location| {
                let number = |name: &str| {
                    let number = location[name].as_u64().filter(|number| *number > 0);
                    number.unwrap_or_else(|| panic!("invalid error location for `{sql}`: {line}"))
                };
                format!(" [at {}:{}]", number("line"), number("column"))
            });
            return Expected::Error(format!("ERROR: {status}{}{position}", text("message")));
        }
        let tree = reply[operation]["debugString"].as_str();
        let tree = tree.unwrap_or_else(|| panic!("no tree and no error for `{sql}`: {line}"));
        Expected::Tree(tree.trim_end().to_owned())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The fields of `LanguageOptionsProto` that are lists, apart from the features.
fn language_options() -> [(&'static str, Vec<String>); 3] {
    let names = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect();
    let reserved = dialect::reservable_keyword_names().iter();
    let reserved = reserved.filter(|name| dialect::reserves_keyword(name));
    [
        (
            "reservedKeywords",
            reserved.map(|name| name.to_ascii_uppercase()).collect(),
        ),
        (
            "supportedGenericEntityTypes",
            names(dialect::GENERIC_ENTITY_TYPES),
        ),
        (
            "supportedGenericSubEntityTypes",
            names(dialect::GENERIC_SUB_ENTITY_TYPES),
        ),
    ]
}

/// What [`Client::parse`] asks, for the header of `data/parser/upstream_trees.txt`.
pub fn parse_request() -> String {
    let options = language_options();
    let options = options.map(|(name, values)| format!("{name}={}, ", values.join(",")));
    format!(
        "parse, renderOptions.outputAscExplicitly, languageOptionsPreset.features={NO_FEATURES}, \
         {}enabledLanguageFeatures={}",
        options.concat(),
        upstream_feature_spec(),
    )
}

/// The query parameters of the analyzer tests whose types BigQuery has.
fn parameters() -> impl Iterator<Item = (&'static str, Type)> {
    catalog::parameters().filter(|(_, ty)| {
        let ty = ty.to_string();
        !["INT32", "UINT64", "FLOAT32"]
            .iter()
            .any(|name| ty.contains(name))
    })
}

fn type_proto(ty: &Type) -> Value {
    match ty {
        Type::Array(element) => {
            json!({"typeKind": "TYPE_ARRAY", "arrayType": {"elementType": type_proto(element)}})
        }
        Type::Struct(fields) => {
            let field = |(name, ty): (&Option<String>, &Type)| match name {
                Some(name) => json!({"fieldName": name, "fieldType": type_proto(ty)}),
                None => json!({"fieldType": type_proto(ty)}),
            };
            let fields = fields.iter().map(|f| field((&f.name, &f.ty)));
            let fields: Vec<_> = fields.collect();
            json!({"typeKind": "TYPE_STRUCT", "structType": {"field": fields}})
        }
        Type::Float64 => json!({"typeKind": "TYPE_DOUBLE"}),
        ty => json!({"typeKind": format!("TYPE_{ty}")}),
    }
}

/// `tree` without the numbers that GoogleSQL gives its float literals, which our trees lack.
fn without_float_literal_ids(tree: &str) -> String {
    let mut parts = tree.split(", float_literal_id=");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}

/// Our answer to the question of [`Client::analyze`].
pub fn resolved_tree(sql: &str, catalog: &dyn bigquerysql::Catalog) -> Result<String, Error> {
    let parameters = QueryParameters::named(parameters());
    let options = AnalyzeOptions::default().with_query_parameters(parameters);
    let analysis = bigquerysql::analyze_with(sql, catalog, &options)?;
    Ok(upstream_debug_string(analysis.statement()))
}

/// How our answer compares with GoogleSQL's, by the names that the `KNOWN` lines of
/// `tests/upstream_analyze/cases.txt` have.
pub fn compare(ours: &Result<String, Error>, theirs: &Expected) -> &'static str {
    use AnalysisKind::{BigQueryRestriction, InvalidColumnDefault, ScriptStepRestriction};
    match (ours, theirs) {
        (Ok(ours), Expected::Tree(theirs)) => {
            let ours = ours.trim_end();
            if ours == theirs {
                "SAME-TREE"
            } else if renumbered_columns(ours) == renumbered_columns(theirs) {
                "IDS-DIFFER"
            } else {
                "TREE-DIFFERS"
            }
        }
        (Ok(_), Expected::Error(_)) => "SPURIOUS-ACCEPT",
        (Err(error), theirs) => match (error.kind(), theirs) {
            (ErrorKind::Unsupported, Expected::Tree(_)) => "UNSUPPORTED",
            (ErrorKind::Unsupported, Expected::Error(_)) => "UNSUPPORTED-REJECTED",
            (
                ErrorKind::Analysis(
                    BigQueryRestriction | ScriptStepRestriction | InvalidColumnDefault,
                ),
                Expected::Tree(_),
            ) => "BIGQUERY-RESTRICTION",
            (_, Expected::Tree(_)) => "SPURIOUS-REJECT",
            (_, Expected::Error(theirs)) if error.upstream_string() == *theirs => "SAME-ERROR",
            (_, Expected::Error(_)) => "ERROR-DIFFERS",
        },
    }
}

/// `tree` with its columns numbered in the order they appear.
fn renumbered_columns(tree: &str) -> String {
    let mut numbers = BTreeMap::new();
    let mut parts = tree.split('#');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        let next = numbers.len();
        let number = numbers.entry(&part[..part.len() - rest.len()]);
        out.push_str(&format!("#{}{rest}", number.or_insert(next)));
    }
    out
}

#[test]
fn only_trees_with_the_same_columns_under_other_numbers_have_other_ids() {
    let ours = "\
QueryStmt
+-output_column_list=
| +-$analytic.r#3 AS r [INT64]
+-query=
  +-AnalyticScan
    +-column_list=[KeyValue.Key#1, $analytic.r#3]
    +-partition_by=
    | +-ColumnRef(type=INT64, column=KeyValue.Key#1)
    +-r#3 := AnalyticFunctionCall(GoogleSQL:row_number() -> INT64)
";
    let theirs = ours.trim_end().replace("#3", "#4");
    for (from, to, comparison) in [
        ("#4", "#3", "SAME-TREE"),
        ("", "", "IDS-DIFFER"),
        (
            "    +-partition_by=\n    | +-ColumnRef(type=INT64, column=KeyValue.Key#1)\n",
            "",
            "TREE-DIFFERS",
        ),
        (
            "column=KeyValue.Key#1)",
            "column=KeyValue.Key#4)",
            "TREE-DIFFERS",
        ),
        ("[INT64]", "[STRING]", "TREE-DIFFERS"),
    ] {
        let theirs = Expected::Tree(theirs.replace(from, to));
        assert_eq!(compare(&Ok(ours.to_owned()), &theirs), comparison, "{to}");
    }
}

#[test]
fn float_literal_ids_are_removed() {
    assert_eq!(
        without_float_literal_ids(
            "+-$col1#1 := Literal(type=DOUBLE, value=1.5, float_literal_id=1)\n+-x#2"
        ),
        "+-$col1#1 := Literal(type=DOUBLE, value=1.5)\n+-x#2",
    );
}
