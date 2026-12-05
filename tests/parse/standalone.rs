use crate::support::{
    assert_expression_parse_errors, assert_expression_unsupported, assert_type_parse_errors,
};

#[test]
fn every_standalone_root_the_type_root_refuses() {
    assert_type_parse_errors(&["int32 xxx", "int32 int32", "", "."]);
}

#[test]
fn every_standalone_root_the_expression_root_calls_unported() {
    assert_expression_unsupported(&["COUNT() WITHIN (RANGE FROM 1 TO 2)"]);
}

#[test]
fn every_standalone_root_the_expression_root_refuses() {
    assert_expression_parse_errors(&["1 2", "1;", "select 1", ""]);
}
