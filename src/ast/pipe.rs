use super::dump::{Dump, Dumper, affixed_labels, node};
use super::{
    Alias, CreateTableStatement, ExportDataStatement, Expr, Hint, Identifier, IdentifierOrUnpack,
    InsertStatement, Join, LimitOffset, MatchRecognizeClause, OrderBy, PivotClause, Query,
    RecursionDepthModifier, SampleClause, Select, SetOperationMetadata, TableClause, Tvf,
    UnpivotClause, WhereClause, WithClause, WithModifier,
};

node!(PipeOperator label: |n| n.kind.label(), { !kind: {PipeOperatorKind} });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PipeOperatorKind {
    Where(WhereClause),
    Select(Box<Select>),
    Extend(Box<Select>),
    Window(Box<Select>),
    Aggregate {
        with_modifier: Option<WithModifier>,
        select: Box<Select>,
    },
    LimitOffset(LimitOffset),
    OrderBy(OrderBy),
    Distinct,
    As(Alias),
    Describe,
    StaticDescribe,
    Finish(Option<Hint>),
    Drop(PipeDropList),
    Set(Vec<PipeSetItem>),
    Rename(Vec<PipeRenameItem>),
    Assert(Vec<Expr>),
    Join(Box<Join>),
    Call(Box<Tvf>),
    Tablesample(Box<SampleClause>),
    Pivot(Box<PivotClause>),
    Unpivot(Box<UnpivotClause>),
    MatchRecognize(Box<MatchRecognizeClause>),
    ExportData(Box<ExportDataStatement>),
    With(Box<WithClause>),
    CreateTable(Box<CreateTableStatement>),
    Insert(Box<InsertStatement>),
    Log {
        hint: Option<Hint>,
        subpipeline: Option<Subpipeline>,
    },
    Fork {
        hint: Option<Hint>,
        subpipelines: Vec<Subpipeline>,
    },
    Tee {
        hint: Option<Hint>,
        subpipelines: Vec<Subpipeline>,
    },
    If {
        hint: Option<Hint>,
        cases: Vec<PipeIfCase>,
        else_subpipeline: Option<Subpipeline>,
    },
    SetOperation {
        metadata: Box<SetOperationMetadata>,
        inputs: Vec<PipeSetInput>,
    },
    RecursiveUnion {
        metadata: Box<SetOperationMetadata>,
        recursion_depth: Option<RecursionDepthModifier>,
        input: RecursiveUnionInput,
        alias: Option<Alias>,
    },
}

node!(
    enum PipeSetInput {
        Query(Box<Query>),
        Table(TableClause),
    }
);

node!(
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
    Subpipeline { ..operators: PipeOperator },
    SubpipelineStatement { !subpipeline: Subpipeline },
    PipeIfCase { !condition: Expr, !subpipeline: Subpipeline },
    PipeDropList as "ExpressionList" { ..items: IdentifierOrUnpack },
    PipeSetItem { !name: Identifier, !value: Expr },
    PipeRenameItem { !old_name: Identifier, !new_name: Identifier },
}
