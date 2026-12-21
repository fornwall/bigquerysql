use crate::ast::{self, StatementKind as S};

/// How far BigQuery checks a strict-mode procedure body at creation, which it does
/// statement by statement until one ends the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcedureStatementAnalysis {
    /// The check ends before this statement.
    Skip,
    /// This statement is checked and the check moves on to the next.
    Continue,
    /// This statement is checked, then the check ends.
    Stop,
}

/// How BigQuery's creation-time check of a strict-mode procedure body treats
/// `statement`.
pub fn procedure_statement_analysis(statement: &ast::Statement) -> ProcedureStatementAnalysis {
    use ProcedureStatementAnalysis::{Continue, Skip, Stop};
    match &statement.kind {
        S::Hinted(hint) => procedure_statement_analysis(&hint.statement),
        S::Query(_)
        | S::Insert(_)
        | S::Delete(_)
        | S::Update(_)
        | S::Truncate(_)
        | S::Merge(_)
        | S::Begin(_)
        | S::Commit(_)
        | S::Rollback(_)
        | S::SingleAssignment(_)
        | S::AssignmentFromStruct(_)
        | S::VariableDeclaration(_)
        | S::BeginEndBlock(_)
        | S::CreateProcedure(_) => Continue,
        S::CreateTable(table) => {
            if table.scope == ast::CreateScope::Temporary {
                Skip
            } else {
                Stop
            }
        }
        S::CreateFunction(function) => {
            if function.scope == ast::CreateScope::Temporary {
                Continue
            } else {
                Stop
            }
        }
        S::CreateView(view) => {
            if view.kind == ast::ViewKind::View {
                Stop
            } else {
                Skip
            }
        }
        S::CreateModel(_) | S::Call(_) | S::Raise(_) | S::ExecuteImmediate(_) => Stop,
        S::Drop(drop) => drop_analysis(drop.object_kind),
        S::DropObject(drop) => drop_analysis(drop.kind),
        S::Alter(alter) => match alter.kind {
            ast::AlterKind::Table | ast::AlterKind::View => Stop,
            _ => Skip,
        },
        _ => Skip,
    }
}

fn drop_analysis(kind: ast::SchemaObjectKind) -> ProcedureStatementAnalysis {
    use ast::SchemaObjectKind as K;
    match kind {
        K::Table
        | K::ExternalTable
        | K::Schema
        | K::View
        | K::Model
        | K::Function
        | K::Procedure => ProcedureStatementAnalysis::Stop,
        _ => ProcedureStatementAnalysis::Skip,
    }
}
