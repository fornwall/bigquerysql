//! Clones, compares, hashes, formats and drops the chains an expression can repeat
//! without bound, such as `a + b + c` or `x.f.g`, in loops instead of by recursion,
//! so that a long chain cannot overflow the stack.

use std::fmt;
use std::hash::{Hash, Hasher};

use super::Expr;
use crate::spine::{Holes, Spine, SpineHash, SpineNode, spine_variants};

impl Drop for Expr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.detach_children(&mut stack);
        while let Some(mut node) = stack.pop() {
            node.detach_children(&mut stack);
        }
    }
}

spine_variants! {
    enum Expr, wrapper Spine, hashed,
    chaining {
        Unary: record { op: copy, operand: spine, span: copy },
        Binary: record { op: copy, left: spine, right: clone, span: copy },
        BitwiseShift: record { op: copy, left: spine, right: clone, shift_loc: copy, span: copy },
        GraphIsLabeled: record { expr: spine, is_not: copy, label: clone, span: copy },
        ArrayElement: record { array: spine, position: clone, bracket_loc: copy, span: copy },
        CastOperator: record { operand: spine, type_name: clone, is_safe: copy, span: copy },
        DotIdentifier: record { expr: spine, name: clone, span: copy },
        DotGeneralizedField: record { expr: spine, path: clone, span: copy },
        BracedConstructorExtendedExpr: record { expr: spine, ctor: clone, span: copy },
        FunctionCall: record {
            name: clone,
            chained_base: spine_opt,
            args: clone,
            distinct: copy,
            modifiers: clone,
            hint: clone,
            span: copy,
        },
    }
    terminal {
        IntLiteral: record { text, span },
        FloatLiteral: record { text, span },
        StringLiteral: record { components, value, span },
        BytesLiteral: record { components, value, span },
        BoolLiteral: record { value, span },
        NullLiteral: record { span },
        DefaultLiteral: record { span },
        TypedLiteral: record { kind, value, span },
        RangeLiteral: record { ty, value, span },
        Path: tuple,
        Parenthesized: record { inner, span },
        AnalyticFunctionCall: record {
            function,
            window,
            span,
        },
        SequenceArg: record { path, span },
        ModelArg: record { path, span },
        FunctionRefArg: record { path, span },
        InputTableArgument: record { span },
        Lambda: record { params, body, span },
        ExpressionWithAlias: record { expr, alias, span },
        Star: record { span },
        NamedArgument: record { name, value, span },
        Concat: record { operands, span },
        And: record { conjuncts, span },
        Or: record { disjuncts, span },
        Between: record {
            operand,
            low,
            high,
            negated,
            between_loc,
            span,
        },
        In: record {
            operand,
            hint,
            rhs,
            negated,
            in_loc,
            span,
        },
        Quantified: record {
            left,
            op,
            op_loc,
            quantifier,
            quantifier_span,
            hint,
            rhs,
            span,
        },
        ExpressionSubquery: record {
            modifier,
            hint,
            query,
            span,
        },
        Case: record {
            operand,
            when_thens,
            else_result,
            span,
        },
        Cast: record {
            operand,
            type_name,
            format,
            is_safe,
            span,
        },
        WithExpression: record {
            select_list,
            select_list_span,
            expr,
            span,
        },
        Extract: record {
            part,
            source,
            time_zone,
            span,
        },
        IntervalExpr: record {
            value,
            part,
            part_to,
            span,
        },
        ReplaceFields: record { expr, args, span },
        ArrayConstructor: record { ty, elements, span },
        StructConstructorWithParens: record { fields, span },
        StructConstructorWithKeyword: record { ty, args, span },
        BracedConstructor: tuple,
        BracedNewConstructor: record { ty, ctor, span },
        StructBracedConstructor: record { ty, ctor, span },
        TypedBracedConstructor: record { ty, ctor, span },
        UpdateConstructor: record {
            function,
            ctor,
            span,
        },
        NewConstructor: record { ty, args, span },
        NamedParameter: record { name, span },
        PositionalParameter: record { position, span },
        Unpack: record { operand, span },
        ColumnListSpec: record { expr, span },
        SystemVariable: record { path, span },
    }
}
