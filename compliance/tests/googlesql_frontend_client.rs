#![forbid(unsafe_code)]

use bigquerysql_compliance::reference::googlesql_frontend::{
    self, Answer, Client, MULTIPLE_STATEMENT_SEPARATOR, ParseRoot, QueryParameter,
    feature_enum_names, json, reserved_keywords,
};
use std::process::Command;

fn stub_that_reads_one_request_then(shell: &str) -> Command {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!("read -r request || exit 1; {shell}"));
    command
}

fn stub_that_answers(reply: &str) -> Command {
    let mut command =
        stub_that_reads_one_request_then("printf '%s\\n' \"$SMALLQUERY_REFERENCE_REPLY\"");
    command.env("SMALLQUERY_REFERENCE_REPLY", reply);
    command
}

fn features() -> Vec<String> {
    feature_enum_names(&bigquerysql_compliance::feature::upstream_feature_spec())
}

#[test]
fn a_request_string_escapes_what_would_otherwise_end_the_ndjson_line() {
    assert_eq!(json::quote("SELECT 1"), "\"SELECT 1\"");
    assert_eq!(
        json::quote("SELECT 'a\nb'"),
        "\"SELECT 'a\\nb'\"",
        "the transport is one request per line, so a newline inside the SQL has to leave the \
         line intact or every later reply answers a different question than the one recorded",
    );
    assert_eq!(json::quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
    assert_eq!(json::quote("a\u{1}b"), "\"a\\u0001b\"");
    assert_eq!(json::quote("SELECT 'é☃'"), "\"SELECT 'é☃'\"");
}

const BRACED_DUMP: &str = concat!(
    "QueryStatement [0-18]\n",
    "  Query [0-18]\n",
    "    Select [0-18]\n",
    "      SelectList [7-18]\n",
    "        SelectColumn [7-18]\n",
    "          StringLiteral [7-13]\n",
    "            StringLiteralComponent('}}}}') [7-13]\n",
    "          Alias [14-18]\n",
    "            Identifier(x) [17-18]\n",
);

const BRACED_REPLY: &str = concat!(
    r#"{"protocolVersion":1,"id":"1","parse":{"debugString":"QueryStatement [0-18]\n"#,
    r#"  Query [0-18]\n    Select [0-18]\n      SelectList [7-18]\n"#,
    r#"        SelectColumn [7-18]\n          StringLiteral [7-13]\n"#,
    r#"            StringLiteralComponent('}}}}') [7-13]\n          Alias [14-18]\n"#,
    r#"            Identifier(x) [17-18]\n"}}"#,
);

const BRACKETED_REJECTION: &str = concat!(
    r#"{"protocolVersion":1,"id":"1","error":{"origin":"googlesql","statusCode":3,"#,
    r#""statusName":"INVALID_ARGUMENT","message":"Syntax error: Unexpected \"]\"","#,
    r#""inputLine":1,"operation":"parse","#,
    r#""location":{"line":1,"column":8,"byteOffset":7,"filename":""}}}"#,
);

fn answer(reply: &str) -> Answer {
    Client::spawn_command(stub_that_answers(reply)).parse("SELECT 1", ParseRoot::Statement, &[])
}

fn assert_dump(reply: &str, expected: &str) {
    match answer(reply) {
        Answer::Dump(dump) => assert_eq!(dump, expected),
        Answer::Rejected(message) => panic!("expected a tree, got {message}"),
    }
}

#[test]
fn a_reply_reads_the_requested_tree_without_confusing_nested_or_top_level_fields() {
    let with_a_top_level_decoy = BRACED_REPLY.replacen(
        "\"parse\":",
        "\"debugString\":\"TOP-LEVEL DECOY\",\"parse\":",
        1,
    );
    assert_dump(&with_a_top_level_decoy, BRACED_DUMP.trim_end());
    let nested = BRACED_REPLY.replacen(
        "\"parse\":{",
        "\"parse\":{\"response\":{\"parsedStatement\":{\"image\":\"SELECT '}}}}' AS x\",\
         \"nested\":[1,2,{\"debugString\":\"decoy ]}\"}]}},",
        1,
    );
    assert_dump(&nested, BRACED_DUMP.trim_end());
}

#[test]
fn delimiters_in_sql_strings_do_not_change_reply_structure() {
    let Answer::Rejected(message) = answer(BRACKETED_REJECTION) else {
        panic!("expected a rejection");
    };
    assert_eq!(message, "ERROR: Syntax error: Unexpected \"]\" [at 1:8]");
    assert_dump(BRACED_REPLY, BRACED_DUMP.trim_end());
}

#[test]
fn a_reply_decodes_valid_unicode_and_control_escapes() {
    assert_dump(
        r#"{"id":"1","parse":{"debugString":"one\ttwo\nthree \u00e9 \ud83d\ude00 \"q\""}}"#,
        "one\ttwo\nthree é 😀 \"q\"",
    );
}

#[test]
fn malformed_replies_are_tool_failures_even_with_matching_ids_and_trees() {
    for reply in [
        r#"{"id":"1","parse":{"debugString":"forged"}"#,
        r#"{"id":"1","parse":{"debugString":"unterminated"#,
        r#"{"id":"1","parse":{"debugString":"\é"}}"#,
        r#"{"id":"1","parse":{"debugString":"\ud83dA"}}"#,
        r#"{"id":"1","parse":{"debugString":"\ud83d\u0041"}}"#,
        r#"{"id":"1","parse":{"debugString":"valid"},"ignored":garbage}"#,
        r#"{"id":"1","parse":{"debugString":"valid"}} trailing garbage"#,
    ] {
        let failure = std::panic::catch_unwind(|| answer(reply));
        let Err(error) = failure else {
            panic!("accepted malformed reply: {reply}");
        };
        let message = error.downcast_ref::<String>().expect("diagnostic string");
        assert!(message.contains("returned malformed JSON"), "{message}");
    }
}

#[test]
fn a_feature_spec_becomes_the_enum_names_the_protocol_takes() {
    assert_eq!(
        feature_enum_names("NONE,+PIPES,+QUALIFY"),
        vec!["FEATURE_PIPES".to_string(), "FEATURE_QUALIFY".to_string()],
        "upstream's command line spells a feature without its `FEATURE_` prefix and the JSON \
         protocol spells the `LanguageFeature` enum value, so the one place that converts owes \
         a test",
    );
}

#[test]
fn an_empty_feature_spec_is_asked_as_a_preset_rather_than_as_an_empty_list() {
    assert!(
        feature_enum_names("NONE").is_empty(),
        "`--features=NONE` names no features, and that is a comparison worth making rather than \
         a panic to raise",
    );
    assert!(
        googlesql_frontend::parse_request_description("NONE")
            .contains("languageOptionsPreset.features=LANGUAGE_FEATURES_DEFAULT"),
        "an empty `enabledLanguageFeatures` does not mean `NONE` to the protocol: \
         `LanguageOptions(const LanguageOptionsProto&)` clears its defaults only when the repeated \
         field is non-empty, so an empty list leaves whatever the preset put there.",
    );
}

#[test]
fn an_absent_error_location_stays_absent() {
    let Answer::Rejected(message) = answer(
        r#"{"id":"1","error":{"origin":"googlesql","statusName":"INVALID_ARGUMENT","message":"no position"}}"#,
    ) else {
        panic!("expected a rejection");
    };
    assert_eq!(message, "ERROR: no position");
}

#[test]
fn invalid_error_coordinates_are_not_truncated_or_silently_omitted() {
    for location in [
        r#"{"line":1.5,"column":7}"#,
        r#"{"line":1e2,"column":7}"#,
        r#"{"line":0,"column":7}"#,
        r#"{"line":-1,"column":7}"#,
        r#"{"line":1}"#,
        "null",
    ] {
        let reply = format!(
            r#"{{"id":"1","error":{{"origin":"googlesql","statusName":"INVALID_ARGUMENT","message":"invalid coordinates","location":{location}}}}}"#,
        );
        let failure = std::panic::catch_unwind(|| answer(&reply));
        let Err(error) = failure else {
            panic!("accepted invalid location: {location}");
        };
        let message = error.downcast_ref::<String>().expect("diagnostic string");
        assert!(message.contains("invalid error location"), "{message}");
    }
}

#[test]
#[should_panic(expected = "never ended in a newline")]
fn a_reply_cut_short_of_its_newline_is_a_death_and_never_a_tree() {
    let mut client = Client::spawn_command(stub_that_reads_one_request_then(
        "printf '%s' '{\"protocolVersion\":1,\"id\":\"1\",\"parse\":\
         {\"debugString\":\"QueryStatement [0-8]'",
    ));
    client.parse("SELECT 1", ParseRoot::Statement, &features());
}

#[test]
#[should_panic(expected = "closed its output without answering")]
fn a_reply_that_never_starts_is_a_death_and_never_an_empty_answer() {
    let mut client = Client::spawn_command(stub_that_reads_one_request_then("exit 0"));
    client.parse("SELECT 1", ParseRoot::Statement, &features());
}

#[test]
#[should_panic(expected = "contains a line terminator in its type JSON")]
fn a_query_parameter_type_carrying_a_line_terminator_is_refused_rather_than_spliced_in() {
    let mut client = Client::spawn_command(stub_that_reads_one_request_then("exit 0"));
    client.analyze_with_sample_catalog(
        "SELECT @p",
        &[QueryParameter {
            name: "p".to_string(),
            type_proto_json: "{\"typeKind\":\n\"TYPE_INT64\"}".to_string(),
        }],
        &features(),
    );
}

const REFUSAL: &str = concat!(
    r#"{"protocolVersion":1,"id":"1","error":{"origin":"googlesql","statusCode":STATUS_CODE,"#,
    r#"STATUS_NAME"message":"Statement not supported","inputLine":1,"operation":"parse","#,
    r#""location":{"line":1,"column":1,"byteOffset":0,"filename":""}}}"#,
);

fn refusal(status_code: &str, status_name: &str) -> String {
    REFUSAL
        .replace("STATUS_CODE", status_code)
        .replace("STATUS_NAME", status_name)
}

#[test]
fn a_refusal_the_grpc_status_calls_something_other_than_invalid_argument_says_so() {
    let mut client = Client::spawn_command(stub_that_answers(&refusal(
        "12",
        r#""statusName":"UNIMPLEMENTED","#,
    )));
    let Answer::Rejected(text) = client.parse(
        "CLONE DATA INTO a FROM b",
        ParseRoot::Statement,
        &features(),
    ) else {
        panic!("the stub answers with an error");
    };
    assert_eq!(
        text, "ERROR: UNIMPLEMENTED: Statement not supported [at 1:1]",
        "only INVALID_ARGUMENT is a verdict about the SQL, and bigquerysql renders every \
         rejection it makes as `ERROR: <sentence> [at L:C]`.",
    );

    let mut client = Client::spawn_command(stub_that_answers(&refusal(
        "3",
        r#""statusName":"INVALID_ARGUMENT","#,
    )));
    let Answer::Rejected(text) = client.parse(
        "CLONE DATA INTO a FROM b",
        ParseRoot::Statement,
        &features(),
    ) else {
        panic!("the stub answers with an error");
    };
    assert_eq!(
        text, "ERROR: Statement not supported [at 1:1]",
        "and INVALID_ARGUMENT carries no prefix, because that one IS the verdict about the SQL: \
         every rejection googlesql-frontend gave over the 1009-case analyzer list on 2026-08-03 \
         was INVALID_ARGUMENT, so a prefix there would rename every rejection the harness \
         compares",
    );
}

#[test]
#[should_panic(expected = "with no `statusName`")]
fn a_refusal_whose_status_has_no_name_is_refused_rather_than_read_as_invalid_argument() {
    let mut client = Client::spawn_command(stub_that_answers(&refusal("12", "")));
    client.parse(
        "CLONE DATA INTO a FROM b",
        ParseRoot::Statement,
        &features(),
    );
}

#[test]
#[ignore = "spawns `googlesql-frontend`: run with `-- --ignored --nocapture`"]
fn the_no_features_preset_enables_nothing_and_a_named_feature_still_replaces_it() {
    let mut client = Client::spawn();
    let gated = [
        (
            "SELECT 1 FROM t QUALIFY x = 1",
            "QUALIFY",
            "ERROR: QUALIFY is not supported [at 1:17]",
        ),
        (
            "SELECT 1 IS DISTINCT FROM 2",
            "IS_DISTINCT",
            "ERROR: IS DISTINCT FROM is not supported [at 1:10]",
        ),
        (
            "FROM KeyValue |> WHERE true",
            "PIPES",
            "ERROR: Syntax error: Unexpected FROM [at 1:1]",
        ),
    ];
    for (sql, feature, refusal) in gated {
        let none = client.parse(sql, ParseRoot::Statement, &feature_enum_names("NONE"));
        assert!(
            matches!(&none, Answer::Rejected(text) if text == refusal),
            "`--features=NONE` has to *mean* no features, and the only spelling that says so is \
             `languageOptionsPreset.features: LANGUAGE_FEATURES_DEFAULT` — an empty \
             `enabledLanguageFeatures` alone says nothing at all. `{sql}` is gated on \
             FEATURE_{feature}, so it is refused when and only when the request landed. Got: {}",
            match &none {
                Answer::Rejected(text) => text.clone(),
                Answer::Dump(dump) => format!("a tree:\n{dump}"),
            },
        );
        let named = client.parse(
            sql,
            ParseRoot::Statement,
            &feature_enum_names(&format!("NONE,+{feature}")),
        );
        assert!(
            matches!(named, Answer::Dump(_)),
            "and a named feature still replaces the preset's set rather than adding to an \
             already-fixed one, which is what keeps the ordinary `--features=<spec>` run asking \
             the same question it asked before the preset was sent at all: `{sql}`",
        );
    }
}

#[test]
#[ignore = "spawns `googlesql-frontend`: run with `-- --ignored --nocapture`"]
fn the_request_reserves_the_keywords_bigquery_reserves_and_leaves_the_others_identifiers() {
    let mut client = Client::spawn();
    let features = features();
    assert_eq!(
        reserved_keywords(),
        ["GRAPH_TABLE", "MATCH_RECOGNIZE", "QUALIFY"],
        "the three `product::reserves_keyword` names, which is what the request carries",
    );
    for keyword in bigquerysql::dialect::reservable_keyword_names() {
        let sql = format!("select 1 as {keyword}");
        let answer = client.parse(&sql, ParseRoot::Statement, &features);
        let expected = bigquerysql::dialect::reserves_keyword(keyword).then(|| {
            format!(
                "ERROR: Syntax error: Unexpected keyword {} [at 1:13]",
                keyword.to_uppercase(),
            )
        });
        let got = match answer {
            Answer::Rejected(text) => Some(text),
            Answer::Dump(_) => None,
        };
        assert_eq!(
            got, expected,
            "`reservedKeywords` is an exact per-keyword set and the only lever this request has \
             over reservation: it never un-reserves, and the default reserves none of the five, so \
             naming BigQuery's three is BigQuery's reservation exactly.",
        );
    }
}

#[test]
#[ignore = "spawns `googlesql-frontend`: run with `-- --ignored --nocapture`"]
fn the_request_supports_the_generic_object_types_bigquery_supports_and_no_others() {
    let mut client = Client::spawn();
    let features = features();
    for (sql, expected) in [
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
    ] {
        let got = match client.parse(sql, ParseRoot::Statement, &features) {
            Answer::Rejected(text) => Some(text),
            Answer::Dump(_) => None,
        };
        assert_eq!(
            got.as_deref(),
            expected,
            "`supportedGenericEntityTypes` and `supportedGenericSubEntityTypes` are fields of the \
             `LanguageOptionsProto` this request carries, so the generic-DDL object types are \
             asked rather than guessed. SUPPORTED_ENTITY and CHILD_OF_REPLICA are the corpus's \
             own invented names, which `product::supports_generic_{{sub_,}}entity_type` does not \
             know: sending BigQuery's lists is what makes the tree this tool builds an answer \
             about BigQuery. Sending none of them refuses `{sql}` outright",
        );
    }
}

#[test]
#[ignore = "spawns `googlesql-frontend`: run with `-- --ignored --nocapture`"]
fn the_extended_roots_answer_the_two_start_symbols_the_request_root_cannot() {
    let mut client = Client::spawn();
    let features = features();
    let Answer::Dump(standalone_type) =
        client.parse("ARRAY<STRUCT<a INT64>>", ParseRoot::Type, &features)
    else {
        panic!("`ARRAY<STRUCT<a INT64>>` is a type");
    };
    assert_eq!(
        standalone_type,
        concat!(
            "ArrayType [0-22]\n",
            "  StructType [6-21]\n",
            "    StructField [13-20]\n",
            "      Identifier(a) [13-14]\n",
            "      SimpleType [15-20]\n",
            "        PathExpression [15-20]\n",
            "          Identifier(INT64) [15-20]",
        ),
        "`extendedRequest.root: TYPE` is the start symbol `standalone_type.test` records its ~69 \
         cases under, and `bigquerysql::parse_type`'s counterpart",
    );

    let Answer::Dump(both) = client.parse("SELECT 1; BEGIN END;", ParseRoot::Multiple, &features)
    else {
        panic!("`SELECT 1; BEGIN END;` is two statements");
    };
    assert_eq!(
        both,
        concat!(
            "QueryStatement [0-8]\n",
            "  Query [0-8]\n",
            "    Select [0-8]\n",
            "      SelectList [7-8]\n",
            "        SelectColumn [7-8]\n",
            "          IntLiteral(1) [7-8]\n",
            "\n",
            "BeginEndBlock [10-19]\n",
            "  StatementList [15-15]",
        ),
        "`extendedRequest.root: PARSE_MULTIPLE` is the resumable root a `[parse_multiple]` case is \
         run under, and it answers about every statement in one reply, separating their dumps with \
         a blank line where `run_parser_test` writes a `--` line.",
    );
    assert!(
        both.contains(MULTIPLE_STATEMENT_SEPARATOR),
        "and that blank line is the separator `parse_case_as_the_reference_joins_it` renders \
         ours with, so the two are comparable: {both}",
    );
}

#[test]
#[ignore = "spawns `googlesql-frontend`: run with `-- --ignored --nocapture`"]
fn a_rejection_renders_upstreams_positioned_sentence_from_the_typed_location() {
    let mut client = Client::spawn();
    let features = feature_enum_names(&bigquerysql_compliance::feature::upstream_feature_spec());
    for (sql, root, expected) in [
        (
            "SELECT FROM",
            ParseRoot::Statement,
            "ERROR: Syntax error: SELECT list must not be empty [at 1:8]",
        ),
        (
            "BEGIN SELECT 1",
            ParseRoot::Script,
            "ERROR: Syntax error: Expected \";\" but got end of script [at 1:15]",
        ),
        (
            "1 +",
            ParseRoot::Expression,
            "ERROR: Syntax error: Unexpected end of expression [at 1:4]",
        ),
    ] {
        let Answer::Rejected(text) = client.parse(sql, root, &features) else {
            panic!("`{sql}` is a syntax error");
        };
        assert_eq!(
            text, expected,
            "`message` carries the sentence and `location` carries where it points, and this \
             composes upstream's ` [at L:C]` rendering from the two.",
        );
    }
}
