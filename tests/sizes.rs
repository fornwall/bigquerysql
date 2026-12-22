//! Limits on the sizes of types that results, lists and stack frames hold by value.
//!
//! An unoptimized build gives every temporary its own stack slot, so a byte added to a type the
//! recursive functions return is paid tens of times per nesting level. Box a rare variant or
//! field instead of raising a limit.

use bigquerysql::{Error, ast, resolved};

macro_rules! assert_sizes {
    ($($type:ty: $limit:literal,)*) => {
        $(assert!(
            size_of::<$type>() <= $limit,
            "{} is {} bytes, more than {}",
            stringify!($type),
            size_of::<$type>(),
            $limit,
        );)*
    };
}

#[test]
fn types_held_by_value_stay_within_their_limits() {
    assert_sizes! {
        // Every fallible function returns a `Result` with it.
        Error: 8,
        ast::Expr: 112,
        ast::Identifier: 40,
        ast::PathExpression: 40,
        ast::Type: 232,
        ast::Select: 824,
        ast::Query: 144,
        ast::Hint: 48,
        ast::HintEntry: 104,
        ast::GraphPathBase: 16,
        ast::GraphPathPattern: 144,
        ast::GraphElementPatternFiller: 192,
        ast::ColumnSchema: 192,
        ast::Tvf: 184,
        ast::TableClause: 72,
        ast::TvfArgument: 144,
        ast::Statement: 40,
        // A recursion depth modifier is boxed: it is rare and 344 bytes.
        ast::WithClauseEntry: 72,
        ast::TableExpr: 24,
        // Each level of `SELECT x FROM (SELECT x FROM (...))` holds one while parsing.
        ast::TableSubquery: 120,
        // Aggregate and analytic calls are boxed; function calls and literals set the size.
        resolved::Expr: 112,
        // Each level of a nested query holds several while resolving.
        resolved::Scan: 96,
        resolved::Statement: 544,
        resolved::SignatureArgument: 48,
    }
}
