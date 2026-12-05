use crate::analyzer::Analyzer;
use crate::ast;
use crate::error::{Error, Result};
use crate::resolved as r;

const READ_WRITE_MODE_ONCE: &str = "Can only specify 'READ ONLY' or 'READ WRITE' once";
const ISOLATION_LEVEL_ONCE: &str = "Can only specify 'ISOLATION LEVEL' once";

impl Analyzer<'_> {
    pub(super) fn resolve_begin(&mut self, ast: &ast::BeginStatement) -> Result<r::Statement> {
        let mut read_write_mode = r::TransactionReadWriteMode::ModeUnspecified;
        let mut isolation_level_list: Vec<String> = Vec::new();
        for mode in ast.modes.iter().flat_map(|list| &list.modes) {
            match mode {
                ast::TransactionMode::ReadWrite { mode, span } => {
                    if read_write_mode != r::TransactionReadWriteMode::ModeUnspecified {
                        return Err(Error::invalid_clause(Some(*span), READ_WRITE_MODE_ONCE));
                    }
                    read_write_mode = match mode {
                        ast::ReadWriteMode::ReadOnly => r::TransactionReadWriteMode::ModeReadOnly,
                        ast::ReadWriteMode::ReadWrite => r::TransactionReadWriteMode::ModeReadWrite,
                    };
                }
                ast::TransactionMode::IsolationLevel { levels, span } => {
                    if !isolation_level_list.is_empty() {
                        return Err(Error::invalid_clause(Some(*span), ISOLATION_LEVEL_ONCE));
                    }
                    isolation_level_list = levels.iter().map(|l| l.name.clone()).collect();
                }
            }
        }
        Ok(r::Statement::Begin(r::BeginStmt {
            hint_list: Vec::new(),
            read_write_mode,
            isolation_level_list,
        }))
    }
}
