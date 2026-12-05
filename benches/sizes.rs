use std::mem::{align_of, size_of};

use bigquerysql::{Error, ast, resolved};

const _: () = assert!(
    size_of::<Error>() <= 80,
    "every fallible call in the crate returns Result<T, Error>, so a byte added to the widest \
     variant is paid by all of them. Optional analysis metadata is boxed together so object \
     paths and retained caller failures do not widen every fallible frontend operation"
);
const _: () = assert!(size_of::<ast::Expr>() <= 112);
const _: () = assert!(size_of::<ast::Identifier>() <= 40);
const _: () = assert!(size_of::<ast::PathExpression>() <= 40);
const _: () = assert!(size_of::<ast::Type>() <= 232);
const _: () = assert!(size_of::<ast::Select>() <= 824);
const _: () = assert!(size_of::<ast::Query>() <= 144);
const _: () = assert!(size_of::<ast::Hint>() <= 48);
const _: () = assert!(size_of::<ast::HintEntry>() <= 104);
const _: () = assert!(size_of::<ast::GraphPathBase>() <= 16);
const _: () = assert!(size_of::<ast::GraphPathPattern>() <= 144);
const _: () = assert!(size_of::<ast::GraphElementPatternFiller>() <= 192);
const _: () = assert!(size_of::<ast::ColumnSchema>() <= 192);
const _: () = assert!(size_of::<ast::Tvf>() <= 184);
const _: () = assert!(size_of::<ast::TableClause>() <= 64);
const _: () = assert!(size_of::<ast::TvfArgument>() <= 144);
const _: () = assert!(size_of::<ast::Statement>() <= 40);
const _: () = assert!(
    size_of::<ast::WithClauseEntry>() <= 72,
    "a WITH clause holds its entries inline, and nearly every one is an aliased query without a \
     recursion depth modifier. Holding AliasedQueryModifiers inline made AliasedQuery 408 bytes, \
     344 of them the rare modifier, where boxing it makes the entry 72 with no allocation for \
     the common None"
);
const _: () = assert!(size_of::<ast::TableExpr>() <= 24);
const _: () = assert!(
    size_of::<ast::TableSubquery>() <= 120,
    "parse_table_subquery is on the recursion spine of SELECT x FROM (SELECT x FROM (...)), the \
     shape examples/stack_probe measures as the front end's worst, and an unoptimised build \
     gives every temporary of this type in that frame its own slot. Holding ast::Query inline \
     here made the type 872 bytes where boxing the field makes it 120, and took the shape's \
     parse requirement from 880,640 bytes of thread stack to 692,224 -- below the 823,296 \
     resolving the same statement needs, which is what takes the parser off that shape's \
     critical path entirely. The box is not a new allocation: parse_parenthesized_query already \
     returns Box<Query>, and the field holding it is what stops that box being unwrapped and \
     freed. Box a field rather than inlining one"
);
const _: () = assert!(
    size_of::<resolved::Expr>() <= 112,
    "every argument list, computed column and option holds resolved::Expr inline, and every \
     frame of expression resolution holds Result<resolved::Expr, Error> temporaries. Holding \
     AggregateCall (160 bytes) and AnalyticCall (128) inline made every Expr 160 bytes for the \
     sake of the rarest calls; boxing both took it to 112, where FunctionCall and Literal now \
     set the size. Box a rare variant rather than widening a common one"
);
const _: () = assert!(
    size_of::<resolved::Scan>() <= 96,
    "query resolution recurses through resolve_query_body, resolve_query_expr, \
     resolve_select_own_pre_project, resolve_from and resolve_table_expr_in, and every one of \
     those frames holds Result<(resolved::Scan, Vec<NamedColumn>), Error> temporaries. An \
     unoptimised build gives each temporary its own slot, so a byte added to the widest inline \
     Scan variant is paid tens of times per nesting level: taking Scan from 416 to 96 took what \
     `examples/stack_probe` measures for `SELECT * FROM (SELECT * FROM (...))` at depth 125 \
     from 2,093,056 bytes of thread stack to 851,968. Box a variant rather than widening one"
);
const _: () = assert!(size_of::<resolved::Statement>() <= 544);
const _: () = assert!(
    size_of::<resolved::SignatureArgument>() <= 48,
    "a concrete call signature is a Box<[SignatureArgument]> behind CallSignature, so this type \
     is heap-only and costs nothing in resolved::Expr, which stays 112 bytes. Carrying the \
     registry's argument name took it from 32 to 48: Option<Type> already fills the first 16 \
     bytes, cardinality and occurrences the next 16, and the name needs a third word pair \
     that the 7 bytes of tail padding cannot hold. Registry names borrow a &'static str \
     without allocating; catalog names share an owned String through an Arc. \
     CallSignature::each_argument_required still stores no arguments at all, and it is what \
     every call whose parameters are unnamed and all-required keeps using"
);

macro_rules! row {
    ($($t:ty),* $(,)?) => {
        [$((stringify!($t), size_of::<$t>(), align_of::<$t>())),*]
    };
}

fn main() {
    let rows = row![
        ast::Expr,
        ast::Statement,
        ast::Query,
        ast::QueryBody,
        ast::QueryPrimary,
        ast::Select,
        ast::SelectColumn,
        ast::TableExpr,
        ast::TableSubquery,
        ast::Join,
        ast::Type,
        ast::Identifier,
        ast::PathExpression,
        ast::Tvf,
        ast::AliasedQuery,
        ast::WithClauseEntry,
        ast::ColumnDefinition,
        ast::ColumnSchema,
        ast::Hint,
        ast::HintEntry,
        ast::GraphPathBase,
        ast::GraphPathPattern,
        ast::GraphElementPatternFiller,
        ast::TableClause,
        ast::TvfArgument,
        ast::Script,
        resolved::Expr,
        resolved::Scan,
        resolved::QueryStmt,
        resolved::Statement,
        resolved::SignatureArgument,
        Error,
    ];
    println!("{:<28} {:>7} {:>7}", "type", "size", "align");
    println!("{}", "-".repeat(44));
    let mut rows = rows.to_vec();
    rows.sort_by_key(|&(_, size, _)| std::cmp::Reverse(size));
    for (name, size, align) in rows {
        println!("{:<28} {size:>7} {align:>7}", name.replace("ast :: ", ""));
    }
    println!(
        "\nast::Expr is {} bytes; one `SELECT 1 + 1 + ... ` term costs two of \
         them.\nSee `benches/lexparse.rs` and `benches/allocs.rs` for what that \
         means in time and bytes.",
        size_of::<ast::Expr>()
    );
}
