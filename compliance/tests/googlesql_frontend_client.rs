#![forbid(unsafe_code)]

use bigquerysql::dialect::RESERVED_KEYWORDS;
use bigquerysql_compliance::corpus::format::Expected;
use bigquerysql_compliance::parser::corpus::Root;
use bigquerysql_compliance::reference::googlesql_frontend::Client;
use std::process::Command;

#[test]
fn a_reply_is_a_tree_or_an_error_about_the_sql() {
    for (reply, expected) in [
        (
            r#"{"id":"1","debugString":"TOP-LEVEL","parse":{"debugString":"A [0-1]\n  B('é') [0-1]\n"}}"#,
            "A [0-1]\n  B('é') [0-1]",
        ),
        (
            r#"{"id":"1","error":{"origin":"googlesql","statusName":"INVALID_ARGUMENT","message":"no position"}}"#,
            "ERROR: no position",
        ),
        (
            r#"{"id":"1","error":{"origin":"googlesql","statusName":"UNIMPLEMENTED","message":"Not supported","location":{"line":1,"column":8}}}"#,
            "ERROR: UNIMPLEMENTED: Not supported [at 1:8]",
        ),
    ] {
        let mut command = Command::new("sh");
        command.args(["-c", "read -r request; printf '%s\\n' \"$REPLY_TEXT\""]);
        let mut client = Client::run(command.env("REPLY_TEXT", reply), Vec::new());
        assert_eq!(client.parse("SELECT 1", Root::Statement).text(), expected);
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

    // The keywords that GoogleSQL lets a product choose to reserve.
    let reservable = ["ALIGN", "GRAPH_TABLE", "MATCH_RECOGNIZE", "PER", "QUALIFY"];
    let keywords = reservable.into_iter().map(|keyword| {
        let error = RESERVED_KEYWORDS
            .contains(&keyword)
            .then(|| format!("ERROR: Syntax error: Unexpected keyword {keyword} [at 1:13]"));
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
