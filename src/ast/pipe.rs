use super::node::{Kind as _, node};
use super::*;

node! {
    /// One `|> operator` of a pipe query.
    PipeOperator { kind: PipeOperatorKind } as match kind {
        PipeOperatorKind::NotSupported { name, .. } => name.to_string(),
        kind => format!("Pipe{}", kind.name()),
    },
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
            with_modifier: Option<Box<WithModifier>>,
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
        /// `|> DROP column, ...`.
        Drop(IdentifierOrUnpackList),
        /// `|> SET column = value, ...`.
        Set(Vec<PipeSetItem>),
        /// `|> RENAME old AS new, ...`.
        Rename(Vec<PipeRenameItem>),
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
        /// `|> WITH name AS (query), ...`.
        With(Box<WithClause>),
        /// `|> UNION ALL (query), ...` and the other set operations.
        SetOperation {
            metadata: Box<SetOperationMetadata>,
            inputs: Vec<PipeSetInput>,
        },
        /// An operator that BigQuery refuses wherever it stands, such as `|> FORK`, as
        /// [`NotSupported`] describes it. A subpipeline in it is a query of its input, except in
        /// `|> IF`, which keeps the operators of its branches.
        NotSupported {
            -name: &'static str,
            content: Content,
        },
    },
    /// One input of a pipe set operation: a parenthesized query or `TABLE name`.
    enum PipeSetInput {
        Query(Box<Query>),
        Table(Box<TableClause>),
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
    /// One `column = value` of `|> SET`.
    PipeSetItem { name: Identifier, value: Expr },
    /// One `old AS new` of `|> RENAME`.
    PipeRenameItem { old_name: Identifier, new_name: Identifier },
}
