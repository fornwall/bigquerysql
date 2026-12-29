use super::Identifier;
use super::node::node;

node! {
    /// `BEGIN [TRANSACTION] [mode, ...]`.
    BeginStatement { modes: Option<TransactionModeList> },
    /// `COMMIT [TRANSACTION]`.
    CommitStatement { },
    /// `ROLLBACK [TRANSACTION]`.
    RollbackStatement { },
    /// The modes of a `BEGIN` or `SET TRANSACTION` statement.
    list TransactionModeList { TransactionMode },
    /// One transaction mode.
    enum TransactionMode {
        /// `READ ONLY` or `READ WRITE`.
        ReadWrite { -mode: ReadWriteMode } as "TransactionReadWriteMode",
        /// `ISOLATION LEVEL level_words ...`.
        IsolationLevel { levels: Vec<Identifier> } as "TransactionIsolationLevel",
    },
}

/// The access mode of [`TransactionMode::ReadWrite`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadWriteMode {
    /// `READ ONLY`
    ReadOnly,
    /// `READ WRITE`
    ReadWrite,
}
