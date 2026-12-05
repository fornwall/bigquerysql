use crate::support::assert_parses;

#[test]
fn hints_parse_in_every_other_ported_position() {
    assert_parses(&[
        "select @{key = 5} 1",
        "select exists @{a=1} (select 1)",
        "select 1 in @{a=1} (select 1)",
        "select * from mytvf(1) @{num_workers=42}",
        "select f(x) @{a=1}",
        "select f(x) @{a=1} over w",
        "select f() over (partition @{p=1} by a) from T",
    ]);
}
