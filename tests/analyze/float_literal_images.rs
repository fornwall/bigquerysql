use super::{Error, err, resolved};

fn unsupported_feature(sql: &str) -> String {
    match err(sql) {
        Error::Unsupported { feature } => feature,
        other => panic!("expected an Unsupported refusal for `{sql}`, got {other:?}"),
    }
}

#[test]
fn two_spellings_of_one_double_keep_their_own_images_in_either_order() {
    for sql in [
        "SELECT CAST(1 AS NUMERIC) + 1.0000000005 AS a, 1.00000000049999999 AS b",
        "SELECT 1.00000000049999999 AS b, CAST(1 AS NUMERIC) + 1.0000000005 AS a",
    ] {
        assert!(
            resolved(sql).contains("Literal(Decimal(\"1.000000001\")) [NUMERIC]"),
            "the coercion must re-parse `1.0000000005` from that literal occurrence's own \
             written image, independently of when the other spelling of the same double was \
             resolved: `{sql}`"
        );
    }
}

#[test]
fn an_unrelated_exponent_spelling_cannot_poison_a_numeric_coercion() {
    for sql in [
        "SELECT CAST(0 AS NUMERIC) + 99999999999999999999999999999.999999999 AS a, 1e29 AS b",
        "SELECT 1e29 AS b, CAST(0 AS NUMERIC) + 99999999999999999999999999999.999999999 AS a",
    ] {
        assert!(
            resolved(sql).contains(
                "Literal(Decimal(\"99999999999999999999999999999.999999999\")) [NUMERIC]"
            ),
            "`1e29` has the same double bits but a different occurrence ID, so the NUMERIC \
             coercion must retain the full-precision literal's own image: `{sql}`"
        );
    }
}

fn numeric_image_refusal(image: &str, target: &str) -> String {
    format!(
        "the literal {image} has no {target} value; the service answers `Invalid {target} value: \
         {image}` with no position, GoogleSQL raising it as an evaluation error \
         (`public/numeric_value.cc`'s `MakeEvalError`, propagated verbatim by \
         `analyzer/function_resolver.cc`'s literal coercion), and an unpositioned sentence is \
         `product/post_resolver/`'s to raise, which a coercion that cannot finish never reaches"
    )
}

#[test]
fn a_decimal_literal_out_of_range_says_the_service_answers_without_a_position() {
    assert_eq!(
        unsupported_feature("SELECT x FROM UNNEST([CAST(1 AS NUMERIC), 1e40]) x"),
        numeric_image_refusal("1e40", "NUMERIC"),
        "the service answers `Invalid NUMERIC value: 1e40` with no position; the positioned \
         `Could not cast literal … to type …` is a different arm, `CastValue`'s"
    );
    assert_eq!(
        unsupported_feature("SELECT [CAST(NULL AS BIGNUMERIC), 1e300]"),
        numeric_image_refusal("1e300", "BIGNUMERIC"),
        "the BIGNUMERIC half of the same arm, `numeric_value.cc`'s second `MakeEvalError`; \
         measured on 2026-08-04 as `Invalid BIGNUMERIC value: 1e300`, unpositioned"
    );
}

#[test]
fn a_string_literal_that_will_not_cast_answers_the_positioned_sentence() {
    assert_eq!(
        err("SELECT 'abc' = DATE '2020-01-01'").bigquery_string(),
        "Could not cast literal \"abc\" to type DATE at [1:8]",
        "the two arms of `types::cast_failure` stay told apart: this one is `CastValue`'s failure, \
         which the operand's span places exactly where the service does (dry run 2026-08-01), \
         while the `Invalid NUMERIC value` rows above are an unpositioned evaluation error"
    );
}
