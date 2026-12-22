use crate::ast::{self, StatementKind as S};
use crate::bigquery::statement_type::drop_statement_type;

/// How BigQuery's check of a script treats one of its statements. A dry run of the script, and the
/// creation of a strict-mode procedure with it as its body, check statement by statement until
/// one ends the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementCheck {
    /// The check ends before this statement.
    Skip,
    /// This statement is checked and the check moves on to the next.
    Continue,
    /// This statement is checked, then the check ends.
    Stop,
}

/// How the check of a script treats `statement`: it ends at one that may change what the later
/// statements read.
pub fn statement_check(statement: &ast::Statement) -> StatementCheck {
    use StatementCheck::{Continue, Skip, Stop};
    match &statement.kind {
        S::Hinted(hint) => statement_check(&hint.statement),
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
        S::CreateTable(table) if table.scope == ast::CreateScope::Temporary => Skip,
        S::CreateFunction(function) if function.scope == ast::CreateScope::Temporary => Continue,
        S::CreateView(view) if view.kind != ast::ViewKind::View => Skip,
        S::CreateTable(_)
        | S::CreateFunction(_)
        | S::CreateView(_)
        | S::CreateModel(_)
        | S::Call(_)
        | S::Raise(_)
        | S::ExecuteImmediate(_) => Stop,
        S::Drop(drop) => drop_check(drop.object_kind),
        S::DropObject(drop) => drop_check(drop.kind),
        S::Alter(alter) => match alter.object {
            ast::AlterObject::Table | ast::AlterObject::View
                if alter.actions.iter().any(changes_columns_or_name) =>
            {
                Stop
            }
            ast::AlterObject::Table | ast::AlterObject::View => Continue,
            _ => Skip,
        },
        _ => Skip,
    }
}

fn changes_columns_or_name(action: &ast::AlterAction) -> bool {
    use ast::AlterAction as A;
    match action {
        A::AlterColumn(column) => matches!(column.kind, ast::AlterColumnKind::SetDataType { .. }),
        A::AddColumn(_) | A::DropColumn { .. } | A::RenameColumn { .. } | A::RenameTo { .. } => {
            true
        }
        _ => false,
    }
}

fn drop_check(kind: ast::SchemaObjectKind) -> StatementCheck {
    use ast::SchemaObjectKind as K;
    match kind {
        K::Table
        | K::ExternalTable
        | K::Schema
        | K::View
        | K::Model
        | K::Function
        | K::Procedure => StatementCheck::Stop,
        // An error, which the check reports.
        _ if drop_statement_type(kind).is_none() => StatementCheck::Stop,
        _ => StatementCheck::Skip,
    }
}
