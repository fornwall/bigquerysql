use super::node::{Kind as _, node};
use super::{
    Alias, CreateTableStatement, ExportDataStatement, Expr, Hint, Identifier,
    IdentifierOrUnpackList, InsertStatement, Join, LimitOffset, MatchRecognizeClause, OrderBy,
    PartitionBy, PivotClause, Query, RecursionDepthModifier, SampleClause, Select,
    SetOperationMetadata, TableClause, Tvf, UnpivotClause, WhereClause, WithClause, WithModifier,
};

node! {
    /// One `|> operator` of a pipe query.
    PipeOperator { kind: PipeOperatorKind } as format!("Pipe{}", kind.name()),
    /// The operator a [`PipeOperator`] applies.
    kind PipeOperatorKind {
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
        Drop(IdentifierOrUnpackList),
        /// `|> SET column = value, ...`.
        Set(Vec<PipeSetItem>),
        /// `|> RENAME old AS new, ...`.
        Rename(Vec<PipeRenameItem>),
        /// `|> ASSERT condition [, message ...]`.
        Assert(Vec<Expr>),
        /// `|> [join_type] JOIN ...`, joining the pipe input on the left.
        Join(Box<Join>),
        /// `|> CALL table_function(...) [[AS] alias] [PARTITION BY ...] [ORDER BY ...]`, of which
        /// BigQuery does not support the last two clauses.
        Call {
            tvf: Box<Tvf>,
            partition_by: Option<Box<PartitionBy>>,
            order_by: Option<Box<OrderBy>>,
        },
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
    },
    /// One input of a pipe set operation: a parenthesized query or `TABLE name`.
    enum PipeSetInput {
        Query(Box<Query>),
        Table(Box<TableClause>),
    },
    /// The recursive input of `|> RECURSIVE UNION`.
    enum RecursiveUnionInput {
        Query(Box<Query>),
        Subpipeline(Subpipeline),
    },
}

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

node! {
    /// A parenthesized sequence of pipe operators, `(|> op |> op ...)`.
    Subpipeline { operators: Vec<PipeOperator> },
    /// A statement written as pipe operators alone, `|> op |> op ...`.
    SubpipelineStatement { subpipeline: Subpipeline },
    /// One `condition THEN (subpipeline)` case of `|> IF`.
    PipeIfCase { condition: Expr, subpipeline: Subpipeline },
    /// One `column = value` of `|> SET`.
    PipeSetItem { name: Identifier, value: Expr },
    /// One `old AS new` of `|> RENAME`.
    PipeRenameItem { old_name: Identifier, new_name: Identifier },
}
