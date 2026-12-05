#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::Identifier;
use super::dump::{Dump, Dumper, node};
use crate::error::Span;

node! {
    /// `BEGIN [TRANSACTION] [mode, ...]`.
    BeginStatement { ?modes: TransactionModeList },
    /// `SET TRANSACTION mode, ...`.
    SetTransactionStatement { !modes: TransactionModeList },
    /// `COMMIT [TRANSACTION]`.
    #[derive(Copy)] CommitStatement { },
    /// `ROLLBACK [TRANSACTION]`.
    #[derive(Copy)] RollbackStatement { },
    /// The modes of a `BEGIN` or `SET TRANSACTION` statement.
    TransactionModeList { ..modes: TransactionMode },
}

/// One transaction mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TransactionMode {
    /// `READ ONLY` or `READ WRITE`.
    ReadWrite { mode: ReadWriteMode, span: Span },
    /// `ISOLATION LEVEL level_words ...`.
    IsolationLevel { levels: Vec<Identifier>, span: Span },
}

impl Dump for TransactionMode {
    fn dump(&self, d: &mut Dumper) {
        match self {
            TransactionMode::ReadWrite { span, .. } => d.line("TransactionReadWriteMode", *span),
            TransactionMode::IsolationLevel { levels, span } => {
                d.list_node("TransactionIsolationLevel", *span, levels);
            }
        }
    }
}

/// The access mode of [`TransactionMode::ReadWrite`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadWriteMode {
    /// `READ ONLY`
    ReadOnly,
    /// `READ WRITE`
    ReadWrite,
}
