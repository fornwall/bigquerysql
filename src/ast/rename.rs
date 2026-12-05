#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Identifier, PathExpression};

node!(
    /// `RENAME object_kind from TO to`.
    RenameStatement { !kind: Identifier, !from: PathExpression, !to: PathExpression }
);
