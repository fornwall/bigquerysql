use super::Identifier;
use super::dump::{Dump, Dumper, node};
use crate::error::Span;

node! {
    BeginStatement { ?modes: TransactionModeList },
    SetTransactionStatement { !modes: TransactionModeList },
    #[derive(Copy)] CommitStatement { },
    #[derive(Copy)] RollbackStatement { },
    TransactionModeList { ..modes: TransactionMode },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TransactionMode {
    ReadWrite { mode: ReadWriteMode, span: Span },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadWriteMode {
    ReadOnly,
    ReadWrite,
}
