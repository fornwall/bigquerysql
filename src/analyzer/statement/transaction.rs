use crate::analyzer::Analyzer;
use crate::ast;
use crate::error::{Error, Result};
use crate::product::TRANSACTION_MODES_ARE_NOT_SUPPORTED;
use crate::resolved as r;

impl Analyzer<'_> {
    pub(super) fn resolve_begin(&mut self, ast: &ast::BeginStatement) -> Result<r::Statement> {
        if ast.modes.is_some() {
            return Err(Error::feature_not_enabled(
                Some(ast.span),
                TRANSACTION_MODES_ARE_NOT_SUPPORTED,
            ));
        }
        Ok(r::Statement::Begin(r::BeginStmt {
            hint_list: Vec::new(),
            read_write_mode: r::TransactionReadWriteMode::ModeUnspecified,
            isolation_level_list: Vec::new(),
        }))
    }
}
