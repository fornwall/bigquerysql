use super::Identifier;
use super::dump::{Dump, Dumper, node};

node! {
    /// `START BATCH [batch_kind]`.
    StartBatchStatement { ?kind: Identifier },
    /// `RUN BATCH`.
    #[derive(Copy)] RunBatchStatement { },
    /// `ABORT BATCH`.
    #[derive(Copy)] AbortBatchStatement { },
}
