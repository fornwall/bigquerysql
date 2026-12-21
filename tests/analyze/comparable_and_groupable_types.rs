use super::rejected;

#[test]
fn composite_comparison_keeps_arrays_out_and_struct_equality_in() {
    for sql in [
        "SELECT COALESCE(arr, 1) FROM nested",
        "SELECT COALESCE(st, (1, 2, 3)) FROM nested",
    ] {
        let message = rejected(sql).message().to_string();
        assert!(
            message.starts_with("No matching signature for function COALESCE\n")
                && message.contains("Unable to find common supertype for templated argument"),
            "for `{sql}`: {message}"
        );
    }
}
