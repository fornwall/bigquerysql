use super::Identifier;
use super::dump::{Dump, Dumper, node};

node! {
    StartBatchStatement { ?kind: Identifier },
    #[derive(Copy)] RunBatchStatement { },
    #[derive(Copy)] AbortBatchStatement { },
}
