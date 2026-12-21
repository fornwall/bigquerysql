use super::*;

#[test]
fn stack_trace_element_fields_have_their_types() {
    // A read elides the element type after three fields, so each field is pinned on its own.
    let listing = |ty: &str| {
        format!(
            "No matching signature for operator = for argument types: {ty}, STRUCT<INT64>\n  \
             Signature: T1 = T1\n    Unable to find common supertype for templated argument \
             <T1>\n      Input types for <T1>: {{{ty}, STRUCT<INT64>}} at [1:8]"
        )
    };
    for (field, ty) in [
        ("line", "INT64"),
        ("column", "INT64"),
        ("filename", "STRING"),
        ("location", "STRING"),
    ] {
        assert_outcomes(&[(
            &format!("SELECT @@error.stack_trace[OFFSET(0)].{field} = STRUCT(1)"),
            &listing(ty),
        )]);
    }
}
