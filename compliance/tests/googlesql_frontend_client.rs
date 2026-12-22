#![forbid(unsafe_code)]

use bigquerysql::dialect::{reservable_keyword_names, reserves_keyword};
use bigquerysql_compliance::corpus::format::Expected;
use bigquerysql_compliance::parser::corpus::Root;
use bigquerysql_compliance::reference::googlesql_frontend::Client;
use std::process::Command;

/// What the client reads from a process that prints `reply`: a tree or an error, or the message
/// of the panic.
fn answer(reply: &str) -> String {
    let client = std::panic::catch_unwind(|| {
        let mut command = Command::new("sh");
        command.args(["-c", "read -r request; printf %s \"$REPLY_TEXT\""]);
        let mut client = Client::run(command.env("REPLY_TEXT", reply), Vec::new());
        client.parse("SELECT 1", Root::Statement)
    });
    match client {
        Ok(answer) => answer.text().to_owned(),
        Err(panic) => *panic.downcast::<String>().expect("a message"),
    }
}

#[test]
fn a_reply_is_a_tree_or_an_error_about_the_sql() {
    for (reply, expected) in [
        (
            r#"{"protocolVersion":1,"id":"1","parse":{"debugString":"A [0-18]\n  B('}}}}') [7-13]\n"}}"#,
            "A [0-18]\n  B('}}}}') [7-13]",
        ),
        (
            r#"{"id":"1","debugString":"TOP-LEVEL","parse":{"debugString":"A"}}"#,
            "A",
        ),
        (
            r#"{"id":"1","parse":{"response":{"image":"SELECT '}}}}' AS x","nested":[1,2,{"debugString":"decoy ]}"}]},"debugString":"A"}}"#,
            "A",
        ),
        (
            r#"{"id":"1","parse":{"debugString":"one\ttwo\nthree \u00e9 \ud83d\ude00 \"q\""}}"#,
            "one\ttwo\nthree é 😀 \"q\"",
        ),
        (
            r#"{"id":"1","error":{"origin":"googlesql","statusCode":3,"statusName":"INVALID_ARGUMENT","message":"Syntax error: Unexpected \"]\"","inputLine":1,"operation":"parse","location":{"line":1,"column":8,"byteOffset":7,"filename":""}}}"#,
            "ERROR: Syntax error: Unexpected \"]\" [at 1:8]",
        ),
        (
            r#"{"id":"1","error":{"origin":"googlesql","statusName":"INVALID_ARGUMENT","message":"no position"}}"#,
            "ERROR: no position",
        ),
        (
            r#"{"id":"1","error":{"origin":"googlesql","statusName":"UNIMPLEMENTED","message":"Statement not supported","location":{"line":1,"column":1}}}"#,
            "ERROR: UNIMPLEMENTED: Statement not supported [at 1:1]",
        ),
    ] {
        assert_eq!(answer(&format!("{reply}\n")), expected);
    }
}

#[test]
fn a_reply_that_is_neither_panics() {
    let at = |location: &str| {
        format!(
            r#"{{"id":"1","error":{{"origin":"googlesql","statusName":"INVALID_ARGUMENT","message":"x","location":{location}}}}}"#
        )
    };
    for (reply, message) in [
        ("", "stopped before it answered"),
        (
            r#"{"id":"1","parse":{"debugString":"QueryStatement [0-8]"#,
            "stopped before it answered",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"forged\"}\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"unterminated\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"\\é\"}}\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"\\ud83dA\"}}\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"\\ud83d\\u0041\"}}\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"valid\"},\"ignored\":garbage}\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"1\",\"parse\":{\"debugString\":\"valid\"}} trailing garbage\n",
            "malformed JSON",
        ),
        (
            "{\"id\":\"2\",\"parse\":{\"debugString\":\"valid\"}}\n",
            "the reply to another request",
        ),
        ("{\"id\":\"1\"}\n", "no tree and no error"),
        (
            "{\"id\":\"1\",\"error\":{\"origin\":\"frontend\",\"message\":\"x\"}}\n",
            "no error about SQL",
        ),
        (
            "{\"id\":\"1\",\"error\":{\"origin\":\"googlesql\",\"message\":\"x\"}}\n",
            "no statusName",
        ),
        (
            &(at(r#"{"line":1.5,"column":7}"#) + "\n"),
            "invalid error location",
        ),
        (
            &(at(r#"{"line":1e2,"column":7}"#) + "\n"),
            "invalid error location",
        ),
        (
            &(at(r#"{"line":0,"column":7}"#) + "\n"),
            "invalid error location",
        ),
        (
            &(at(r#"{"line":-1,"column":7}"#) + "\n"),
            "invalid error location",
        ),
        (&(at(r#"{"line":1}"#) + "\n"), "invalid error location"),
        (&(at("null") + "\n"), "invalid error location"),
    ] {
        let answer = answer(reply);
        assert!(answer.contains(message), "{reply}: {answer}");
    }
}

#[test]
#[ignore = "runs googlesql-frontend"]
fn a_request_has_the_language_options_of_bigquery() {
    let mut client = Client::spawn();
    let run = |features| Client::run(&mut Command::new("googlesql-frontend"), features);
    let mut featureless = run(Vec::new());
    for (feature, sql, error) in [
        (
            "FEATURE_QUALIFY",
            "SELECT 1 FROM t QUALIFY x = 1",
            "ERROR: QUALIFY is not supported [at 1:17]",
        ),
        (
            "FEATURE_IS_DISTINCT",
            "SELECT 1 IS DISTINCT FROM 2",
            "ERROR: IS DISTINCT FROM is not supported [at 1:10]",
        ),
        (
            "FEATURE_PIPES",
            "FROM KeyValue |> WHERE true",
            "ERROR: Syntax error: Unexpected FROM [at 1:1]",
        ),
    ] {
        assert_eq!(featureless.parse(sql, Root::Statement).text(), error);
        let answer = run(vec![feature.to_owned()]).parse(sql, Root::Statement);
        assert!(matches!(answer, Expected::Tree(_)), "{answer:?}");
    }

    let reserved = reservable_keyword_names().iter();
    let reserved: Vec<_> = reserved.filter(|name| reserves_keyword(name)).collect();
    assert_eq!(reserved, [&"graph_table", &"match_recognize", &"qualify"]);
    let keywords = reservable_keyword_names().iter().map(|keyword| {
        let error = reserves_keyword(keyword).then(|| {
            let keyword = keyword.to_uppercase();
            format!("ERROR: Syntax error: Unexpected keyword {keyword} [at 1:13]")
        });
        (format!("select 1 as {keyword}"), error)
    });
    // SUPPORTED_ENTITY and CHILD_OF_REPLICA are names of the corpus.
    let entity_types = [
        ("CREATE RESERVATION myProject.myReservation", None),
        (
            "CREATE SUPPORTED_ENTITY myProject.myEntity",
            Some("ERROR: SUPPORTED_ENTITY is not a supported object type [at 1:8]"),
        ),
        ("ALTER SCHEMA s ADD REPLICA r", None),
        (
            "ALTER SCHEMA s ADD CHILD_OF_REPLICA r",
            Some("ERROR: CHILD_OF_REPLICA is not a supported nested object type [at 1:20]"),
        ),
    ];
    let entity_types = entity_types.map(|(sql, error)| (sql.to_owned(), error.map(str::to_owned)));
    for (sql, expected) in keywords.chain(entity_types) {
        let error = match client.parse(&sql, Root::Statement) {
            Expected::Error(error) => Some(error),
            Expected::Tree(_) => None,
        };
        assert_eq!(error, expected, "{sql}");
    }
}

#[test]
#[ignore = "runs googlesql-frontend"]
fn every_root_can_be_asked_for() {
    let mut client = Client::spawn();
    for (root, sql, expected) in [
        (
            Root::Type,
            "ARRAY<STRUCT<a INT64>>",
            "\
ArrayType [0-22]
  StructType [6-21]
    StructField [13-20]
      Identifier(a) [13-14]
      SimpleType [15-20]
        PathExpression [15-20]
          Identifier(INT64) [15-20]",
        ),
        (
            Root::Multiple,
            "SELECT 1; BEGIN END;",
            "\
QueryStatement [0-8]
  Query [0-8]
    Select [0-8]
      SelectList [7-8]
        SelectColumn [7-8]
          IntLiteral(1) [7-8]

BeginEndBlock [10-19]
  StatementList [15-15]",
        ),
        (
            Root::Statement,
            "SELECT FROM",
            "ERROR: Syntax error: SELECT list must not be empty [at 1:8]",
        ),
        (
            Root::Script,
            "BEGIN SELECT 1",
            "ERROR: Syntax error: Expected \";\" but got end of script [at 1:15]",
        ),
        (
            Root::Expression,
            "1 +",
            "ERROR: Syntax error: Unexpected end of expression [at 1:4]",
        ),
    ] {
        assert_eq!(client.parse(sql, root).text(), expected);
    }
}
