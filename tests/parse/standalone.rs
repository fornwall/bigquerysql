use crate::nestings::ParseRoot;
use crate::support::assert_rejects;
use bigquerysql::ErrorKind;

#[test]
fn every_standalone_root_the_type_root_refuses() {
    assert_rejects(
        ParseRoot::Type,
        ErrorKind::Parse,
        &["int32 xxx", "int32 int32", "", "."],
    );
}

#[test]
fn every_standalone_root_the_expression_root_refuses() {
    assert_rejects(
        ParseRoot::Expression,
        ErrorKind::Parse,
        &["1 2", "1;", "select 1", ""],
    );
}
