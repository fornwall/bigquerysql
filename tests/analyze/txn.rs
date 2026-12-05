use super::{analyzed, r};

fn begin(sql: &str) -> r::BeginStmt {
    match analyzed(sql) {
        r::Statement::Begin(begin) => begin,
        other => panic!("`{sql}` resolved to {other:?}"),
    }
}

#[test]
fn a_transaction_boundary_resolves_to_its_own_statement() {
    for sql in ["BEGIN", "BEGIN TRANSACTION", "START TRANSACTION"] {
        assert!(matches!(analyzed(sql), r::Statement::Begin(_)), "{sql}");
    }
    for sql in ["COMMIT", "COMMIT TRANSACTION"] {
        assert!(matches!(analyzed(sql), r::Statement::Commit(_)), "{sql}");
    }
    for sql in ["ROLLBACK", "Rollback Transaction"] {
        assert!(matches!(analyzed(sql), r::Statement::Rollback(_)), "{sql}");
    }
}

#[test]
fn begin_carries_its_read_write_mode_and_isolation_level_list() {
    assert_eq!(
        begin("START TRANSACTION READ ONLY").read_write_mode,
        r::TransactionReadWriteMode::ModeReadOnly
    );
    assert_eq!(
        begin("BEGIN ISOLATION LEVEL Read Repeatable").isolation_level_list,
        ["Read", "Repeatable"]
    );
}
