use super::Identifier;
use super::node::node;

node! {
    /// `BEGIN [TRANSACTION] [mode, ...]`.
    BeginStatement { modes: Option<TransactionModeList> },
    /// `SET TRANSACTION mode, ...`.
    SetTransactionStatement { modes: TransactionModeList },
    /// `COMMIT [TRANSACTION]`.
    #[derive(Copy)]
    CommitStatement { },
    /// `ROLLBACK [TRANSACTION]`.
    #[derive(Copy)]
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
