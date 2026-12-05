use crate::support::assert_parses;

#[test]
fn the_value_is_a_general_expression() {
    assert_parses(&[
        "create constant foo = 5",
        "create constant d.e = a + b",
        "create constant d.e = @param",
        "create constant d.e = @@sysvar",
        "create constant d.e = NULL",
        "create constant d.e = cast(NULL as STRING)",
        "create constant a = (select 1 from foo)",
        "create temp constant a = 0",
        "create temporary constant a = 0",
        "create public constant a = 0",
        "create or replace constant constant = 1",
        "create constant if not exists foo = 1",
        "create constant function = 5",
        "create constant table = 'a'",
        "create constant `@@a` = 1",
    ]);
}
