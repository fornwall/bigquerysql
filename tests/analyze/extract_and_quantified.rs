use super::assert_outcomes;

#[test]
fn extract_lists_its_five_overloads() {
    let listing = |ty: &str| {
        format!(
            "No matching signature for function EXTRACT for argument types: DATE_TIME_PART FROM \
             {ty}\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM DATE)\n    \
             Argument 1: Unable to coerce type {ty} to expected type DATE\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM TIMESTAMP [AT TIME ZONE STRING])\n    \
             Argument 1: Unable to coerce type {ty} to expected type TIMESTAMP\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM DATETIME)\n    \
             Argument 1: Unable to coerce type {ty} to expected type DATETIME\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM TIME)\n    \
             Argument 1: Unable to coerce type {ty} to expected type TIME\n  \
             Signature: EXTRACT(DATE_TIME_PART FROM INTERVAL)\n    \
             Argument 1: Unable to coerce type {ty} to expected type INTERVAL at [1:8]"
        )
    };
    assert_outcomes(&[
        ("SELECT EXTRACT(YEAR FROM 5)", listing("INT64").as_str()),
        // Only a literal STRING meets the literal constraint; a cast one lists the overloads.
        (
            "SELECT EXTRACT(YEAR FROM CAST('2020-01-01' AS STRING))",
            listing("STRING").as_str(),
        ),
    ]);
}
