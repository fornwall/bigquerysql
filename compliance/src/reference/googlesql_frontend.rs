//! Asks `googlesql-frontend`, a command-line wrapper of GoogleSQL, and compares its answers with
//! ours.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use bigquerysql::dialect;
use bigquerysql::{AnalyzeOptions, Error, ErrorKind, QueryParameters, Type};
use serde_json::{Value, json};

use crate::corpus::format::Expected;
use crate::feature::upstream_feature_spec;
use crate::parser::corpus::{Root, without_unread_content};
use crate::reference::catalog;
use crate::reference::dump::{upstream_debug_string, upstream_error, without_omitted_fields};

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
            .map_tree(without_unread_content)
    }

    /// The resolved tree of `sql` over the sample catalog, with `parameters`.
    pub fn analyze(&mut self, sql: &str) -> Expected {
        let parameters: Vec<_> = catalog::parameters()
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
        let answer = catalog::with_bigquery_types(&self.ask("analyze", sql, &body));
        catalog::with_declared_names(answer).map_tree(without_omitted_fields)
    }

    fn ask(&mut self, operation: &str, sql: &str, body: &Value) -> Expected {
        let request = json!({
            "protocolVersion": 1,
            "id": "1",
            "responseOptions": {"omitResponseProto": true},
            (operation): body,
        });
        let mut line = String::new();
        let sent = self.stdin.write_all(format!("{request}\n").as_bytes());
        let read = sent.and_then(|()| self.stdout.read_line(&mut line));
        let reply: Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("`{EXE}` gave no reply to `{sql}` ({read:?}, {e}): {line}"));
        if let Some(tree) = reply[operation]["debugString"].as_str() {
            return Expected::Tree(tree.trim_end().to_owned());
        }
        let error = &reply["error"];
        let (Some("googlesql"), Some(status), Some(message)) = (
            error["origin"].as_str(),
            error["statusName"].as_str(),
            error["message"].as_str(),
        ) else {
            panic!("no tree and no error about `{sql}`: {line}");
        };
        let mut text = "ERROR: ".to_owned();
        if status != "INVALID_ARGUMENT" {
            text += &format!("{status}: ");
        }
        text += message;
        if let Some(location) = error.get("location") {
            text += &format!(" [at {}:{}]", location["line"], location["column"]);
        }
        Expected::Error(text)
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
    [
        ("reservedKeywords", names(dialect::RESERVED_KEYWORDS)),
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

/// Our answer to the question of [`Client::analyze`].
pub fn resolved_tree(sql: &str, catalog: &dyn bigquerysql::Catalog) -> Result<String, Error> {
    let parameters = QueryParameters::named(catalog::parameters());
    let options = AnalyzeOptions {
        query_parameters: parameters,
        in_script_or_session: true,
        ..AnalyzeOptions::default()
    };
    let analysis = bigquerysql::analyze_with(sql, catalog, &options)?;
    Ok(upstream_debug_string(analysis.statement()))
}

/// How our answer compares, by the names in the `KNOWN` lines of `upstream_analyze/cases.txt`.
pub fn compare(ours: &Result<String, Error>, theirs: &Expected) -> &'static str {
    match (ours, theirs) {
        (Ok(ours), Expected::Tree(theirs)) => {
            if renumbered(ours.trim_end()) == renumbered(theirs) {
                "SAME-TREE"
            } else {
                "TREE-DIFFERS"
            }
        }
        (Ok(_), Expected::Error(_)) => "SPURIOUS-ACCEPT",
        (Err(error), theirs) => match (error.kind(), theirs) {
            (ErrorKind::Unsupported, Expected::Tree(_)) => "UNSUPPORTED",
            (ErrorKind::Unsupported, Expected::Error(_)) => "UNSUPPORTED-REJECTED",
            (_, Expected::Tree(_)) => "SPURIOUS-REJECT",
            (_, Expected::Error(theirs)) if upstream_error(error) == *theirs => "SAME-ERROR",
            (_, Expected::Error(_)) => "ERROR-DIFFERS",
        },
    }
}

/// `tree` with its columns and unnamed parts numbered in the order they appear.
pub fn renumbered(tree: &str) -> String {
    let mut out = tree.to_owned();
    for prefix in ["#", "$subquery", "$unnest", "$element"] {
        let mut numbers = BTreeMap::new();
        let mut parts = out.split(prefix);
        let mut renumbered = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
            let next = numbers.len();
            let number = numbers.entry(&part[..part.len() - rest.len()]);
            renumbered.push_str(&format!("{prefix}{}{rest}", number.or_insert(next)));
        }
        out = renumbered;
    }
    out
}

#[test]
fn trees_with_the_same_columns_under_other_numbers_are_the_same() {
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
        ("", "", "SAME-TREE"),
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
