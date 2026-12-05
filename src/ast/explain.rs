use super::Statement;
use super::dump::{Dump, Dumper, node};

node!(ExplainStatement { !statement: Box<Statement> });
