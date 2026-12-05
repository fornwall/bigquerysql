use super::upstream;

#[test]
fn an_assert_renders_its_repeated_in_signature_and_its_description() {
    assert_eq!(
        upstream(r#"ASSERT "123" IN ("123", "456") AS "test description""#),
        "\
AssertStmt
+-expression=
| +-FunctionCall(GoogleSQL:$in(STRING, repeated(2) STRING) -> BOOL)
|   +-Literal(type=STRING, value=\"123\")
|   +-Literal(type=STRING, value=\"123\")
|   +-Literal(type=STRING, value=\"456\")
+-description=\"test description\"
",
    );
}
