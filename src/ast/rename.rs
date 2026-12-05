use super::dump::{Dump, Dumper, node};
use super::{Identifier, PathExpression};

node!(RenameStatement { !kind: Identifier, !from: PathExpression, !to: PathExpression });
