use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const EXE: &str = "googlesql-frontend";

const ALL_RESERVABLE_KEYWORDS: &str = "\"allReservableKeywordsReserved\":true";

const NO_FEATURES_PRESET: &str = "LANGUAGE_FEATURES_DEFAULT";

pub const MULTIPLE_STATEMENT_SEPARATOR: &str = "\n\n";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ParseRoot {
    Statement,
    Script,
    Expression,
    Type,
    Multiple,
}

impl ParseRoot {
    pub fn name(self) -> &'static str {
        match self {
            ParseRoot::Statement => "statement",
            ParseRoot::Script => "script",
            ParseRoot::Expression => "expression",
            ParseRoot::Type => "type",
            ParseRoot::Multiple => "parse_multiple",
        }
    }

    fn extended_root(self) -> &'static str {
        match self {
            ParseRoot::Expression => "EXPRESSION",
            ParseRoot::Type => "TYPE",
            ParseRoot::Multiple => "PARSE_MULTIPLE",
            ParseRoot::Statement | ParseRoot::Script => panic!(
                "statement and script roots use `parse.request` and `allowScript`; \
                 `parse.extendedRequest.root` accepts only EXPRESSION, TYPE and PARSE_MULTIPLE \
                 (measured with `{EXE}` on 2026-08-03)"
            ),
        }
    }
}

#[derive(Debug)]
pub enum Answer {
    Dump(String),
    Rejected(String),
}

#[derive(Debug)]
pub struct QueryParameter {
    pub name: String,
    pub type_proto_json: String,
}

#[derive(Debug)]
pub struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    asked: usize,
}

impl Client {
    /// The reference binary takes options in its JSON requests and accepts no
    /// command-line flags.
    pub fn spawn() -> Client {
        Client::spawn_command(Command::new(EXE))
    }

    pub fn spawn_command(mut command: Command) -> Client {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap_or_else(|e| panic!("{}", cannot_run(&e.to_string())));
        let stdin = child.stdin.take().expect("piped");
        let stdout = BufReader::new(child.stdout.take().expect("piped"));
        Client {
            child,
            stdin,
            stdout,
            asked: 0,
        }
    }

    pub fn parse(&mut self, sql: &str, root: ParseRoot, features: &[String]) -> Answer {
        let options = bigquery_language_options(features);
        let target = match root {
            ParseRoot::Statement => format!(
                "\"request\":{{\"sqlStatement\":{},\"options\":{options}}}",
                json::quote(sql)
            ),
            ParseRoot::Script => format!(
                "\"request\":{{\"sqlStatement\":{},\"allowScript\":true,\"options\":{options}}}",
                json::quote(sql)
            ),
            extended => format!(
                "\"extendedRequest\":{{\"sql\":{},\"root\":\"{}\",\"options\":{options}}}",
                json::quote(sql),
                extended.extended_root(),
            ),
        };
        let operation = format!(
            "\"parse\":{{\"languageOptionsPreset\":{{\"features\":\"{NO_FEATURES_PRESET}\"}},\
             {target},\"renderOptions\":{{\"outputAscExplicitly\":true}}}}"
        );
        self.ask(sql, "parse", &operation)
    }

    /// The sample catalog is built under the features this asks for, so asking under
    /// `LANGUAGE_FEATURES_MAXIMUM` would compare a tree GoogleSQL builds for a language
    /// BigQuery does not speak. The list is the one `parse` sends.
    pub fn analyze_with_sample_catalog(
        &mut self,
        sql: &str,
        parameters: &[QueryParameter],
        features: &[String],
    ) -> Answer {
        let query_parameters = parameters
            .iter()
            .map(|p| {
                assert!(
                    !p.type_proto_json.contains(['\n', '\r']),
                    "parameter `{}` contains a line terminator in its type JSON: `{}`. \
                     The reference protocol requires one request per line; build type JSON \
                     from `json::quote`d parts.",
                    p.name,
                    p.type_proto_json
                );
                format!(
                    "{{\"name\":{},\"type\":{}}}",
                    json::quote(&p.name),
                    p.type_proto_json
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let enabled = json::string_array(features.iter().map(String::as_str));
        let operation = format!(
            "\"analyze\":{{\"namedCatalog\":\"CATALOG_SAMPLE\",\
             \"languageOptionsPreset\":{{\"features\":\"{NO_FEATURES_PRESET}\",\
             {ALL_RESERVABLE_KEYWORDS},\"allStatementKindsSupported\":true}},\
             \"request\":{{\"sqlStatement\":{},\"options\":{{\
             \"pruneUnusedColumns\":true,\
             \"defaultTimezone\":\"UTC\",\
             \"queryParameters\":[{query_parameters}],\
             \"languageOptions\":{{\"productMode\":\"PRODUCT_EXTERNAL\",\
             \"enabledLanguageFeatures\":{enabled}}}}}}}}}",
            json::quote(sql),
        );
        self.ask(sql, "analyze", &operation)
    }

    fn ask(&mut self, sql: &str, operation: &str, body: &str) -> Answer {
        self.asked += 1;
        let id = self.asked.to_string();
        let request = format!(
            "{{\"protocolVersion\":1,\"id\":\"{id}\",\
             \"responseOptions\":{{\"omitResponseProto\":true}},{body}}}\n"
        );
        self.stdin
            .write_all(request.as_bytes())
            .and_then(|()| self.stdin.flush())
            .unwrap_or_else(|e| panic!("{}", self.died(sql, &format!("writing the request: {e}"))));

        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .unwrap_or_else(|e| panic!("{}", self.died(sql, &format!("reading the reply: {e}"))));
        assert!(
            read > 0,
            "{}",
            self.died(sql, "it closed its output without answering")
        );
        assert!(
            line.ends_with('\n'),
            "{}",
            self.died(
                sql,
                &format!(
                    "it closed its output {read} bytes into a reply that never ended in a \
                     newline. Those bytes are the front of a reply and not a reply: the id it \
                     echoes is at the front and still matches, and a `debugString` cut short \
                     reads as a shorter tree, so taking this as an answer would report the \
                     tool's own death as a divergence in bigquerysql. The fragment was: {line}"
                )
            )
        );

        let reply: serde_json::Value = serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("`{EXE}` returned malformed JSON for `{sql}`: {e}\n{line}"));
        let echoed = reply["id"].as_str();
        assert!(
            echoed == Some(id.as_str()),
            "`{EXE}` answered `{sql}` with id {echoed:?}; expected {id}. \
             The reply belongs to another request: {line}"
        );

        if let Some(error) = reply.get("error") {
            let message = error["message"].as_str().unwrap_or_else(|| {
                panic!("`{EXE}` returned an error without a string message for `{sql}`: {line}")
            });
            let origin = error["origin"].as_str().unwrap_or_default();
            assert_eq!(
                origin, "googlesql",
                "`{EXE}` refused `{sql}` at the {origin:?} layer: {message}. \
                 Only a googlesql error is a SQL verdict."
            );
            let status = error["statusName"].as_str().unwrap_or_else(|| {
                panic!(
                    "`{EXE}` refused `{sql}` with no `statusName`: {line}\n\
                     Cannot distinguish INVALID_ARGUMENT from a tool failure."
                )
            });
            let named = match status {
                "INVALID_ARGUMENT" => String::new(),
                other => format!("{other}: "),
            };
            let at = match error.get("location") {
                Some(location) => {
                    let (Some(line), Some(column)) = (
                        location["line"].as_u64().filter(|n| *n > 0),
                        location["column"].as_u64().filter(|n| *n > 0),
                    ) else {
                        panic!(
                            "`{EXE}` returned an invalid error location for `{sql}`: {location}"
                        );
                    };
                    format!(" [at {line}:{column}]")
                }
                None => String::new(),
            };
            return Answer::Rejected(format!("ERROR: {named}{message}{at}"));
        }
        let dump = reply[operation]["debugString"].as_str().unwrap_or_else(|| {
            panic!(
                "`{EXE}` answered `{sql}` with neither an error nor a {operation}.debugString: \
                 {line}"
            )
        });
        Answer::Dump(dump.trim_end().to_string())
    }

    fn died(&mut self, sql: &str, how: &str) -> String {
        let status = self.child.try_wait().ok().flatten();
        format!(
            "`{EXE}` stopped answering while asked about `{sql}` — {how} (exit status \
             {status:?}). One process serves the whole run, so every later case is lost with \
             it; its own diagnostics went to this process's stderr."
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn cannot_run(error: &str) -> String {
    format!(
        "cannot run `{EXE}`: {error}\n\
         This harness compares against the reference implementation, so it needs `{EXE}` on \
         PATH — install it from https://github.com/fornwall/googlesql-frontend."
    )
}

pub fn reserved_keywords() -> Vec<String> {
    bigquerysql::dialect::reservable_keyword_names()
        .iter()
        .filter(|lower| bigquerysql::dialect::reserves_keyword(lower))
        .map(|lower| lower.to_ascii_uppercase())
        .collect()
}

fn bigquery_option_lists() -> Vec<(&'static str, Vec<String>)> {
    let names = |list: &[&str]| list.iter().map(|name| (*name).to_string()).collect();
    vec![
        ("reservedKeywords", reserved_keywords()),
        (
            "supportedGenericEntityTypes",
            names(bigquerysql::dialect::GENERIC_ENTITY_TYPES),
        ),
        (
            "supportedGenericSubEntityTypes",
            names(bigquerysql::dialect::GENERIC_SUB_ENTITY_TYPES),
        ),
    ]
}

fn bigquery_language_options(features: &[String]) -> String {
    let mut fields = vec![format!(
        "\"enabledLanguageFeatures\":{}",
        json::string_array(features.iter().map(String::as_str)),
    )];
    for (field, values) in bigquery_option_lists() {
        fields.push(format!(
            "{}:{}",
            json::quote(field),
            json::string_array(values.iter().map(String::as_str)),
        ));
    }
    format!("{{{}}}", fields.join(","))
}

pub fn parse_request_description(feature_spec: &str) -> String {
    let mut described = vec![
        "parse".to_string(),
        "renderOptions.outputAscExplicitly".to_string(),
        format!("languageOptionsPreset.features={NO_FEATURES_PRESET}"),
    ];
    for (field, values) in bigquery_option_lists() {
        described.push(format!("{field}={}", values.join(",")));
    }
    described.push(format!("enabledLanguageFeatures={feature_spec}"));
    described.join(", ")
}

pub fn feature_enum_names(spec: &str) -> Vec<String> {
    let mut names = Vec::new();
    for item in spec.split(',') {
        let item = item.trim();
        if item.is_empty() || item == "NONE" {
            continue;
        }
        let name = item.strip_prefix('+').unwrap_or_else(|| {
            panic!(
                "a feature spec item reads `+NAME`, and `{item}` does not. The spec is upstream's \
                 own `--enabled_language_features` spelling, which this converts to the \
                 `LanguageFeature` enum names the JSON protocol takes."
            )
        });
        names.push(format!("FEATURE_{name}"));
    }
    names
}

pub mod json {
    pub fn quote(text: &str) -> String {
        serde_json::to_string(text).expect("JSON string serialization cannot fail")
    }

    pub fn string_array<'a>(items: impl Iterator<Item = &'a str>) -> String {
        serde_json::to_string(&items.collect::<Vec<_>>())
            .expect("JSON string array serialization cannot fail")
    }
}
