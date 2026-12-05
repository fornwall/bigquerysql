use crate::support::assert_parses;

#[test]
fn both_heads_are_non_reserved_and_so_are_names_too() {
    assert_parses(&[
        "import module module",
        "module import",
        "module module",
        "module options",
        "module import.module.options options(a=1)",
        "import module foo as TABLE",
        "import module foo as string",
        "import module foo as INT64",
        "module module.all",
        "module `all`",
        "import module module.all",
    ]);
}
