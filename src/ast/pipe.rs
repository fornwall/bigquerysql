#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, affixed_labels, node};
use super::{
    Alias, CreateTableStatement, ExportDataStatement, Expr, Hint, Identifier, IdentifierOrUnpack,
    InsertStatement, Join, LimitOffset, MatchRecognizeClause, OrderBy, PivotClause, Query,
    RecursionDepthModifier, SampleClause, Select, SetOperationMetadata, TableClause, Tvf,
    UnpivotClause, WhereClause, WithClause, WithModifier,
};

node!(
    /// One `|> operator` of a pipe query.
    PipeOperator label: |n| n.kind.label(), { !kind: {PipeOperatorKind} }
);

/// The operator a [`PipeOperator`] applies.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PipeOperatorKind {
    /// `|> WHERE condition`.
    Where(WhereClause),
    /// `|> SELECT ...`.
    Select(Box<Select>),
    /// `|> EXTEND expression [AS alias], ...`.
    Extend(Box<Select>),
    /// `|> WINDOW ...`.
    Window(Box<Select>),
    /// `|> AGGREGATE ... [GROUP BY ...]`, held as a `Select` with its select list and
    /// grouping.
    Aggregate {
        with_modifier: Option<WithModifier>,
        select: Box<Select>,
    },
    /// `|> LIMIT count [OFFSET skip]`.
    LimitOffset(LimitOffset),
    /// `|> ORDER BY ...`.
    OrderBy(OrderBy),
    /// `|> DISTINCT`.
    Distinct,
    /// `|> AS alias`.
    As(Alias),
    /// `|> DESCRIBE`.
    Describe,
    /// `|> STATIC_DESCRIBE`.
    StaticDescribe,
    /// `|> FINISH`.
    Finish(Option<Hint>),
    /// `|> DROP column, ...`.
    Drop(PipeDropList),
    /// `|> SET column = value, ...`.
    Set(Vec<PipeSetItem>),
    /// `|> RENAME old AS new, ...`.
    Rename(Vec<PipeRenameItem>),
    /// `|> ASSERT condition [, message ...]`.
    Assert(Vec<Expr>),
    /// `|> [join_type] JOIN ...`, joining the pipe input on the left.
    Join(Box<Join>),
    /// `|> CALL table_function(...)`.
    Call(Box<Tvf>),
    /// `|> TABLESAMPLE ...`.
    Tablesample(Box<SampleClause>),
    /// `|> PIVOT (...)`.
    Pivot(Box<PivotClause>),
    /// `|> UNPIVOT (...)`.
    Unpivot(Box<UnpivotClause>),
    /// `|> MATCH_RECOGNIZE (...)`.
    MatchRecognize(Box<MatchRecognizeClause>),
    /// `|> EXPORT DATA ...`.
    ExportData(Box<ExportDataStatement>),
    /// `|> WITH name AS (query), ...`.
    With(Box<WithClause>),
    /// `|> CREATE TABLE ...`.
    CreateTable(Box<CreateTableStatement>),
    /// `|> INSERT INTO ...`.
    Insert(Box<InsertStatement>),
    /// `|> LOG [(subpipeline)]`.
    Log {
        hint: Option<Hint>,
        subpipeline: Option<Subpipeline>,
    },
    /// `|> FORK (subpipeline), ...`.
    Fork {
        hint: Option<Hint>,
        subpipelines: Vec<Subpipeline>,
    },
    /// `|> TEE (subpipeline), ...`.
    Tee {
        hint: Option<Hint>,
        subpipelines: Vec<Subpipeline>,
    },
    /// `|> IF condition THEN (subpipeline) [ELSEIF ...] [ELSE (subpipeline)]`.
    If {
        hint: Option<Hint>,
        cases: Vec<PipeIfCase>,
        else_subpipeline: Option<Subpipeline>,
    },
    /// `|> UNION ALL (query), ...` and the other set operations.
    SetOperation {
        metadata: Box<SetOperationMetadata>,
        inputs: Vec<PipeSetInput>,
    },
    /// `|> RECURSIVE UNION ... (query or subpipeline) [AS alias]`.
    RecursiveUnion {
        metadata: Box<SetOperationMetadata>,
        recursion_depth: Option<RecursionDepthModifier>,
        input: RecursiveUnionInput,
        alias: Option<Alias>,
    },
}

node!(
    /// One input of a pipe set operation: a parenthesized query or `TABLE name`.
    enum PipeSetInput {
        Query(Box<Query>),
        Table(TableClause),
    }
);

node!(
    /// The recursive input of `|> RECURSIVE UNION`.
    enum RecursiveUnionInput {
        Query(Box<Query>),
        Subpipeline(Subpipeline),
    }
);

affixed_labels!(PipeOperatorKind, fn label, "Pipe", "", [
    Where, Select, Extend, Window, Aggregate, LimitOffset, OrderBy, Distinct,
    As, Describe, StaticDescribe, Finish, Drop, Set, Rename, Assert, Join, Call,
    Tablesample, Pivot, Unpivot, MatchRecognize, ExportData, With, CreateTable,
    Insert, Log, Fork, Tee, If, SetOperation, RecursiveUnion
]);

impl PipeOperatorKind {
    /// The select list and grouping of `SELECT`, `EXTEND`, `WINDOW` and `AGGREGATE`.
    pub fn select(&self) -> Option<&Select> {
        match self {
            PipeOperatorKind::Select(select)
            | PipeOperatorKind::Extend(select)
            | PipeOperatorKind::Window(select)
            | PipeOperatorKind::Aggregate { select, .. } => Some(select),
            _ => None,
        }
    }
}

impl Dump for PipeOperatorKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            PipeOperatorKind::Where(w) => w.dump(d),
            PipeOperatorKind::Select(s)
            | PipeOperatorKind::Extend(s)
            | PipeOperatorKind::Window(s) => s.dump(d),
            PipeOperatorKind::Aggregate {
                with_modifier,
                select,
            } => {
                d.opt(with_modifier.as_ref());
                select.dump(d);
            }
            PipeOperatorKind::LimitOffset(l) => l.dump(d),
            PipeOperatorKind::OrderBy(o) => o.dump(d),
            PipeOperatorKind::As(a) => a.dump(d),
            PipeOperatorKind::Finish(hint) => d.opt(hint.as_ref()),
            PipeOperatorKind::Drop(list) => list.dump(d),
            PipeOperatorKind::Set(items) => d.each(items),
            PipeOperatorKind::Rename(items) => d.each(items),
            PipeOperatorKind::Assert(exprs) => d.each(exprs),
            PipeOperatorKind::Join(j) => j.dump(d),
            PipeOperatorKind::Call(t) => t.dump(d),
            PipeOperatorKind::Tablesample(s) => s.dump(d),
            PipeOperatorKind::Pivot(p) => p.dump(d),
            PipeOperatorKind::Unpivot(u) => u.dump(d),
            PipeOperatorKind::MatchRecognize(m) => m.dump(d),
            PipeOperatorKind::ExportData(e) => e.dump(d),
            PipeOperatorKind::With(w) => w.dump(d),
            PipeOperatorKind::CreateTable(c) => c.dump(d),
            PipeOperatorKind::Insert(i) => i.dump(d),
            PipeOperatorKind::Log { hint, subpipeline } => {
                d.opt(hint.as_ref());
                d.opt(subpipeline.as_ref());
            }
            PipeOperatorKind::Fork { hint, subpipelines }
            | PipeOperatorKind::Tee { hint, subpipelines } => {
                d.opt(hint.as_ref());
                d.each(subpipelines);
            }
            PipeOperatorKind::If {
                hint,
                cases,
                else_subpipeline,
            } => {
                d.opt(hint.as_ref());
                d.each(cases);
                d.opt(else_subpipeline.as_ref());
            }
            PipeOperatorKind::SetOperation { metadata, inputs } => {
                metadata.dump(d);
                d.each(inputs);
            }
            PipeOperatorKind::RecursiveUnion {
                metadata,
                recursion_depth,
                input,
                alias,
            } => {
                metadata.dump(d);
                d.opt(recursion_depth.as_ref());
                input.dump(d);
                d.opt(alias.as_ref());
            }
            PipeOperatorKind::Distinct
            | PipeOperatorKind::Describe
            | PipeOperatorKind::StaticDescribe => {}
        }
    }
}

node! {
    /// A parenthesized sequence of pipe operators, `(|> op |> op ...)`.
    Subpipeline { ..operators: PipeOperator },
    /// A statement written as pipe operators alone, `|> op |> op ...`.
    SubpipelineStatement { !subpipeline: Subpipeline },
    /// One `condition THEN (subpipeline)` case of `|> IF`.
    PipeIfCase { !condition: Expr, !subpipeline: Subpipeline },
    /// The columns of `|> DROP`.
    PipeDropList as "ExpressionList" { ..items: IdentifierOrUnpack },
    /// One `column = value` of `|> SET`.
    PipeSetItem { !name: Identifier, !value: Expr },
    /// One `old AS new` of `|> RENAME`.
    PipeRenameItem { !old_name: Identifier, !new_name: Identifier },
}
